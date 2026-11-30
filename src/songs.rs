//! [Claude] 1.0.6: the song library. Each song Salin hears in Music mode (or
//! reads from a file with Get lyrics) is kept as one small file in the
//! "songs" folder: an audio fingerprint and the lyric lines with their times
//! in the song. No sound is kept.
//!
//! The fingerprint is the landmark method Shazam made known: the strongest
//! points of the spectrogram (peaks) are paired, and each pair (both
//! frequencies and the time between them) becomes one number with the time
//! it was heard. A few seconds of the same recording share hundreds of these
//! numbers at one fixed time difference, which finds the song and where in
//! it the sound is now, whatever its volume and with noise on top.
//!
//! Lines: every play (and every pass of Get lyrics) adds a "take" of a line.
//! A line shows the wording heard most often; when two takes agree it is
//! settled and no longer checked. A line edited by hand keeps the edit.

use crate::dsp::Stft;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const SAMPLE_RATE: usize = 16_000;
/// The library folder inside Salin's folder.
pub const FOLDER: &str = "songs";
const N_FFT: usize = 1024;
/// 32 ms per fingerprint frame.
pub const HOP: usize = 512;
pub const FRAME_SECONDS: f64 = HOP as f64 / SAMPLE_RATE as f64;
/// The frequencies used: about 160 Hz to 5 kHz.
const LOW_BIN: usize = 10;
const HIGH_BIN: usize = 320;
/// A peak is the strongest point this many bins and frames around it.
const PEAK_BINS: usize = 12;
const PEAK_FRAMES: usize = 5;
/// The strongest peaks kept per second, and the partners per peak.
const PEAKS_PER_SECOND: usize = 12;
const FAN_OUT: usize = 4;
/// A partner comes 1..=63 frames (up to 2 s) later, at most 96 bins away.
const MAX_DT: u32 = 63;
const MAX_DF: i64 = 96;
/// Peaks quieter than this are ignored (silence and hiss).
const PEAK_FLOOR: f32 = -1.3;
/// Matching numbers at one time difference needed to call it the song.
pub const MIN_SCORE: usize = 14;
/// Takes kept per line (the oldest goes first).
const MAX_TAKES: usize = 8;
/// A take belongs to a line when they share this much of the shorter one.
const SAME_LINE: f64 = 0.5;
const FILE_VERSION: u32 = 1;

/// One fingerprint number and the frame it was heard at.
pub type Print = (u32, u32);

/// The fingerprint of 16 kHz mono sound whose first sample is frame base
/// (base × HOP samples into the song or the listening). Frames in the result
/// count the same way; only anchors in frames keep_from..keep_to are returned
/// (the sound around them is still used to find peaks and partners). The
/// strongest peaks are picked per second of that count, so a part of a song
/// gives the same numbers as the whole song there.
pub fn fingerprint(samples: &[f32], base: u32, keep_from: u32, keep_to: u32) -> Vec<Print> {
    let stft = Stft::new(N_FFT, HOP);
    let (spectrum, frames) = stft.forward(samples);
    if frames == 0 {
        return Vec::new();
    }
    let bins = stft.bins();
    let width = HIGH_BIN - LOW_BIN;
    let mut level = vec![0.0_f32; frames * width];
    for f in 0..frames {
        for b in 0..width {
            level[f * width + b] = (spectrum[f * bins + LOW_BIN + b].norm() + 1.0e-6).log10();
        }
    }
    // The largest value around each point: across frequency, then time.
    let mut across = vec![0.0_f32; frames * width];
    for f in 0..frames {
        let row = &level[f * width..(f + 1) * width];
        for b in 0..width {
            let lo = b.saturating_sub(PEAK_BINS);
            let hi = (b + PEAK_BINS + 1).min(width);
            across[f * width + b] = row[lo..hi].iter().copied().fold(f32::MIN, f32::max);
        }
    }
    let mut peaks: Vec<(u32, u32, f32)> = Vec::new();
    let per_block = (1.0 / FRAME_SECONDS).round() as usize;
    let mut block: Vec<(u32, u32, f32)> = Vec::new();
    let mut block_number = base as usize / per_block;
    for f in 0..frames {
        if (base as usize + f) / per_block != block_number {
            keep_strongest(&mut block, &mut peaks);
            block_number = (base as usize + f) / per_block;
        }
        let lo = f.saturating_sub(PEAK_FRAMES);
        let hi = (f + PEAK_FRAMES + 1).min(frames);
        for b in 0..width {
            let value = level[f * width + b];
            if value < PEAK_FLOOR {
                continue;
            }
            if (lo..hi).all(|g| across[g * width + b] <= value) {
                block.push((base + f as u32, (b + LOW_BIN) as u32, value));
            }
        }
    }
    keep_strongest(&mut block, &mut peaks);
    peaks.sort_by_key(|p| (p.0, p.1));

    let mut prints = Vec::new();
    for (i, &(fa, ba, _)) in peaks.iter().enumerate() {
        if fa < keep_from || fa >= keep_to {
            continue;
        }
        let mut partners = 0;
        for &(fb, bb, _) in &peaks[i + 1..] {
            let dt = fb - fa;
            if dt == 0 {
                continue;
            }
            if dt > MAX_DT {
                break;
            }
            if (bb as i64 - ba as i64).abs() > MAX_DF {
                continue;
            }
            prints.push(((ba << 15) | (bb << 6) | dt, fa));
            partners += 1;
            if partners == FAN_OUT {
                break;
            }
        }
    }
    prints
}

fn keep_strongest(block: &mut Vec<(u32, u32, f32)>, peaks: &mut Vec<(u32, u32, f32)>) {
    block.sort_by(|a, b| b.2.total_cmp(&a.2));
    peaks.extend(block.iter().take(PEAKS_PER_SECOND).copied());
    block.clear();
}

/// The whole sound's fingerprint.
pub fn fingerprint_all(samples: &[f32]) -> Vec<Print> {
    fingerprint(samples, 0, 0, u32::MAX)
}

/// Frames for a time in seconds.
pub fn frame_at(seconds: f64) -> i64 {
    (seconds / FRAME_SECONDS).round() as i64
}

/// One lyric line: where it is in the song and what each hearing gave.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub start: f64,
    pub end: f64,
    /// What each hearing gave, oldest first (an empty take: no words there).
    pub takes: Vec<String>,
    /// Franz's own wording; always shown and never changed by a hearing.
    pub edited: Option<String>,
}

fn wording(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_alphanumeric() { c.to_lowercase().next().unwrap_or(c) } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Line {
    /// The wording heard most often (the newest of those on a tie), or the edit.
    pub fn best(&self) -> &str {
        if let Some(edit) = &self.edited {
            return edit;
        }
        let mut best: Option<(usize, usize)> = None;
        for (i, take) in self.takes.iter().enumerate() {
            let key = wording(take);
            let count = self.takes.iter().filter(|t| wording(t) == key).count();
            if best.is_none_or(|(c, _)| count >= c) {
                best = Some((count, i));
            }
        }
        best.map(|(_, i)| self.takes[i].as_str()).unwrap_or("")
    }

    /// How many takes agree with the best wording.
    pub fn agreement(&self) -> usize {
        let key = wording(self.best());
        self.takes.iter().filter(|t| wording(t) == key).count()
    }

    /// Edited, or heard the same way at least twice.
    pub fn settled(&self) -> bool {
        self.edited.is_some() || self.agreement() >= 2
    }

    fn push(&mut self, text: String) {
        self.takes.push(text);
        if self.takes.len() > MAX_TAKES {
            self.takes.remove(0);
        }
    }
}

/// One song in the library.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub salin_song: u32,
    pub id: u64,
    pub name: String,
    /// Seconds since 1970 when it was first heard.
    pub created: u64,
    /// Times it was recognised while playing.
    pub plays: u32,
    /// Get lyrics read it from a file at least once.
    pub from_file: bool,
    pub lines: Vec<Line>,
    /// The parts of the song the fingerprint covers, in seconds.
    pub covered: Vec<[f64; 2]>,
    /// The fingerprint as text (6 bytes a number, base64); filled in on save.
    pub fingerprint: String,
    #[serde(skip)]
    pub prints: Vec<Print>,
}

impl Song {
    pub fn settled_count(&self) -> usize {
        self.lyric_lines().filter(|l| l.settled()).count()
    }

    /// The lines with words (instrumental parts left out).
    pub fn lyric_lines(&self) -> impl Iterator<Item = &Line> {
        self.lines.iter().filter(|l| !l.best().trim().is_empty())
    }

    /// The line a hearing of start..end belongs to.
    pub fn line_for(&self, start: f64, end: f64) -> Option<usize> {
        let mut best = None;
        let mut best_share = SAME_LINE;
        for (i, line) in self.lines.iter().enumerate() {
            let shared = end.min(line.end) - start.max(line.start);
            let shorter = (end - start).min(line.end - line.start).max(0.05);
            let share = shared / shorter;
            if share >= best_share {
                best_share = share;
                best = Some(i);
            }
        }
        best
    }

    /// Adds one hearing of start..end (seconds in the song). Returns the line.
    pub fn add_take(&mut self, start: f64, end: f64, text: String) -> usize {
        if let Some(i) = self.line_for(start, end) {
            self.lines[i].push(text);
            return i;
        }
        let at = self.lines.iter().position(|l| l.start > start).unwrap_or(self.lines.len());
        self.lines.insert(at, Line { start, end, takes: vec![text], edited: None });
        at
    }

    /// How much of start..end the lines already cover (0..1).
    pub fn lines_cover(&self, start: f64, end: f64) -> f64 {
        let length = (end - start).max(0.001);
        let shared: f64 = self.lines.iter().map(|l| (end.min(l.end) - start.max(l.start)).max(0.0)).sum();
        (shared / length).min(1.0)
    }

    pub fn is_covered(&self, seconds: f64) -> bool {
        self.covered.iter().any(|c| seconds >= c[0] && seconds < c[1])
    }

    /// Adds fingerprint numbers heard from..to (frames already in song
    /// time), leaving out the parts the fingerprint already has. Returns the
    /// numbers added.
    pub fn add_prints(&mut self, prints: &[Print], from: f64, to: f64) -> Vec<Print> {
        let added: Vec<Print> = prints.iter().copied().filter(|p| !self.is_covered(p.1 as f64 * FRAME_SECONDS)).collect();
        self.prints.extend_from_slice(&added);
        if to > from {
            self.covered.push([from.max(0.0), to]);
            self.covered.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let mut merged: Vec<[f64; 2]> = Vec::new();
            for c in std::mem::take(&mut self.covered) {
                match merged.last_mut() {
                    Some(last) if c[0] <= last[1] + 0.5 => last[1] = last[1].max(c[1]),
                    _ => merged.push(c),
                }
            }
            self.covered = merged;
        }
        added
    }

    /// Takes in another recording of the same song that starts delta
    /// seconds into this one (its lines, edits and fingerprint).
    pub fn absorb(&mut self, other: Song, delta: f64) {
        for line in other.lines {
            let (start, end) = (line.start + delta, line.end + delta);
            if start < 0.0 {
                continue;
            }
            let mut index = None;
            for take in line.takes {
                index = Some(self.add_take(start, end, take));
            }
            if let (Some(i), Some(edit)) = (index, line.edited) {
                if self.lines[i].edited.is_none() {
                    self.lines[i].edited = Some(edit);
                }
            }
        }
        let shift = frame_at(delta);
        let prints: Vec<Print> = other.prints.iter().filter_map(|&(h, f)| u32::try_from(f as i64 + shift).ok().map(|f| (h, f))).collect();
        for c in other.covered {
            let part: Vec<Print> = prints.iter().copied().filter(|p| {
                let t = p.1 as f64 * FRAME_SECONDS;
                t >= c[0] + delta && t < c[1] + delta
            }).collect();
            self.add_prints(&part, c[0] + delta, c[1] + delta);
        }
        self.plays = self.plays.max(other.plays);
        self.from_file |= other.from_file;
    }

    /// Timed lyrics (LRC) for players; offset moves every line (seconds).
    pub fn to_lrc(&self, offset: f64) -> String {
        format!("[ti:{}]\n[re:Salin {}]\n{}", self.name, env!("CARGO_PKG_VERSION"), self.to_lrc_lines(offset))
    }

    /// [Claude] 1.0.6: the timed lines only, for a song file's own lyrics
    /// tag (its title and maker are the file's, not "Song N" and Salin).
    pub fn to_lrc_lines(&self, offset: f64) -> String {
        let mut out = String::new();
        for line in self.lyric_lines() {
            let t = (line.start + offset).max(0.0);
            let centis = (t * 100.0).round() as u64;
            out.push_str(&format!("[{:02}:{:02}.{:02}]{}\n", centis / 6000, (centis / 100) % 60, centis % 100, line.best().trim()));
        }
        out
    }

    /// Subtitles (SRT) for videos; offset moves every line (seconds).
    pub fn to_srt(&self, offset: f64) -> String {
        let mut out = String::new();
        for (n, line) in self.lyric_lines().enumerate() {
            let start = (line.start + offset).max(0.0);
            let end = (line.end + offset).max(start + 0.5);
            out.push_str(&format!("{}\n{} --> {}\n{}\n\n", n + 1, srt_time(start), srt_time(end), line.best().trim()));
        }
        out
    }
}

fn srt_time(seconds: f64) -> String {
    let millis = Duration::from_secs_f64(seconds.max(0.0)).as_millis();
    format!("{:02}:{:02}:{:02},{:03}", millis / 3_600_000, (millis / 60_000) % 60, (millis / 1_000) % 60, millis % 1_000)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode_prints(prints: &[Print]) -> String {
    let mut bytes = Vec::with_capacity(prints.len() * 6);
    for &(hash, frame) in prints {
        bytes.extend_from_slice(&hash.to_le_bytes()[..3]);
        bytes.extend_from_slice(&frame.min(0xFF_FFFF).to_le_bytes()[..3]);
    }
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn decode_prints(text: &str) -> Result<Vec<Print>, String> {
    let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
    let mut n = 0_u32;
    let mut have = 0;
    for c in text.bytes() {
        if c == b'=' {
            break;
        }
        let v = B64.iter().position(|&x| x == c).ok_or_else(|| "the fingerprint has a character that does not belong".to_owned())? as u32;
        n = n << 6 | v;
        have += 1;
        if have == 4 {
            bytes.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]);
            n = 0;
            have = 0;
        }
    }
    match have {
        2 => bytes.push((n >> 4) as u8),
        3 => bytes.extend_from_slice(&[(n >> 10) as u8, (n >> 2) as u8]),
        _ => {}
    }
    if bytes.len() % 6 != 0 {
        return Err("the fingerprint is cut short".to_owned());
    }
    Ok(bytes.chunks(6).map(|c| (u32::from_le_bytes([c[0], c[1], c[2], 0]), u32::from_le_bytes([c[3], c[4], c[5], 0]))).collect())
}

/// Where a heard piece of sound is in the library.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub id: u64,
    /// Song frame minus heard frame.
    pub offset: i64,
    pub score: usize,
}

/// All songs, kept in memory, each saved to its own file.
pub struct Library {
    pub folder: PathBuf,
    pub songs: Vec<Song>,
    index: HashMap<u32, Vec<(u64, u32)>>,
    /// Files that could not be read when the library was loaded.
    pub problems: Vec<String>,
    /// [Claude] 1.0.6: the next song number. It only goes up, so a new song
    /// never takes the number (and file) of a deleted one that Undo may
    /// bring back.
    next_id: u64,
}

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Library {
    pub fn empty(folder: PathBuf) -> Self {
        Self { folder, songs: Vec::new(), index: HashMap::new(), problems: Vec::new(), next_id: 1 }
    }

    /// Reads every song file in the folder. A file that cannot be read is
    /// renamed to song-N.damaged.json and reported; the rest still load.
    pub fn load(folder: PathBuf) -> Self {
        let mut library = Self::empty(folder);
        let entries = match fs::read_dir(&library.folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return library,
            Err(error) => {
                library.problems.push(format!("The song library could not be read: {error}"));
                return library;
            }
        };
        let all: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
        // Every song-N file counts, damaged or left out too.
        for path in &all {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if let Some(n) = name.strip_prefix("song-").and_then(|rest| rest.split('.').next()).and_then(|n| n.parse::<u64>().ok()) {
                library.next_id = library.next_id.max(n + 1);
            }
        }
        let mut paths: Vec<PathBuf> = all
            .into_iter()
            .filter(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                name.starts_with("song-") && name.ends_with(".json") && !name.contains(".damaged")
            })
            .collect();
        paths.sort();
        for path in paths {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let read = fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| {
                let mut song: Song = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                song.prints = decode_prints(&song.fingerprint)?;
                song.fingerprint.clear();
                Ok(song)
            });
            match read {
                Ok(song) if library.songs.iter().any(|s| s.id == song.id) => {
                    library.problems.push(format!("{name} has the same number as another song, so it was left out."));
                }
                Ok(song) => library.songs.push(song),
                Err(error) => {
                    let kept = path.with_file_name(name.replace(".json", ".damaged.json"));
                    let note = match fs::rename(&path, &kept) {
                        Ok(()) => format!(" It was kept as {}.", kept.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                        Err(_) => " It could not be moved aside.".to_owned(),
                    };
                    library.problems.push(format!("The song file {name} could not be read, so that song is not shown: {error}.{note}"));
                }
            }
        }
        library.songs.sort_by_key(|s| s.id);
        library.reindex();
        library
    }

    pub fn path_of(&self, id: u64) -> PathBuf {
        self.folder.join(format!("song-{id}.json"))
    }

    pub fn get(&self, id: u64) -> Option<&Song> {
        self.songs.iter().find(|s| s.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Song> {
        self.songs.iter_mut().find(|s| s.id == id)
    }

    /// A new, empty song named "Song N" (not saved until it has something).
    pub fn create(&mut self) -> u64 {
        let id = self.new_id();
        let mut number = id;
        while self.songs.iter().any(|s| s.name == format!("Song {number}")) {
            number += 1;
        }
        self.songs.push(Song { salin_song: FILE_VERSION, id, name: format!("Song {number}"), created: now_unix(), ..Song::default() });
        id
    }

    /// Writes one song's file (to a temporary file first, so a failed write
    /// never leaves half a file).
    pub fn save(&self, id: u64) -> Result<(), String> {
        let song = self.get(id).ok_or_else(|| "that song is no longer in the library".to_owned())?;
        let mut copy = song.clone();
        copy.salin_song = FILE_VERSION;
        copy.fingerprint = encode_prints(&song.prints);
        let text = serde_json::to_string_pretty(&copy).map_err(|e| format!("could not write {}: {e}", copy.name))?;
        fs::create_dir_all(&self.folder).map_err(|e| format!("could not create the songs folder: {e}"))?;
        let path = self.path_of(id);
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, text).map_err(|e| format!("could not save {}: {e}", song.name))?;
        fs::rename(&temporary, &path).map_err(|e| {
            let _ = fs::remove_file(&temporary);
            format!("could not save {}: {e}", song.name)
        })
    }

    /// Removes a song and its file. Returns the song (for Undo).
    pub fn delete(&mut self, id: u64) -> Result<Song, String> {
        let path = self.path_of(id);
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("could not delete the song's file: {e}"))?;
        }
        let at = self.songs.iter().position(|s| s.id == id).ok_or_else(|| "that song is no longer in the library".to_owned())?;
        let song = self.songs.remove(at);
        self.reindex();
        Ok(song)
    }

    fn new_id(&mut self) -> u64 {
        let id = self.next_id.max(self.songs.iter().map(|s| s.id).max().unwrap_or(0) + 1);
        self.next_id = id + 1;
        id
    }

    /// Puts a deleted song back (Undo) and saves it. A song whose number is
    /// taken meanwhile gets a new number. When it cannot be saved it is
    /// taken out again and handed back, so Undo can keep it.
    pub fn restore(&mut self, mut song: Song) -> Result<(), (Song, String)> {
        if self.get(song.id).is_some() {
            song.id = self.new_id();
        }
        let id = song.id;
        self.next_id = self.next_id.max(id + 1);
        self.songs.push(song);
        self.songs.sort_by_key(|s| s.id);
        self.reindex();
        match self.save(id) {
            Ok(()) => Ok(()),
            Err(error) => {
                let at = self.songs.iter().position(|s| s.id == id).unwrap_or_else(|| unreachable!());
                let song = self.songs.remove(at);
                self.reindex();
                Err((song, error))
            }
        }
    }

    fn reindex(&mut self) {
        self.index.clear();
        for song in &self.songs {
            for &(hash, frame) in &song.prints {
                self.index.entry(hash).or_default().push((song.id, frame));
            }
        }
    }

    /// Adds fingerprint numbers to a song (see Song::add_prints).
    pub fn add_prints(&mut self, id: u64, prints: &[Print], from: f64, to: f64) {
        let Some(song) = self.get_mut(id) else { return };
        let added = song.add_prints(prints, from, to);
        for (hash, frame) in added {
            self.index.entry(hash).or_default().push((id, frame));
        }
    }

    /// Joins one song into another (the joined one starts delta seconds
    /// into the kept one), saves the kept one and deletes the other's file.
    pub fn merge(&mut self, keep: u64, join: u64, delta: f64) -> Result<(), String> {
        if keep == join {
            return Ok(());
        }
        let at = self.songs.iter().position(|s| s.id == join).ok_or_else(|| "that song is no longer in the library".to_owned())?;
        let other = self.songs.remove(at);
        match self.get_mut(keep) {
            Some(song) => song.absorb(other, delta),
            None => {
                self.songs.insert(at, other);
                return Err("the song to join is no longer in the library".to_owned());
            }
        }
        self.reindex();
        self.save(keep)?;
        let path = self.path_of(join);
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("could not delete the joined song's file: {e}"))?;
        }
        Ok(())
    }

    /// Which song (and where in it) a heard fingerprint is; skip leaves one
    /// song out.
    pub fn find(&self, heard: &[Print], skip: Option<u64>) -> Option<Found> {
        self.find_near(heard, skip, None)
    }

    /// [Claude] 1.0.6: like find, but for the song near (id, offset) the
    /// place nearest that offset is taken among the strong ones, so a
    /// chorus sung twice does not jump to its other copy.
    pub fn find_near(&self, heard: &[Print], skip: Option<u64>, near: Option<(u64, i64)>) -> Option<Found> {
        let mut counts: HashMap<(u64, i64), usize> = HashMap::new();
        for &(hash, frame) in heard {
            if let Some(hits) = self.index.get(&hash) {
                for &(id, song_frame) in hits {
                    if Some(id) != skip {
                        *counts.entry((id, song_frame as i64 - frame as i64)).or_default() += 1;
                    }
                }
            }
        }
        // A frame either way still counts (the sound's frames and the
        // song's frames need not line up exactly).
        let mut best: HashMap<u64, Found> = HashMap::new();
        for &(id, offset) in counts.keys() {
            let score = (-1..=1).map(|d| counts.get(&(id, offset + d)).copied().unwrap_or(0)).sum();
            let entry = best.entry(id).or_insert(Found { id, offset, score: 0 });
            if score > entry.score || (score == entry.score && counts.get(&(id, offset)) > counts.get(&(id, entry.offset))) {
                *entry = Found { id, offset, score };
            }
        }
        if let Some((id, expected)) = near {
            if let Some(top) = best.get(&id).copied() {
                let pick = counts
                    .keys()
                    .filter(|k| k.0 == id)
                    .map(|&(_, offset)| (offset, (-1..=1).map(|d| counts.get(&(id, offset + d)).copied().unwrap_or(0)).sum::<usize>()))
                    .filter(|&(_, score)| score >= MIN_SCORE && score * 2 >= top.score)
                    .min_by_key(|&(offset, score)| ((offset - expected).abs(), std::cmp::Reverse(score)));
                if let Some((offset, _)) = pick {
                    best.insert(id, Found { id, offset, score: top.score });
                }
            }
        }
        let mut ranked: Vec<Found> = best.into_values().collect();
        ranked.sort_by(|a, b| b.score.cmp(&a.score).then(a.id.cmp(&b.id)));
        let top = *ranked.first()?;
        let second = ranked.get(1).map(|f| f.score).unwrap_or(0);
        (top.score >= MIN_SCORE && top.score >= second * 2).then_some(top)
    }
}

/// The library folder inside Salin's folder.
pub fn folder(app_dir: &Path) -> PathBuf {
    app_dir.join(FOLDER)
}

/// [Claude] 1.0.6: what writing lyrics into a song file did.
pub struct Written {
    pub backup: Option<PathBuf>,
}

/// The files lyrics can be written into (their own tags).
pub const TAGGABLE: [&str; 6] = ["mp3", "flac", "m4a", "ogg", "opus", "aac"];
/// Sound-only files: lyrics beside them are .lrc; anything else gets .srt.
pub const AUDIO_ONLY: [&str; 9] = ["mp3", "flac", "m4a", "ogg", "opus", "aac", "wav", "wma", "m4b"];

pub fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The lyrics file that goes beside a media file: song.lrc or video.srt.
pub fn beside_path(media: &Path) -> PathBuf {
    if AUDIO_ONLY.contains(&extension(media).as_str()) { media.with_extension("lrc") } else { media.with_extension("srt") }
}

/// The copy of the original kept before lyrics are written into a file.
pub fn backup_path(media: &Path) -> PathBuf {
    let name = media.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    media.with_file_name(format!("{name}.salin-original"))
}

/// Writes the lyrics (LRC text) into the file's own tag. The original is
/// copied to song.mp3.salin-original first, unless a copy is already there
/// (the oldest original is the one kept).
pub fn write_into_file(media: &Path, lrc: &str) -> Result<Written, String> {
    if !TAGGABLE.contains(&extension(media).as_str()) {
        return Err("lyrics can only be written into MP3, FLAC, M4A, OGG, Opus and AAC files".to_owned());
    }
    let backup = backup_path(media);
    let made_backup = if backup.exists() {
        None
    } else {
        fs::copy(media, &backup).map_err(|e| format!("the original could not be copied, so nothing was written: {e}"))?;
        Some(backup)
    };
    let result = write_lyrics_tag(media, lrc);
    match result {
        Ok(()) => Ok(Written { backup: made_backup }),
        Err(error) => {
            // Nothing was written: the copy made just now is not needed.
            if let Some(copy) = &made_backup {
                let _ = fs::remove_file(copy);
            }
            Err(error)
        }
    }
}

/// [Claude] 1.0.6: only the file's own main tag is rewritten, and only its
/// lyrics change: everything else in it (pictures, unknown frames) is kept,
/// and the file's other tags are not touched. The lyrics are read back
/// afterwards, so a file that silently dropped them is reported.
fn write_lyrics_tag(media: &Path, lyrics: &str) -> Result<(), String> {
    use lofty::config::{ParseOptions, WriteOptions};
    use lofty::file::{AudioFile, FileType, TaggedFileExt};
    use lofty::tag::{ItemKey, MergeTag, SplitTag, TagExt};

    fn put<T>(tag: T, key: ItemKey, lyrics: &str) -> Result<T, String>
    where
        T: SplitTag,
        <T as SplitTag>::Remainder: MergeTag<Merged = T>,
    {
        let (rest, mut generic) = tag.split_tag();
        generic.remove_key(key.clone());
        if !generic.insert_text(key, lyrics.to_owned()) {
            return Err("this kind of file does not take lyrics".to_owned());
        }
        Ok(rest.merge_tag(generic))
    }

    fn read_error(e: impl std::fmt::Display) -> String {
        format!("the file's tags could not be read: {e}")
    }
    let kind = lofty::probe::Probe::open(media)
        .map_err(read_error)?
        .guess_file_type()
        .map_err(read_error)?
        .file_type()
        .ok_or_else(|| "the kind of file could not be told".to_owned())?;
    let open = || fs::File::open(media).map_err(|e| format!("the file could not be opened: {e}"));
    let parse = ParseOptions::new();
    let write = WriteOptions::default();
    let key = if matches!(kind, FileType::Mpeg | FileType::Aac) { ItemKey::UnsyncLyrics } else { ItemKey::Lyrics };
    let saved = match kind {
        FileType::Mpeg => put(lofty::mpeg::MpegFile::read_from(&mut open()?, parse).map_err(read_error)?.id3v2().cloned().unwrap_or_default(), key.clone(), lyrics)?.save_to_path(media, write),
        FileType::Aac => put(lofty::aac::AacFile::read_from(&mut open()?, parse).map_err(read_error)?.id3v2().cloned().unwrap_or_default(), key.clone(), lyrics)?.save_to_path(media, write),
        FileType::Flac => put(lofty::flac::FlacFile::read_from(&mut open()?, parse).map_err(read_error)?.vorbis_comments().cloned().unwrap_or_default(), key.clone(), lyrics)?.save_to_path(media, write),
        FileType::Vorbis => put(lofty::ogg::VorbisFile::read_from(&mut open()?, parse).map_err(read_error)?.vorbis_comments().clone(), key.clone(), lyrics)?.save_to_path(media, write),
        FileType::Opus => put(lofty::ogg::OpusFile::read_from(&mut open()?, parse).map_err(read_error)?.vorbis_comments().clone(), key.clone(), lyrics)?.save_to_path(media, write),
        FileType::Mp4 => put(lofty::mp4::Mp4File::read_from(&mut open()?, parse).map_err(read_error)?.ilst().cloned().unwrap_or_default(), key.clone(), lyrics)?.save_to_path(media, write),
        _ => return Err("lyrics can only be written into MP3, FLAC, M4A, OGG, Opus and AAC files".to_owned()),
    };
    saved.map_err(|e| format!("the lyrics could not be written: {e}"))?;
    let back = lofty::read_from_path(media).map_err(read_error)?;
    if back.tags().iter().any(|tag| tag.get_string(key.clone()) == Some(lyrics)) {
        Ok(())
    } else {
        Err("the file was saved, but the lyrics could not be read back from it".to_owned())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Made-up music: chords of three notes changing every quarter second,
    /// with a beat of noise bursts. Different seeds give different songs.
    pub(crate) fn music(seconds: f32, seed: u64) -> Vec<f32> {
        let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let mut random = move || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((state >> 33) as f32) / (1u64 << 31) as f32
        };
        let n = (seconds * SAMPLE_RATE as f32) as usize;
        let note = SAMPLE_RATE / 4;
        let mut out = vec![0.0_f32; n];
        let mut start = 0;
        while start < n {
            let freqs: Vec<f32> = (0..3).map(|_| 200.0 + random() * 3000.0).collect();
            for i in start..(start + note).min(n) {
                let t = i as f32 / SAMPLE_RATE as f32;
                let fade = (((i - start) as f32 / note as f32) * std::f32::consts::PI).sin();
                out[i] = freqs.iter().map(|f| (2.0 * std::f32::consts::PI * f * t).sin()).sum::<f32>() * 0.15 * fade;
            }
            for i in start..(start + 400).min(n) {
                out[i] += (random() - 0.5) * 0.3;
            }
            start += note;
        }
        out
    }

    pub(crate) fn noisy(clip: &[f32], gain: f32, noise: f32, seed: u64) -> Vec<f32> {
        let mut state = seed;
        clip.iter()
            .map(|s| {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s * gain + (((state >> 33) as f32) / (1u64 << 31) as f32 - 0.5) * noise
            })
            .collect()
    }

    pub(crate) fn library_with(songs: &[(u64, &[f32])]) -> Library {
        let mut library = Library::empty(PathBuf::from("unused"));
        for (seed, samples) in songs {
            let id = library.create();
            let prints = fingerprint_all(samples);
            let length = samples.len() as f64 / SAMPLE_RATE as f64;
            library.add_prints(id, &prints, 0.0, length);
            library.get_mut(id).unwrap().name = format!("seed {seed}");
        }
        library
    }

    #[test]
    fn a_clip_from_anywhere_finds_its_song_and_place() {
        let a = music(120.0, 1);
        let b = music(120.0, 2);
        let library = library_with(&[(1, &a), (2, &b)]);
        // 8 s from 47.3 s into song B, quieter and with noise on top.
        let from = (47.3 * SAMPLE_RATE as f64) as usize + 137;
        let clip = noisy(&b[from..from + 8 * SAMPLE_RATE], 0.4, 0.05, 9);
        let found = library.find(&fingerprint_all(&clip), None).expect("the song is found");
        assert_eq!(found.id, 2);
        let place = found.offset as f64 * FRAME_SECONDS;
        assert!((place - 47.3).abs() < 0.1, "found at {place:.2} s");
        // Song A's own clip is found as A.
        let clip = noisy(&a[5 * SAMPLE_RATE..13 * SAMPLE_RATE], 1.2, 0.02, 3);
        assert_eq!(library.find(&fingerprint_all(&clip), None).map(|f| f.id), Some(1));
    }

    #[test]
    fn other_music_and_noise_are_not_a_song() {
        let a = music(120.0, 1);
        let library = library_with(&[(1, &a)]);
        let other = music(10.0, 77);
        assert_eq!(library.find(&fingerprint_all(&other), None), None);
        let hiss = noisy(&vec![0.0; 10 * SAMPLE_RATE], 1.0, 0.2, 5);
        assert_eq!(library.find(&fingerprint_all(&hiss), None), None);
        let silence = vec![0.0_f32; 10 * SAMPLE_RATE];
        assert!(fingerprint_all(&silence).is_empty());
    }

    #[test]
    fn fingerprint_is_small() {
        let a = music(240.0, 4);
        let prints = fingerprint_all(&a);
        let text = encode_prints(&prints);
        assert!(text.len() < 150_000, "{} bytes for 4 minutes", text.len());
        assert_eq!(decode_prints(&text).unwrap(), prints);
    }

    #[test]
    fn kept_part_matches_the_whole() {
        // A window's fingerprint (with sound around it) matches the same part of the whole.
        let a = music(30.0, 6);
        let whole = fingerprint_all(&a);
        let base = 300_u32;
        let from = base as usize * HOP;
        let part = fingerprint(&a[from..from + 13 * SAMPLE_RATE], base, base + 31, base + 31 * 11);
        let shared = part.iter().filter(|p| whole.contains(p)).count();
        assert!(shared * 10 >= part.len() * 8, "{shared} of {} shared", part.len());
    }

    #[test]
    fn takes_settle_and_edits_win() {
        let mut song = Song::default();
        let i = song.add_take(10.0, 13.0, "I walk alone".to_owned());
        assert!(!song.lines[i].settled());
        song.add_take(10.2, 13.1, "I walk along".to_owned());
        assert_eq!(song.lines.len(), 1, "an overlapping hearing is the same line");
        assert!(!song.lines[0].settled());
        song.add_take(9.9, 12.8, "i walk ALONE!".to_owned());
        assert!(song.lines[0].settled());
        assert_eq!(wording(song.lines[0].best()), "i walk alone");
        song.lines[0].edited = Some("I walk alone tonight".to_owned());
        song.add_take(10.0, 13.0, "something else".to_owned());
        song.add_take(10.0, 13.0, "something else".to_owned());
        assert_eq!(song.lines[0].best(), "I walk alone tonight");
        // A line earlier in the song is a new line, in order.
        song.add_take(2.0, 4.0, "first".to_owned());
        assert_eq!(song.lines[0].best(), "first");
        assert_eq!(song.settled_count(), 1);
        // Instrumental parts (empty takes) are not lyrics.
        song.add_take(20.0, 25.0, String::new());
        assert_eq!(song.lyric_lines().count(), 2);
        assert!(song.lines_cover(20.0, 25.0) > 0.99);
    }

    #[test]
    fn a_later_recording_joins_with_its_lines_and_print() {
        let a = music(60.0, 8);
        let mut library = Library::empty(PathBuf::from("unused"));
        let first = library.create();
        library.add_prints(first, &fingerprint_all(&a[..30 * SAMPLE_RATE]), 0.0, 30.0);
        library.get_mut(first).unwrap().add_take(5.0, 8.0, "early line".to_owned());
        // The second recording started 25 s into the song.
        let second = library.create();
        let later = fingerprint_all(&a[25 * SAMPLE_RATE..]);
        library.add_prints(second, &later, 0.0, 35.0);
        library.get_mut(second).unwrap().add_take(10.0, 13.0, "late line".to_owned());
        library.folder = std::env::temp_dir().join(format!("salin-songs-join-{}", std::process::id()));
        library.merge(first, second, 25.0).unwrap();
        assert!(library.get(second).is_none());
        let song = library.get(first).unwrap();
        let texts: Vec<&str> = song.lines.iter().map(|l| l.best()).collect();
        assert_eq!(texts, vec!["early line", "late line"]);
        assert_eq!(song.lines[1].start, 35.0);
        assert_eq!(song.covered, vec![[0.0, 60.0]]);
        // A clip from the second half is found in the joined song.
        let clip = &a[50 * SAMPLE_RATE..58 * SAMPLE_RATE];
        let found = library.find(&fingerprint_all(clip), None).unwrap();
        assert_eq!(found.id, first);
        assert!((found.offset as f64 * FRAME_SECONDS - 50.0).abs() < 0.1);
        let _ = fs::remove_dir_all(&library.folder);
    }

    #[test]
    fn library_saves_loads_and_keeps_damaged_files_aside() {
        let dir = std::env::temp_dir().join(format!("salin-songs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut library = Library::empty(dir.clone());
        let id = library.create();
        let a = music(20.0, 3);
        library.add_prints(id, &fingerprint_all(&a), 0.0, 20.0);
        library.get_mut(id).unwrap().add_take(1.0, 3.0, "hello".to_owned());
        library.save(id).unwrap();
        fs::write(dir.join("song-7.json"), "{ not json").unwrap();
        let loaded = Library::load(dir.clone());
        assert_eq!(loaded.songs.len(), 1);
        assert_eq!(loaded.songs[0].name, "Song 1");
        assert_eq!(loaded.songs[0].prints, library.get(id).unwrap().prints);
        assert_eq!(loaded.songs[0].lines[0].best(), "hello");
        assert_eq!(loaded.problems.len(), 1);
        assert!(dir.join("song-7.damaged.json").exists());
        assert!(loaded.find(&fingerprint_all(&a[4 * SAMPLE_RATE..12 * SAMPLE_RATE]), None).is_some());
        // Delete and Undo.
        let mut loaded = loaded;
        let song = loaded.delete(id).unwrap();
        assert!(!dir.join("song-1.json").exists());
        loaded.restore(song).unwrap();
        assert!(dir.join("song-1.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// [Claude] 1.0.6: a new song never takes a deleted song's number, so
    /// Undo brings the deleted one back next to it.
    #[test]
    fn undo_after_a_new_song_keeps_both() {
        let dir = std::env::temp_dir().join(format!("salin-songs-undo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut library = Library::empty(dir.clone());
        for text in ["one", "two"] {
            let id = library.create();
            library.get_mut(id).unwrap().add_take(1.0, 3.0, text.to_owned());
            library.save(id).unwrap();
        }
        let deleted = library.delete(2).unwrap();
        let new = library.create();
        assert_ne!(new, 2, "the deleted song's number is not reused");
        library.get_mut(new).unwrap().add_take(1.0, 3.0, "three".to_owned());
        library.save(new).unwrap();
        library.restore(deleted).map_err(|e| e.1).unwrap();
        assert_eq!(library.songs.len(), 3);
        assert_eq!(library.get(2).unwrap().lines[0].best(), "two");
        assert!(dir.join("song-2.json").exists() && dir.join(format!("song-{new}.json")).exists());
        // Loading counts every song file, so numbers keep going up.
        let mut loaded = Library::load(dir.clone());
        let gone = loaded.delete(new).unwrap();
        assert!(loaded.create() > new);
        // A restore that cannot be saved hands the song back.
        loaded.folder = dir.join("missing").join("\0bad");
        let _ = fs::write(dir.join("missing"), "a file where the folder should be");
        let back = loaded.restore(gone);
        assert!(back.is_err(), "saving under a file must fail");
        assert_eq!(back.err().map(|e| e.0.lines[0].best().to_owned()), Some("three".to_owned()));
        let _ = fs::remove_dir_all(&dir);
    }

    /// [Claude] 1.0.6: a part sung twice matches in both places; near the
    /// expected place, that place is taken.
    #[test]
    fn a_repeated_part_is_found_near_where_it_was_expected() {
        let chorus = music(10.0, 5);
        let mut song = music(10.0, 6);
        song.extend_from_slice(&chorus);
        song.extend(music(10.0, 7));
        song.extend_from_slice(&chorus);
        song.extend(music(10.0, 8));
        let library = library_with(&[(1, &song)]);
        let clip = &chorus[SAMPLE_RATE..9 * SAMPLE_RATE];
        let heard = fingerprint_all(clip);
        for expected in [11.0, 31.0] {
            let found = library.find_near(&heard, None, Some((1, frame_at(expected)))).expect("found");
            let place = found.offset as f64 * FRAME_SECONDS;
            assert!((place - expected).abs() < 0.2, "expected {expected}, found {place:.2}");
        }
    }

    /// [Claude] 1.0.6: writing lyrics into a file changes only its lyrics:
    /// the title and an unknown private frame stay, and the tag holds the
    /// timed lines without Salin's [ti:]/[re:] lines.
    #[test]
    fn lyrics_go_into_the_tag_and_the_rest_stays() {
        let dir = std::env::temp_dir().join(format!("salin-songs-tag-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // An MP3: an ID3v2.3 tag with a title and a PRIV frame, then frames
        // of silence (MPEG-1 Layer III, 128 kbps, 44.1 kHz).
        let frame = |id: &[u8; 4], data: &[u8]| {
            let mut f = id.to_vec();
            f.extend_from_slice(&(data.len() as u32).to_be_bytes());
            f.extend_from_slice(&[0, 0]);
            f.extend_from_slice(data);
            f
        };
        let mut frames = frame(b"TIT2", b"\0Keep me");
        frames.extend(frame(b"PRIV", b"salin.test\0\x01\x02\x03"));
        let size = frames.len() as u32;
        let mut mp3 = b"ID3\x03\x00\x00".to_vec();
        mp3.extend_from_slice(&[(size >> 21) as u8 & 0x7f, (size >> 14) as u8 & 0x7f, (size >> 7) as u8 & 0x7f, size as u8 & 0x7f]);
        mp3.extend(frames);
        for _ in 0..20 {
            let mut audio = vec![0xFF, 0xFB, 0x90, 0x00];
            audio.resize(417, 0);
            mp3.extend(audio);
        }
        let path = dir.join("song.mp3");
        fs::write(&path, &mp3).unwrap();
        let mut song = Song { name: "Song 9".to_owned(), ..Song::default() };
        song.add_take(1.0, 3.0, "Hello there".to_owned());
        let text = song.to_lrc_lines(0.0);
        assert!(!text.contains("[ti:") && !text.contains("[re:"));
        let written = write_into_file(&path, &text).unwrap();
        assert!(written.backup.is_some_and(|b| b.exists()));
        let bytes = fs::read(&path).unwrap();
        let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(has(b"Keep me"), "the title stays");
        assert!(has(b"PRIV") && has(b"salin.test"), "the unknown frame stays");
        assert!(has(b"USLT") && has(b"Hello there"), "the lyrics are in");
        // A second write keeps the first original.
        assert!(write_into_file(&path, &text).unwrap().backup.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lrc_and_srt_exports() {
        let mut song = Song { name: "Song 2".to_owned(), ..Song::default() };
        song.add_take(61.5, 64.0, "Hello there".to_owned());
        song.add_take(70.0, 72.0, String::new());
        let lrc = song.to_lrc(0.0);
        assert!(lrc.contains("[ti:Song 2]"));
        assert!(lrc.contains("[01:01.50]Hello there\n"));
        assert_eq!(lrc.matches("\n[0").count(), 1, "instrumental parts are left out");
        assert_eq!(song.to_srt(0.0), "1\n00:01:01,500 --> 00:01:04,000\nHello there\n\n");
        assert!(beside_path(Path::new("a/b.mp3")).ends_with("b.lrc"));
        assert!(beside_path(Path::new("a/b.mkv")).ends_with("b.srt"));
        assert!(backup_path(Path::new("a/b.mp3")).ends_with("b.mp3.salin-original"));
    }
}
