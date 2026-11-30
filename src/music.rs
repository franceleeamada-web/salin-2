//! [Claude] 1.0.6: Music mode while listening live. Holds the last stretch
//! of sound, takes the singing out of the music (voice isolation) as it
//! comes in, tells songs from speech (Auto), and keeps the song library up
//! to date: it recognises a song it has heard before, shows its saved lines
//! in time with it, records new songs, and hears lines again to settle them.

use crate::events::MusicSwitch;
use crate::isolation::VoiceIsolator;
use crate::songs::{self, Library, Print, HOP};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const SAMPLE_RATE: usize = 16_000;
/// Sound kept for recognising songs and hearing lines again.
const HISTORY: usize = SAMPLE_RATE * 45;
/// Sound used to recognise a song, and how often it is tried.
const QUERY: usize = SAMPLE_RATE * 8;
/// The first try needs at least this much.
const QUERY_MIN: u64 = SAMPLE_RATE as u64 * 5;
const CHECK_EVERY: u64 = SAMPLE_RATE as u64 * 2;
/// Auto: sound judged at a time, and how often.
const DETECT: usize = SAMPLE_RATE * 4;
const DETECT_EVERY: u64 = SAMPLE_RATE as u64 * 3;
/// Auto: the share of the sound that is music (not voice) for a song...
const MUSIC_SHARE: f32 = 0.5;
/// ...and below which it is speech again.
const SPEECH_SHARE: f32 = 0.3;
/// Sound quieter than this is silence (a song ended).
const QUIET_RMS: f32 = 0.003;
const QUIET_TO_END: u64 = SAMPLE_RATE as u64 * 4;
/// The vocals are separated in blocks this long, with this much sound on
/// both sides of each one, cut off again, so neither edge has a seam
/// ([Claude] 1.0.6: a seam at the end made Whisper loop on the line).
/// 9.5 s plus both margins fills one run of the isolation model (512 of
/// its frames, about 11.9 s): shorter blocks were mostly padding, which
/// separated the singing worse and cost as much.
const VOCAL_BLOCK: usize = SAMPLE_RATE * 19 / 2;
pub const VOCAL_MARGIN: usize = SAMPLE_RATE;
/// When Music mode starts on its own, this much of the sound before it is
/// used too, so the first lines are not lost.
pub const BACKFILL: u64 = SAMPLE_RATE as u64 * 8;
/// Fingerprint numbers are taken in chunks this long, and need this much
/// sound after a chunk (the partners of its last peaks).
const PRINT_CHUNK: u64 = SAMPLE_RATE as u64 * 10;
const PRINT_AHEAD: u64 = SAMPLE_RATE as u64 * 5 / 2;
const PRINT_BEFORE: u64 = SAMPLE_RATE as u64;
/// A new song is kept once it has this many lines with words and is this long.
const KEEP_LINES: usize = 2;
const KEEP_SECONDS: f64 = 20.0;
/// Failed checks in a row before a known song counts as gone.
const LOST_AFTER: u32 = 3;
/// A song found this far from where it was expected was skipped through.
const RESYNC_SECONDS: f64 = 1.5;
/// [Claude] 1.0.6: a known song not found this many checks in a row is gone,
/// even past the part its fingerprint covers (talk over other music after
/// it must not keep Music mode on).
const GONE_AFTER: u32 = LOST_AFTER * 4;
/// Silence and recognition look at the sound in steps this long, from where
/// the last look ended, so a long Whisper pass cannot hide a song's end or
/// the next song's start.
const SCAN_STEP: u64 = SAMPLE_RATE as u64 / 4;
const SAVE_EVERY: Duration = Duration::from_secs(5);

/// The last stretch of sound, with its place in the listening (samples).
pub struct History {
    samples: VecDeque<f32>,
    start: u64,
}

impl Default for History {
    fn default() -> Self {
        Self { samples: VecDeque::with_capacity(HISTORY + SAMPLE_RATE), start: 0 }
    }
}

impl History {
    pub fn push(&mut self, block: &[f32]) {
        self.samples.extend(block.iter().copied());
        if self.samples.len() > HISTORY {
            let excess = self.samples.len() - HISTORY;
            self.samples.drain(..excess);
            self.start += excess as u64;
        }
    }

    pub fn start(&self) -> u64 {
        self.start
    }

    pub fn end(&self) -> u64 {
        self.start + self.samples.len() as u64
    }

    /// The sound from..to, when it is all still here.
    pub fn range(&self, from: u64, to: u64) -> Option<Vec<f32>> {
        if from < self.start || to > self.end() || to <= from {
            return None;
        }
        let a = (from - self.start) as usize;
        let b = (to - self.start) as usize;
        Some(self.samples.range(a..b).copied().collect())
    }

    fn rms(&self, from: u64, to: u64) -> f32 {
        self.range(from.max(self.start), to.min(self.end()))
            .map(|s| (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt())
            .unwrap_or(0.0)
    }
}

fn align(sample: u64) -> u64 {
    sample / HOP as u64 * HOP as u64
}

/// The sound with the singing taken out of the music, in blocks, from a
/// starting point in the listening. Without the isolation models the sound
/// passes through as it is.
pub struct VocalStream {
    /// Where the next block starts (samples in the listening).
    next: u64,
}

impl VocalStream {
    pub fn starting_at(sample: u64) -> Self {
        Self { next: sample }
    }

    /// The next block of voices when enough sound has come in: its start
    /// and the voices.
    pub fn next_block(&mut self, history: &History, isolator: Option<&mut VoiceIsolator>) -> Option<Result<(u64, Vec<f32>), String>> {
        self.next = self.next.max(history.start());
        let to = self.next + VOCAL_BLOCK as u64;
        let until = to + VOCAL_MARGIN as u64;
        if history.end() < until {
            return None;
        }
        let from = self.next.saturating_sub(VOCAL_MARGIN as u64).max(history.start());
        let sound = history.range(from, until)?;
        let start = self.next;
        self.next = to;
        let (a, b) = ((start - from) as usize, (to - from) as usize);
        Some(match isolator {
            Some(isolator) => isolator.block(&sound).map(|voices| (start, voices[a..b].to_vec())),
            None => Ok((start, sound[a..b].to_vec())),
        })
    }
}

/// Auto: decides whether a song is playing, by how much of the sound is
/// music rather than voice.
#[derive(Default)]
pub struct MusicDetector {
    music_checks: u32,
    speech_checks: u32,
    pub is_music: bool,
    last: u64,
}

impl MusicDetector {
    /// Judges the last few seconds every few seconds. Returns an error when
    /// the voices could not be separated.
    pub fn check(&mut self, history: &History, isolator: &mut VoiceIsolator) -> Result<(), String> {
        let now = history.end();
        if now < self.last + DETECT_EVERY || now - history.start() < DETECT as u64 {
            return Ok(());
        }
        self.last = now;
        let sound = history.range(now - DETECT as u64, now).unwrap_or_default();
        let voices = isolator.block(&sound)?;
        self.judge(&sound, &voices);
        Ok(())
    }

    fn judge(&mut self, sound: &[f32], voices: &[f32]) {
        let total: f32 = sound.iter().map(|s| s * s).sum();
        let loud = (total / sound.len().max(1) as f32).sqrt() > QUIET_RMS * 3.0;
        let music: f32 = sound.iter().zip(voices).map(|(s, v)| (s - v) * (s - v)).sum();
        let share = if total > 0.0 { music / total } else { 0.0 };
        if loud && share >= MUSIC_SHARE {
            self.music_checks += 1;
            self.speech_checks = 0;
        } else if !loud || share < SPEECH_SHARE {
            self.speech_checks += 1;
            self.music_checks = 0;
        }
        if self.music_checks >= 2 {
            self.is_music = true;
        }
        if self.speech_checks >= 2 {
            self.is_music = false;
        }
    }
}

/// A saved line due on screen now.
pub struct Show {
    /// Seconds into the listening.
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub song: String,
}

/// A line to hear again: its place in the song, and the sound.
pub struct Retake {
    pub start: f64,
    pub end: f64,
    pub from: u64,
    pub to: u64,
}

/// The song being heard now.
struct Current {
    /// None while a new song is too short to keep.
    id: Option<u64>,
    /// The listening's sample at the song's 0:00 (HOP-aligned).
    origin: i64,
    /// Found in the library (its saved lines are shown).
    known: bool,
    /// A new song's lines before it is kept.
    pending: Vec<(f64, f64, String)>,
    pending_prints: Vec<Print>,
    pending_covered: Vec<(f64, f64)>,
    /// Fingerprint numbers are taken up to here (samples in the listening).
    printed_to: u64,
    shown: HashSet<usize>,
    retaken: HashSet<usize>,
    misses: u32,
    /// [Claude] 1.0.6: a new place in the song found once; it is moved to
    /// only when the next check agrees (a chorus sung twice matches both).
    resync: Option<i64>,
    /// A known song's fingerprint ended here (song seconds) when this play
    /// started. Past it, new fingerprint numbers are added as it plays, and
    /// a match on those is the tracker hearing itself, not the song.
    saved_until: f64,
}

impl Current {
    fn new(id: Option<u64>, origin: i64, known: bool, printed_to: u64) -> Self {
        Self {
            id,
            origin,
            known,
            pending: Vec::new(),
            pending_prints: Vec::new(),
            pending_covered: Vec::new(),
            printed_to,
            shown: HashSet::new(),
            retaken: HashSet::new(),
            misses: 0,
            resync: None,
            saved_until: f64::INFINITY,
        }
    }
}

/// What the tracker did, for the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub song: Option<String>,
    pub known: bool,
}

pub struct SongTracker {
    library: Arc<Mutex<Library>>,
    current: Option<Current>,
    last_check: u64,
    quiet_from: Option<u64>,
    dirty: Option<Instant>,
    /// A problem to report (once each).
    pub problem: Option<String>,
    /// [Claude] 1.0.6: silence and recognition have looked up to here.
    scanned_to: u64,
    /// Where the last song ended (a new one starts after it).
    ended_at: u64,
    /// Goes up each time a song starts or ends (the sung lines' language is
    /// found again for each song).
    pub serial: u64,
}

impl SongTracker {
    pub fn new(library: Arc<Mutex<Library>>) -> Self {
        Self { library, current: None, last_check: 0, quiet_from: None, dirty: None, problem: None, scanned_to: 0, ended_at: 0, serial: 0 }
    }

    fn lock(&self) -> Option<std::sync::MutexGuard<'_, Library>> {
        self.library.lock().ok()
    }

    /// A known song is playing (Auto keeps Music mode on for it).
    pub fn known(&self) -> bool {
        self.current.as_ref().is_some_and(|c| c.known)
    }

    pub fn label(&self) -> Label {
        let song = self.current.as_ref().and_then(|c| c.id).and_then(|id| self.lock().and_then(|l| l.get(id).map(|s| s.name.clone())));
        Label { song, known: self.known() }
    }

    fn song_time(c: &Current, sample: u64) -> f64 {
        (sample as i64 - c.origin) as f64 / SAMPLE_RATE as f64
    }

    /// Recognises songs (even while Music mode is off, so Auto can switch it
    /// on for a known song), takes fingerprints, ends songs that stopped and
    /// gives the saved lines that are due. stream_start: where Music mode's
    /// sound starts (a new song starts there).
    pub fn tick(&mut self, history: &History, active: bool, stream_start: u64) -> Vec<Show> {
        let now = history.end();
        // [Claude] 1.0.6: every step since the last tick, not only now.
        let mut at = self.scanned_to.max(history.start());
        while at + SCAN_STEP < now {
            at += SCAN_STEP;
            self.scan(history, at);
        }
        self.scan(history, now);
        self.scanned_to = now;
        let quiet = self.quiet_from.is_some();
        if !active {
            if self.current.as_ref().is_some_and(|c| !c.known) {
                self.finish(history);
            }
            return Vec::new();
        }
        if self.current.is_none() && !quiet {
            let start = align(stream_start.max(history.start()).max(now.saturating_sub(BACKFILL)).max(self.ended_at));
            self.current = Some(Current::new(None, start as i64, false, start));
            self.serial += 1;
        }
        self.take_prints(history, false, now);
        self.save_when_due(false);
        self.due_lines(now)
    }

    /// Silence and recognition at one point of the listening.
    fn scan(&mut self, history: &History, at: u64) {
        // Silence ends a song.
        if history.rms(at.saturating_sub(SAMPLE_RATE as u64), at) < QUIET_RMS {
            let since = *self.quiet_from.get_or_insert(at);
            if at - since >= QUIET_TO_END && self.current.is_some() {
                self.finish_at(history, at);
            }
        } else {
            self.quiet_from = None;
        }
        let quiet = self.quiet_from.is_some();
        let heard = (at.saturating_sub(history.start())).min(QUERY as u64);
        if !quiet && at >= self.last_check + CHECK_EVERY && heard >= QUERY_MIN {
            self.last_check = at;
            self.recognise(history, at);
        }
    }

    fn recognise(&mut self, history: &History, now: u64) {
        let from = align(now.saturating_sub(QUERY as u64).max(history.start()) + HOP as u64 - 1);
        let Some(sound) = history.range(from, now) else { return };
        let base = (from / HOP as u64) as u32;
        let heard = songs::fingerprint(&sound, base, 0, u32::MAX);
        // [Claude] 1.0.6: a recording being kept is in the library too; it
        // must not be found instead of the song it really is. The song
        // playing now is looked for near its expected place first.
        let skip = self.current.as_ref().filter(|c| !c.known).and_then(|c| c.id);
        let near = self.current.as_ref().filter(|c| c.known).and_then(|c| c.id.map(|id| (id, -c.origin.div_euclid(HOP as i64))));
        let found = match self.lock() {
            Some(library) => library.find_near(&heard, skip, near),
            None => return,
        };
        let found = found.filter(|f| match self.current.as_ref() {
            Some(c) if c.known && c.id == Some(f.id) => {
                let origin = -f.offset * HOP as i64;
                let start = (now.saturating_sub(QUERY as u64) as i64 - origin) as f64 / SAMPLE_RATE as f64;
                start < c.saved_until
            }
            _ => true,
        });
        match found {
            Some(found) => {
                let origin = -found.offset * HOP as i64;
                match self.current.as_mut() {
                    Some(c) if c.known && c.id == Some(found.id) => {
                        c.misses = 0;
                        if ((origin - c.origin) as f64 / SAMPLE_RATE as f64).abs() > RESYNC_SECONDS {
                            // Skipped through the song (or it started again):
                            // from here its saved lines are shown, once a
                            // second check agrees.
                            let agreed = c.resync.is_some_and(|r| ((r - origin) as f64 / SAMPLE_RATE as f64).abs() <= 1.0);
                            if agreed {
                                c.origin = origin;
                                c.shown.clear();
                                c.retaken.clear();
                                c.printed_to = align(now);
                                c.resync = None;
                            } else {
                                c.resync = Some(origin);
                            }
                        } else {
                            c.resync = None;
                        }
                    }
                    Some(c) if c.known => {
                        // Another known song (one ran into the next): the
                        // first one ends where this one was heard; nothing
                        // is joined.
                        let _ = c;
                        self.finish_at(history, now.saturating_sub(QUERY as u64));
                        self.start_known(found.id, origin, now);
                    }
                    Some(_) => {
                        if self.recording_is(found.id, origin, now) {
                            // What was being recorded is this known song.
                            let c = self.current.take().unwrap_or_else(|| unreachable!());
                            self.join_into(found.id, origin, c);
                        } else {
                            // The recording is another song that ran into
                            // this known one: it stays its own song.
                            self.finish_at(history, now.saturating_sub(QUERY as u64));
                        }
                        self.start_known(found.id, origin, now);
                    }
                    None => self.start_known(found.id, origin, now),
                }
            }
            None => {
                let lost = match self.current.as_mut() {
                    Some(c) if c.known => {
                        c.misses += 1;
                        let t = Self::song_time(c, now) - QUERY as f64 / SAMPLE_RATE as f64 / 2.0;
                        let expected = c.id.and_then(|id| self.library.lock().ok().map(|l| l.get(id).is_some_and(|s| s.is_covered(t)))).unwrap_or(false);
                        (c.misses >= LOST_AFTER && expected) || c.misses >= GONE_AFTER
                    }
                    _ => false,
                };
                if lost {
                    // Something else is playing now: it starts as a new song.
                    self.finish_at(history, now);
                }
            }
        }
    }

    /// [Claude] 1.0.6: does the recording heard before the last check line
    /// up with this known song at this place too? A recording too short to
    /// tell (all of it was in the check) counts as the song.
    fn recording_is(&self, id: u64, origin: i64, now: u64) -> bool {
        let Some(c) = self.current.as_ref() else { return false };
        let Ok(library) = self.library.lock() else { return false };
        let own: Vec<Print> = match c.id {
            Some(rid) => library.get(rid).map(|s| s.prints.clone()).unwrap_or_default(),
            None => c.pending_prints.clone(),
        };
        let origin_frames = c.origin.div_euclid(HOP as i64);
        let before = (now.saturating_sub(QUERY as u64) / HOP as u64) as i64;
        let earlier: Vec<Print> = own.iter().filter_map(|&(h, f)| {
            let listening = f as i64 + origin_frames;
            (listening < before).then(|| u32::try_from(listening).ok().map(|l| (h, l))).flatten()
        }).collect();
        if earlier.len() < 50 {
            return true;
        }
        match library.find_near(&earlier, c.id, Some((id, -origin.div_euclid(HOP as i64)))) {
            Some(found) => found.id == id && ((-found.offset * HOP as i64 - origin) as f64 / SAMPLE_RATE as f64).abs() <= 1.0,
            None => false,
        }
    }

    fn start_known(&mut self, id: u64, origin: i64, now: u64) {
        if let Some(mut library) = self.library.lock().ok() {
            if let Some(song) = library.get_mut(id) {
                song.plays += 1;
            }
        }
        self.dirty.get_or_insert_with(Instant::now);
        let saved_until = self.lock().and_then(|l| l.get(id).and_then(|s| s.covered.last().map(|c| c[1]))).unwrap_or(0.0);
        let mut current = Current::new(Some(id), origin, true, align(now));
        current.saved_until = saved_until;
        self.current = Some(current);
        self.serial += 1;
    }

    /// A recording that turned out to be a known song goes into it.
    fn join_into(&mut self, keep: u64, origin: i64, c: Current) {
        let delta = (c.origin - origin) as f64 / SAMPLE_RATE as f64;
        let Ok(mut library) = self.library.lock() else { return };
        let result = match c.id {
            Some(id) => library.merge(keep, id, delta),
            None => {
                let shift = songs::frame_at(delta);
                if let Some(song) = library.get_mut(keep) {
                    for (a, b, text) in c.pending {
                        song.add_take(a + delta, b + delta, text);
                    }
                }
                let prints: Vec<Print> = c.pending_prints.iter().filter_map(|&(h, f)| u32::try_from(f as i64 + shift).ok().map(|f| (h, f))).collect();
                for (a, b) in c.pending_covered {
                    let part: Vec<Print> = prints.iter().copied().filter(|p| {
                        let t = p.1 as f64 * songs::FRAME_SECONDS;
                        t >= a + delta && t < b + delta
                    }).collect();
                    library.add_prints(keep, &part, a + delta, b + delta);
                }
                library.save(keep)
            }
        };
        if let Err(error) = result {
            self.problem = Some(format!("The song library could not be updated: {error}"));
        }
    }

    /// Fingerprint numbers for the sound heard since the last ones.
    fn take_prints(&mut self, history: &History, all: bool, now: u64) {
        let Some(c) = self.current.as_mut() else { return };
        let now = now.min(history.end());
        loop {
            let chunk_end = (c.printed_to + PRINT_CHUNK).min(now);
            let enough = if all { chunk_end > c.printed_to + HOP as u64 * 4 } else { c.printed_to + PRINT_CHUNK + PRINT_AHEAD <= now };
            if !enough {
                break;
            }
            let from = align(c.printed_to.saturating_sub(PRINT_BEFORE).max(history.start()) + HOP as u64 - 1);
            let to = (chunk_end + PRINT_AHEAD).min(now);
            let Some(sound) = history.range(from, to) else {
                c.printed_to = chunk_end;
                continue;
            };
            let base = (from / HOP as u64) as u32;
            let keep_from = (c.printed_to / HOP as u64) as u32;
            let keep_to = (chunk_end / HOP as u64) as u32;
            let origin_frames = c.origin.div_euclid(HOP as i64);
            let prints: Vec<Print> = songs::fingerprint(&sound, base, keep_from, keep_to)
                .into_iter()
                .filter_map(|(h, f)| u32::try_from(f as i64 - origin_frames).ok().map(|f| (h, f)))
                .collect();
            let (a, b) = (Self::song_time(c, c.printed_to), Self::song_time(c, chunk_end));
            c.printed_to = chunk_end;
            if a < 0.0 {
                continue;
            }
            // [Claude] 1.0.6: a known song's fingerprint is filled in, never
            // made longer while it plays: whatever follows it (talk over
            // other music) would become part of it and keep it "playing".
            let (prints, b) = if c.known && b > c.saved_until {
                if a >= c.saved_until {
                    continue;
                }
                let limit = c.saved_until;
                (prints.into_iter().filter(|p| (p.1 as f64 * songs::FRAME_SECONDS) < limit).collect(), limit)
            } else {
                (prints, b)
            };
            match c.id {
                Some(id) => {
                    if let Ok(mut library) = self.library.lock() {
                        library.add_prints(id, &prints, a, b);
                    }
                    self.dirty.get_or_insert_with(Instant::now);
                }
                None => {
                    c.pending_prints.extend(prints);
                    c.pending_covered.push((a, b));
                }
            }
        }
    }

    /// The saved lines of a known song that start now.
    fn due_lines(&mut self, now: u64) -> Vec<Show> {
        let Some(c) = self.current.as_mut() else { return Vec::new() };
        let (Some(id), true) = (c.id, c.known) else { return Vec::new() };
        let Ok(library) = self.library.lock() else { return Vec::new() };
        let Some(song) = library.get(id) else { return Vec::new() };
        let t = (now as i64 - c.origin) as f64 / SAMPLE_RATE as f64;
        let mut out = Vec::new();
        for (i, line) in song.lines.iter().enumerate() {
            if line.start <= t && line.end > t - 0.5 && c.shown.insert(i) {
                let text = line.best().trim();
                if !text.is_empty() {
                    let at = |s: f64| (c.origin as f64 / SAMPLE_RATE as f64) + s;
                    out.push(Show { start: at(line.start), end: at(line.end), text: text.to_owned(), song: song.name.clone() });
                }
            }
        }
        out
    }

    /// A saved line that is not settled yet and has just been sung: hear it
    /// again (when the PC has time).
    /// [Claude] 1.0.6: speed is the time Whisper took per second of sound
    /// last; a retake that would still run when the next saved line is due
    /// waits. The line needs a second of sound after it (isolation margin).
    pub fn next_retake(&mut self, history: &History, speed: f32) -> Option<Retake> {
        let c = self.current.as_mut()?;
        let (Some(id), true) = (c.id, c.known) else { return None };
        let library = self.library.lock().ok()?;
        let song = library.get(id)?;
        let t = (history.end() as i64 - c.origin) as f64 / SAMPLE_RATE as f64;
        let margin = VOCAL_MARGIN as f64 / SAMPLE_RATE as f64;
        for (i, line) in song.lines.iter().enumerate() {
            if line.end + margin + 0.2 > t || line.settled() || c.retaken.contains(&i) {
                continue;
            }
            let busy = (line.end - line.start).max(1.1) * speed.max(0.1) as f64 + 0.5;
            if song.lines.iter().any(|l| l.start > t - 0.3 && l.start <= t + busy && !l.best().trim().is_empty()) {
                return None;
            }
            let from = c.origin + (line.start * SAMPLE_RATE as f64) as i64;
            let to = c.origin + (line.end * SAMPLE_RATE as f64) as i64;
            if from < history.start() as i64 {
                c.retaken.insert(i);
                continue;
            }
            c.retaken.insert(i);
            return Some(Retake { start: line.start, end: line.end, from: from as u64, to: to as u64 });
        }
        None
    }

    pub fn retake_done(&mut self, retake: &Retake, text: String) {
        let Some(id) = self.current.as_ref().and_then(|c| c.id) else { return };
        if let Ok(mut library) = self.library.lock() {
            if let Some(song) = library.get_mut(id) {
                song.add_take(retake.start, retake.end, text);
            }
        }
        self.dirty.get_or_insert_with(Instant::now);
    }

    /// Should a phrase heard from..to be written out? Not when the saved
    /// lines of the known song already cover it.
    pub fn wants(&self, from: u64, to: u64) -> bool {
        let Some(c) = self.current.as_ref() else { return true };
        let (Some(id), true) = (c.id, c.known) else { return true };
        let (a, b) = (Self::song_time(c, from), Self::song_time(c, to));
        let Ok(library) = self.library.lock() else { return true };
        library.get(id).is_none_or(|s| s.lines_cover(a, b) < 0.5)
    }

    /// A phrase was written out (empty: no words in it).
    pub fn heard(&mut self, from: u64, to: u64, text: String) {
        let Some(c) = self.current.as_mut() else { return };
        let (a, b) = (Self::song_time(c, from), Self::song_time(c, to));
        if a < 0.0 {
            return;
        }
        match c.id {
            Some(id) => {
                if let Ok(mut library) = self.library.lock() {
                    if let Some(song) = library.get_mut(id) {
                        song.add_take(a, b, text);
                    }
                }
                self.dirty.get_or_insert_with(Instant::now);
            }
            None => {
                c.pending.push((a, b, text));
                let words = c.pending.iter().filter(|p| !p.2.trim().is_empty()).count();
                if words >= KEEP_LINES && b >= KEEP_SECONDS {
                    self.keep_new_song();
                }
            }
        }
    }

    /// A new song has enough to keep: it joins the library as "Song N".
    fn keep_new_song(&mut self) {
        let Some(c) = self.current.as_mut() else { return };
        let Ok(mut library) = self.library.lock() else { return };
        let id = library.create();
        if let Some(song) = library.get_mut(id) {
            for (a, b, text) in c.pending.drain(..) {
                song.add_take(a, b, text);
            }
        }
        let prints = std::mem::take(&mut c.pending_prints);
        for (a, b) in c.pending_covered.drain(..) {
            let part: Vec<Print> = prints.iter().copied().filter(|p| {
                let t = p.1 as f64 * songs::FRAME_SECONDS;
                t >= a && t < b
            }).collect();
            library.add_prints(id, &part, a, b);
        }
        c.id = Some(id);
        drop(library);
        self.dirty = None;
        self.save_now();
    }

    fn save_when_due(&mut self, force: bool) {
        if self.dirty.is_some_and(|at| force || at.elapsed() >= SAVE_EVERY) {
            self.save_now();
        }
    }

    fn save_now(&mut self) {
        self.dirty = None;
        let Some(id) = self.current.as_ref().and_then(|c| c.id) else { return };
        let result = match self.library.lock() {
            Ok(library) => library.save(id),
            Err(_) => Err("the library is unavailable".to_owned()),
        };
        if let Err(error) = result {
            self.problem = Some(format!("The song library could not be saved: {error}"));
        }
    }

    /// The song ended (or Music mode stopped): its last fingerprint numbers
    /// are taken and it is saved. A new song too short to keep is dropped.
    pub fn finish(&mut self, history: &History) {
        self.finish_at(history, history.end());
    }

    /// [Claude] 1.0.6: the song ended at this point (sound after it belongs
    /// to whatever came next).
    fn finish_at(&mut self, history: &History, at: u64) {
        if self.current.is_none() {
            return;
        }
        self.take_prints(history, true, at);
        self.save_when_due(true);
        self.current = None;
        self.ended_at = self.ended_at.max(at);
        self.serial += 1;
    }
}

/// Reads the shared switch.
pub fn switch_from(value: u8) -> MusicSwitch {
    match value {
        1 => MusicSwitch::On,
        2 => MusicSwitch::Auto,
        _ => MusicSwitch::Off,
    }
}

pub fn switch_value(switch: MusicSwitch) -> u8 {
    match switch {
        MusicSwitch::Off => 0,
        MusicSwitch::On => 1,
        MusicSwitch::Auto => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::songs::tests::{music, noisy};

    fn feed(history: &mut History, sound: &[f32], tracker: &mut SongTracker, active: bool, stream: u64, shows: &mut Vec<Show>) {
        for block in sound.chunks(SAMPLE_RATE / 10) {
            history.push(block);
            shows.extend(tracker.tick(history, active, stream));
        }
    }

    #[test]
    fn a_song_is_recorded_then_recognised_with_its_lines() {
        let dir = std::env::temp_dir().join(format!("salin-music-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let library = Arc::new(Mutex::new(Library::empty(dir.clone())));
        let song = music(60.0, 21);
        let mut tracker = SongTracker::new(library.clone());
        let mut history = History::default();
        let mut shows = Vec::new();
        // First play: Music mode on from the start; three lines written out.
        feed(&mut history, &song[..30 * SAMPLE_RATE], &mut tracker, true, 0, &mut shows);
        tracker.heard(2 * SAMPLE_RATE as u64, 5 * SAMPLE_RATE as u64, "first line".to_owned());
        tracker.heard(10 * SAMPLE_RATE as u64, 13 * SAMPLE_RATE as u64, String::new());
        tracker.heard(22 * SAMPLE_RATE as u64, 26 * SAMPLE_RATE as u64, "second line".to_owned());
        feed(&mut history, &song[30 * SAMPLE_RATE..], &mut tracker, true, 0, &mut shows);
        assert!(shows.is_empty(), "nothing saved to show while recording");
        // Silence ends it.
        feed(&mut history, &vec![0.0; 6 * SAMPLE_RATE], &mut tracker, true, 0, &mut shows);
        {
            let l = library.lock().unwrap();
            assert_eq!(l.songs.len(), 1);
            assert_eq!(l.songs[0].name, "Song 1");
            assert_eq!(l.songs[0].lyric_lines().count(), 2);
            assert!(l.songs[0].covered.first().is_some_and(|c| c[0] <= 0.1 && c[1] >= 55.0), "{:?}", l.songs[0].covered);
            assert!(l.path_of(1).exists());
        }
        // Second play, Music mode off (Auto with no music found): the known
        // song is recognised from 12 s in, quieter and with noise.
        let mut tracker = SongTracker::new(library.clone());
        let mut history = History::default();
        let later = noisy(&song[12 * SAMPLE_RATE..], 0.5, 0.03, 4);
        let mut found_at = None;
        for (i, block) in later.chunks(SAMPLE_RATE / 10).enumerate() {
            history.push(block);
            let active = tracker.known();
            if active && found_at.is_none() {
                found_at = Some(i as f64 / 10.0);
            }
            shows.extend(tracker.tick(&history, active, 0));
        }
        let found_at = found_at.expect("the song is recognised");
        assert!(found_at <= 8.0, "recognised after {found_at} s");
        assert_eq!(shows.len(), 1, "the second line is shown, the first was before it");
        assert_eq!(shows[0].text, "second line");
        // Shown when the line starts: 22 s into the song is 10 s into this play.
        assert!((shows[0].start - 10.0).abs() < 0.1, "{}", shows[0].start);
        assert_eq!(library.lock().unwrap().songs[0].plays, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn known_library(songs: &[(u64, &[f32])], name: &str) -> (Arc<Mutex<Library>>, std::path::PathBuf) {
        let mut library = crate::songs::tests::library_with(songs);
        let dir = std::env::temp_dir().join(format!("salin-music-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        library.folder = dir.clone();
        for id in library.songs.iter().map(|s| s.id).collect::<Vec<_>>() {
            library.get_mut(id).unwrap().add_take(2.0, 5.0, format!("line of song {id}"));
        }
        (Arc::new(Mutex::new(library)), dir)
    }

    /// [Claude] 1.0.6: one known song running into another known one: both
    /// stay in the library with their own lines; nothing is joined.
    #[test]
    fn one_known_song_running_into_another_keeps_both() {
        let a = music(60.0, 31);
        let b = music(60.0, 32);
        let (library, dir) = known_library(&[(1, &a), (2, &b)], "crossfade");
        let mut tracker = SongTracker::new(library.clone());
        let mut history = History::default();
        let mut shows = Vec::new();
        feed(&mut history, &a[..30 * SAMPLE_RATE], &mut tracker, true, 0, &mut shows);
        assert_eq!(tracker.label().song.as_deref(), Some("seed 1"));
        feed(&mut history, &b[..30 * SAMPLE_RATE], &mut tracker, true, 0, &mut shows);
        assert_eq!(tracker.label().song.as_deref(), Some("seed 2"));
        let l = library.lock().unwrap();
        assert_eq!(l.songs.len(), 2, "both songs are still there");
        assert_eq!(l.get(1).unwrap().lines[0].best(), "line of song 1");
        assert_eq!(l.get(2).unwrap().lines[0].best(), "line of song 2");
        assert_eq!((l.get(1).unwrap().plays, l.get(2).unwrap().plays), (1, 1));
        drop(l);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// [Claude] 1.0.6: a long Whisper pass means the tracker sees a lot of
    /// new sound at once; the silence and the second play in it still count.
    #[test]
    fn a_burst_of_sound_still_ends_the_song_and_finds_the_next() {
        let dir = std::env::temp_dir().join(format!("salin-music-burst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let library = Arc::new(Mutex::new(Library::empty(dir.clone())));
        let song = music(40.0, 33);
        let mut tracker = SongTracker::new(library.clone());
        let mut history = History::default();
        let mut shows = Vec::new();
        feed(&mut history, &song[..30 * SAMPLE_RATE], &mut tracker, true, 0, &mut shows);
        tracker.heard(2 * SAMPLE_RATE as u64, 5 * SAMPLE_RATE as u64, "first line".to_owned());
        tracker.heard(22 * SAMPLE_RATE as u64, 26 * SAMPLE_RATE as u64, "second line".to_owned());
        feed(&mut history, &song[30 * SAMPLE_RATE..], &mut tracker, true, 0, &mut shows);
        // 6 s of silence and 14 s of the song again, all in one go.
        let mut burst = vec![0.0; 6 * SAMPLE_RATE];
        burst.extend_from_slice(&song[..14 * SAMPLE_RATE]);
        history.push(&burst);
        let _ = tracker.tick(&history, true, 0);
        assert!(tracker.known(), "the second play is recognised as the saved song");
        let l = library.lock().unwrap();
        assert_eq!(l.songs.len(), 1);
        assert_eq!(l.songs[0].plays, 1, "the second play counts as a play, not more of the first");
        assert_eq!(l.songs[0].lyric_lines().count(), 2);
        drop(l);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// [Claude] 1.0.6: a known song whose saved part has ended, followed by
    /// other music with no silence between, stops counting as playing.
    #[test]
    fn a_known_song_is_let_go_after_its_saved_part() {
        let a = music(60.0, 34);
        let (library, dir) = known_library(&[(1, &a[..30 * SAMPLE_RATE])], "gone");
        let mut tracker = SongTracker::new(library.clone());
        let mut history = History::default();
        let mut shows = Vec::new();
        feed(&mut history, &a[..30 * SAMPLE_RATE], &mut tracker, true, 0, &mut shows);
        assert!(tracker.known());
        feed(&mut history, &music(40.0, 35), &mut tracker, true, 0, &mut shows);
        assert!(!tracker.known(), "other music after the song's saved part ends it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_short_stretch_of_music_is_not_kept() {
        let library = Arc::new(Mutex::new(Library::empty(std::env::temp_dir().join("salin-music-unused"))));
        let mut tracker = SongTracker::new(library.clone());
        let mut history = History::default();
        let mut shows = Vec::new();
        feed(&mut history, &music(12.0, 5), &mut tracker, true, 0, &mut shows);
        tracker.heard(SAMPLE_RATE as u64, 3 * SAMPLE_RATE as u64, "one line".to_owned());
        feed(&mut history, &vec![0.0; 6 * SAMPLE_RATE], &mut tracker, true, 0, &mut shows);
        assert!(library.lock().unwrap().songs.is_empty());
    }

    #[test]
    fn detector_switches_on_for_music_and_off_for_speech() {
        let mut d = MusicDetector::default();
        let sound = music(4.0, 2);
        let quiet_voice: Vec<f32> = sound.iter().map(|s| s * 0.2).collect();
        d.judge(&sound, &quiet_voice);
        assert!(!d.is_music, "one check is not enough");
        d.judge(&sound, &quiet_voice);
        assert!(d.is_music);
        // Speech: nearly all of the sound is voice.
        let voice: Vec<f32> = sound.iter().map(|s| s * 0.95).collect();
        d.judge(&sound, &voice);
        d.judge(&sound, &voice);
        assert!(!d.is_music);
    }

    #[test]
    fn vocal_stream_gives_blocks_in_order() {
        let mut history = History::default();
        let sound = music(22.0, 3);
        history.push(&sound);
        let mut stream = VocalStream::starting_at(SAMPLE_RATE as u64);
        let (start, voices) = stream.next_block(&history, None).unwrap().unwrap();
        assert_eq!(start, SAMPLE_RATE as u64);
        assert_eq!(voices, sound[SAMPLE_RATE..SAMPLE_RATE + VOCAL_BLOCK].to_vec());
        let (start, _) = stream.next_block(&history, None).unwrap().unwrap();
        assert_eq!(start, (SAMPLE_RATE + VOCAL_BLOCK) as u64);
        assert!(stream.next_block(&history, None).is_none(), "the next block is not complete yet");
    }
}
