//! VoiceID: people (cards) with voiceprints from clips you mark, grouped in
//! collections, and the matching that names who said each translated line.
//!
//! Only voiceprints are kept (numbers, in voiceid/voiceid.json). No audio is
//! saved: a clip records how much speech it had and when it was added.

use crate::diarize::{Grouping, ScanDetail};
use crate::voiceprint::{self, EMBEDDING_SIZE};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const FOLDER: &str = "voiceid";
pub const STORE_FILE: &str = "voiceid.json";
const STORE_VERSION: u32 = 1;

/// Colours new cards get, in turn. Bright enough to read on video and on
/// Salin's dark panels, and far enough apart to tell apart.
pub const CARD_COLOURS: [[u8; 3]; 10] = [
    [255, 138, 128],
    [129, 212, 250],
    [255, 213, 79],
    [165, 214, 167],
    [206, 147, 216],
    [255, 171, 64],
    [128, 222, 234],
    [244, 143, 177],
    [197, 225, 165],
    [179, 157, 219],
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: u64,
    /// Seconds of speech the voiceprints came from (silence removed).
    pub speech_seconds: f32,
    /// When it was added (seconds since 1970).
    pub added: u64,
    /// One voiceprint per piece of about 3 s.
    pub voiceprints: Vec<Vec<f32>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: u64,
    pub name: String,
    pub color: [u8; 3],
    pub collection: Option<u64>,
    /// Off: kept, but never used to name a line.
    pub enabled: bool,
    pub clips: Vec<Clip>,
}

impl Card {
    pub fn speech_seconds(&self) -> f32 {
        self.clips.iter().map(|clip| clip.speech_seconds).sum()
    }

    /// The card's voice: the average direction of all its voiceprints.
    pub fn centroid(&self) -> Option<Vec<f32>> {
        let mut sum = vec![0.0_f32; EMBEDDING_SIZE];
        let mut count = 0;
        for print in self.clips.iter().flat_map(|clip| clip.voiceprints.iter()) {
            if print.len() == EMBEDDING_SIZE {
                for (total, value) in sum.iter_mut().zip(print) {
                    *total += value;
                }
                count += 1;
            }
        }
        if count == 0 {
            return None;
        }
        voiceprint::normalized(sum)
    }
}

/// How much speech a card has, as shown by its quality meter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Empty,
    Weak,
    Fair,
    Good,
}

pub const FAIR_SECONDS: f32 = 10.0;
pub const GOOD_SECONDS: f32 = 30.0;

pub fn quality(seconds: f32) -> Quality {
    if seconds <= 0.0 {
        Quality::Empty
    } else if seconds < FAIR_SECONDS {
        Quality::Weak
    } else if seconds < GOOD_SECONDS {
        Quality::Fair
    } else {
        Quality::Good
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub version: u32,
    /// The voiceprint model the voiceprints were made with.
    pub model: String,
    pub next_id: u64,
    pub collections: Vec<Collection>,
    pub cards: Vec<Card>,
}

impl Default for Store {
    fn default() -> Self {
        Self { version: STORE_VERSION, model: voiceprint::MODEL_ID.to_owned(), next_id: 1, collections: Vec::new(), cards: Vec::new() }
    }
}

impl Store {
    pub fn new_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    pub fn card(&self, id: u64) -> Option<&Card> {
        self.cards.iter().find(|card| card.id == id)
    }

    pub fn card_mut(&mut self, id: u64) -> Option<&mut Card> {
        self.cards.iter_mut().find(|card| card.id == id)
    }

    pub fn collection_name(&self, id: Option<u64>) -> Option<&str> {
        let id = id?;
        self.collections.iter().find(|c| c.id == id).map(|c| c.name.as_str())
    }

    /// A new card with the next free colour and a numbered name.
    pub fn add_card(&mut self, name: Option<String>, collection: Option<u64>) -> u64 {
        let id = self.new_id();
        let color = CARD_COLOURS[self.cards.len() % CARD_COLOURS.len()];
        let name = name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| self.unused_name("Person"));
        self.cards.push(Card { id, name, color, collection, enabled: true, clips: Vec::new() });
        id
    }

    pub fn add_collection(&mut self, name: Option<String>) -> u64 {
        let id = self.new_id();
        let name = name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
            let mut n = 1;
            loop {
                let candidate = format!("Collection {n}");
                if !self.collections.iter().any(|c| c.name == candidate) {
                    break candidate;
                }
                n += 1;
            }
        });
        self.collections.push(Collection { id, name });
        id
    }

    /// Removes a collection; its cards stay, with no collection.
    pub fn remove_collection(&mut self, id: u64) {
        self.collections.retain(|c| c.id != id);
        for card in &mut self.cards {
            if card.collection == Some(id) {
                card.collection = None;
            }
        }
    }

    fn unused_name(&self, base: &str) -> String {
        let mut n = self.cards.len() + 1;
        loop {
            let candidate = format!("{base} {n}");
            if !self.cards.iter().any(|card| card.name == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    pub fn add_clip(&mut self, card: u64, voiceprints: Vec<Vec<f32>>, speech_seconds: f32) -> Option<u64> {
        let id = self.new_id();
        let added = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let card = self.card_mut(card)?;
        card.clips.push(Clip { id, speech_seconds, added, voiceprints });
        Some(id)
    }

    /// True when the voiceprints were made with a different model than the one
    /// Salin uses now; they can't be compared and need new clips.
    pub fn model_mismatch(&self) -> bool {
        self.model != voiceprint::MODEL_ID && self.cards.iter().any(|card| !card.clips.is_empty())
    }
}

pub fn folder(app_dir: &Path) -> PathBuf {
    app_dir.join(FOLDER)
}

pub fn store_path(app_dir: &Path) -> PathBuf {
    folder(app_dir).join(STORE_FILE)
}

pub enum Loaded {
    Missing,
    Ok(Store),
    /// Could not be read or parsed; copied aside so a save doesn't destroy it.
    Damaged { error: String, kept_as: Option<PathBuf> },
}

pub fn load(path: &Path) -> Loaded {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Loaded::Missing,
        Err(error) => return damaged(path, format!("could not read {}: {error}", path.display())),
    };
    match serde_json::from_str::<Store>(&text) {
        Ok(store) => Loaded::Ok(store),
        Err(error) => damaged(path, format!("{} is not valid VoiceID data: {error}", path.display())),
    }
}

fn damaged(path: &Path, error: String) -> Loaded {
    let backup = path.with_extension("damaged.json");
    let kept_as = fs::copy(path, &backup).ok().map(|_| backup);
    Loaded::Damaged { error, kept_as }
}

/// Writes a temporary file first, then replaces voiceid.json.
pub fn save(path: &Path, store: &Store) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;
    }
    let json = serde_json::to_string(store).context("could not encode the VoiceID data")?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, json).with_context(|| format!("could not write {}", temporary.display()))?;
    fs::rename(&temporary, path).with_context(|| format!("could not replace {}", path.display()))?;
    Ok(())
}

/// What a line shows when Salin is unsure who said it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhenUnsure {
    /// No name.
    Nothing,
    /// The best guess with a question mark: "Name?".
    Guess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelStyle {
    /// "Name: text" in the normal subtitle colour.
    Name,
    /// The line in the person's colour, no name.
    Colour,
    /// "Name: text" in the person's colour.
    Both,
}

/// VoiceID's matching and label settings (saved in settings.json).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchSettings {
    /// Name the speaker of each translated line.
    pub enabled: bool,
    /// Only cards in this collection are used; None uses every card.
    pub collection: Option<u64>,
    /// How alike (0–1) a line's voice and a card must be to show the name.
    pub confidence: f32,
    /// How much better the best card must be than the next best.
    pub lead: f32,
    /// Lines shorter than this (seconds of speech) get no name.
    pub min_speech: f32,
    pub when_unsure: WhenUnsure,
    /// How far below "confidence" still counts as a guess.
    pub guess_range: f32,
    pub show_percent: bool,
    pub style: LabelStyle,
    /// [Claude] 1.0.1: remove music and background sound from each line
    /// before comparing it (when the voice isolation models are installed).
    pub clean_live: bool,
    /// [Claude] 1.0.1: Find speakers and voice isolation on the VoiceID page.
    pub find: FindSettings,
}

impl Default for MatchSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            collection: None,
            confidence: 0.45,
            lead: 0.08,
            min_speech: 1.0,
            when_unsure: WhenUnsure::Nothing,
            guess_range: 0.10,
            show_percent: false,
            style: LabelStyle::Both,
            clean_live: true,
            find: FindSettings::default(),
        }
    }
}

/// [Claude] 1.0.1: what happens to speech where two people talk at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlapMode {
    /// Left out of voiceprints (each voice stays clean).
    Skip,
    /// Used like any other speech.
    Keep,
}

/// [Claude] 1.0.1: Find speakers and voice isolation settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FindSettings {
    /// Remove music, laughter and sound effects before finding speakers and
    /// making voiceprints.
    pub isolate: bool,
    /// 0–1: how much of the non-voice sound is removed.
    pub strength: f32,
    /// 0: find out how many people there are; otherwise exactly this many.
    pub speakers: u32,
    /// 0–1: strict keeps similar voices apart (may split one person in two),
    /// loose joins them (may merge two people).
    pub strictness: f32,
    /// Pieces shorter than this (seconds) are left out.
    pub shortest: f32,
    /// Silences shorter than this (seconds) inside one person's speech don't
    /// split it.
    pub gap: f32,
    /// Seconds added before and after each piece.
    pub padding: f32,
    pub overlap: OverlapMode,
    /// Speakers with less speech than this (seconds) go to Unsorted.
    pub smallest_group: f32,
    pub detail: ScanDetail,
    /// 0–1: speakers at least this alike get a "same voice?" link.
    pub link_at: f32,
    /// Coloured wave badges on the video for whoever is talking.
    pub badges: bool,
}

impl Default for FindSettings {
    fn default() -> Self {
        Self {
            isolate: true,
            strength: 0.9,
            speakers: 0,
            strictness: 0.5,
            shortest: 0.5,
            gap: 0.5,
            padding: 0.1,
            overlap: OverlapMode::Skip,
            smallest_group: 2.0,
            detail: ScanDetail::Normal,
            link_at: 0.6,
            badges: true,
        }
    }
}

impl FindSettings {
    pub fn grouping(&self) -> Grouping {
        Grouping {
            speakers: (self.speakers > 0).then_some(self.speakers as usize),
            threshold: 0.95 - 0.5 * self.strictness.clamp(0.0, 1.0),
            shortest: self.shortest,
            gap: self.gap,
            padding: self.padding,
            smallest_group: self.smallest_group,
        }
    }
}

/// [Claude] 1.0.1: a clip whose voice is less alike than this to the rest of
/// its card is flagged (it was probably given to the wrong person).
pub const ODD_CLIP: f32 = 0.35;
/// [Claude] 1.0.1: two cards at least this alike get a warning.
pub const SIMILAR_CARDS: f32 = 0.70;

fn mean_print<'a>(prints: impl Iterator<Item = &'a Vec<f32>>) -> Option<Vec<f32>> {
    let mut sum = vec![0.0_f32; EMBEDDING_SIZE];
    let mut count = 0;
    for print in prints {
        if print.len() == EMBEDDING_SIZE {
            for (total, value) in sum.iter_mut().zip(print) {
                *total += value;
            }
            count += 1;
        }
    }
    if count == 0 { None } else { voiceprint::normalized(sum) }
}

/// [Claude] 1.0.1: clips that don't sound like the rest of their card: the
/// clip's index and how alike (0–1) it is to the card's other clips.
pub fn odd_clips(card: &Card) -> Vec<(usize, f32)> {
    if card.clips.len() < 2 {
        return Vec::new();
    }
    let mut odd = Vec::new();
    for (index, clip) in card.clips.iter().enumerate() {
        let (Some(mine), Some(rest)) = (
            mean_print(clip.voiceprints.iter()),
            mean_print(card.clips.iter().enumerate().filter(|(i, _)| *i != index).flat_map(|(_, c)| c.voiceprints.iter())),
        ) else {
            continue;
        };
        let score = voiceprint::similarity(&mine, &rest);
        if score < ODD_CLIP {
            odd.push((index, score));
        }
    }
    odd
}

/// [Claude] 1.0.1: pairs of cards that sound very alike, most alike first.
pub fn similar_cards(store: &Store) -> Vec<(u64, u64, f32)> {
    let voices: Vec<(u64, Vec<f32>)> = store.cards.iter().filter_map(|card| Some((card.id, card.centroid()?))).collect();
    let mut pairs = Vec::new();
    for (i, (a, va)) in voices.iter().enumerate() {
        for (b, vb) in &voices[i + 1..] {
            let score = voiceprint::similarity(va, vb);
            if score >= SIMILAR_CARDS {
                pairs.push((*a, *b, score));
            }
        }
    }
    pairs.sort_by(|x, y| y.2.total_cmp(&x.2));
    pairs
}

/// Who said a line, as shown on it.
#[derive(Clone, Debug, PartialEq)]
pub struct SpeakerLabel {
    pub card: u64,
    pub name: String,
    pub color: [u8; 3],
    /// 0–1 likeness to the card.
    pub score: f32,
    /// Shown as a guess ("Name?").
    pub unsure: bool,
}

/// The result of comparing one voiceprint with the cards.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchResult {
    /// Best card and its score.
    pub best: Option<(u64, f32)>,
    /// Second best card and its score.
    pub second: Option<(u64, f32)>,
    pub label: Option<SpeakerLabel>,
}

struct CardVoice {
    id: u64,
    name: String,
    color: [u8; 3],
    centroid: Vec<f32>,
}

/// The cards in use, ready to compare against. Rebuilt whenever cards or
/// settings change; shared with the translation engine.
pub struct Matcher {
    pub settings: MatchSettings,
    voices: Vec<CardVoice>,
}

impl Matcher {
    pub fn new(store: &Store, settings: &MatchSettings) -> Self {
        let voices = if store.model_mismatch() {
            Vec::new()
        } else {
            store
                .cards
                .iter()
                .filter(|card| card.enabled && (settings.collection.is_none() || card.collection == settings.collection))
                .filter_map(|card| Some(CardVoice { id: card.id, name: card.name.clone(), color: card.color, centroid: card.centroid()? }))
                .collect()
        };
        Self { settings: settings.clone(), voices }
    }

    /// True when naming is on and at least one card has a voice.
    pub fn is_active(&self) -> bool {
        self.settings.enabled && !self.voices.is_empty()
    }

    pub fn card_count(&self) -> usize {
        self.voices.len()
    }

    /// Compares a line's voiceprint with every card in use.
    pub fn compare(&self, print: &[f32]) -> MatchResult {
        let mut scores: Vec<(usize, f32)> = self
            .voices
            .iter()
            .enumerate()
            .map(|(index, voice)| (index, voiceprint::similarity(print, &voice.centroid)))
            .collect();
        scores.sort_by(|a, b| b.1.total_cmp(&a.1));
        let best = scores.first().copied();
        let second = scores.get(1).copied();
        let s = &self.settings;
        let label = best.and_then(|(index, score)| {
            let lead = second.map(|(_, other)| score - other).unwrap_or(1.0);
            let sure = score >= s.confidence && lead >= s.lead;
            let guess = !sure && s.when_unsure == WhenUnsure::Guess && score >= s.confidence - s.guess_range;
            (sure || guess).then(|| {
                let voice = &self.voices[index];
                SpeakerLabel { card: voice.id, name: voice.name.clone(), color: voice.color, score, unsure: !sure }
            })
        });
        MatchResult {
            best: best.map(|(index, score)| (self.voices[index].id, score)),
            second: second.map(|(index, score)| (self.voices[index].id, score)),
            label,
        }
    }
}

/// The name part of a line: "Name", "Name?", "Name (82%)".
pub fn name_tag(label: &SpeakerLabel, show_percent: bool) -> String {
    let mut tag = label.name.clone();
    if label.unsure {
        tag.push('?');
    }
    if show_percent {
        tag.push_str(&format!(" ({:.0}%)", label.score * 100.0));
    }
    tag
}

/// The line as shown on screen, and its colour (None: the normal colour).
pub fn shown_line(text: &str, label: Option<&SpeakerLabel>, settings: &MatchSettings) -> (String, Option<[u8; 3]>) {
    let Some(label) = label else { return (text.to_owned(), None) };
    let tag = name_tag(label, settings.show_percent);
    match settings.style {
        LabelStyle::Name => (format!("{tag}: {text}"), None),
        LabelStyle::Colour if settings.show_percent => (format!("({:.0}%) {text}", label.score * 100.0), Some(label.color)),
        LabelStyle::Colour => (text.to_owned(), Some(label.color)),
        LabelStyle::Both => (format!("{tag}: {text}"), Some(label.color)),
    }
}

/// The line as written to Copy, TXT and SRT: always "Name: text" (a colour
/// can't be written to text), without the percentage.
pub fn exported_line(text: &str, label: Option<&SpeakerLabel>) -> String {
    match label {
        Some(label) => format!("{}: {text}", name_tag(label, false)),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(direction: usize) -> Vec<f32> {
        let mut v = vec![0.0; EMBEDDING_SIZE];
        v[direction] = 1.0;
        v
    }

    fn mixed(a: usize, b: usize, weight_b: f32) -> Vec<f32> {
        let mut v = vec![0.0; EMBEDDING_SIZE];
        v[a] = 1.0 - weight_b;
        v[b] = weight_b;
        voiceprint::normalized(v).unwrap()
    }

    fn store_with_two_people() -> (Store, u64, u64) {
        let mut store = Store::default();
        let group = store.add_collection(Some("Group".to_owned()));
        let a = store.add_card(Some("Ana".to_owned()), Some(group));
        let b = store.add_card(Some("Bea".to_owned()), Some(group));
        store.add_clip(a, vec![print(0)], 5.0);
        store.add_clip(b, vec![print(1)], 5.0);
        (store, a, b)
    }

    #[test]
    fn clear_match_is_named() {
        let (store, a, _) = store_with_two_people();
        let matcher = Matcher::new(&store, &MatchSettings::default());
        let result = matcher.compare(&mixed(0, 1, 0.1));
        let label = result.label.unwrap();
        assert_eq!(label.card, a);
        assert!(!label.unsure);
    }

    #[test]
    fn close_call_gets_no_name_or_a_guess() {
        let (store, a, _) = store_with_two_people();
        let mut settings = MatchSettings::default();
        let between = mixed(0, 1, 0.48);
        assert!(Matcher::new(&store, &settings).compare(&between).label.is_none());
        settings.when_unsure = WhenUnsure::Guess;
        let label = Matcher::new(&store, &settings).compare(&between).label.unwrap();
        assert_eq!(label.card, a);
        assert!(label.unsure);
    }

    #[test]
    fn unknown_voice_gets_no_name() {
        let (store, _, _) = store_with_two_people();
        let matcher = Matcher::new(&store, &MatchSettings::default());
        assert!(matcher.compare(&print(5)).label.is_none());
    }

    #[test]
    fn collection_and_switched_off_cards_are_left_out() {
        let (mut store, a, b) = store_with_two_people();
        let other = store.add_collection(Some("Other".to_owned()));
        let mut settings = MatchSettings { collection: Some(other), ..MatchSettings::default() };
        assert_eq!(Matcher::new(&store, &settings).card_count(), 0);
        settings.collection = None;
        store.card_mut(b).unwrap().enabled = false;
        let matcher = Matcher::new(&store, &settings);
        assert_eq!(matcher.card_count(), 1);
        assert_eq!(matcher.compare(&print(1)).best.unwrap().0, a);
    }

    #[test]
    fn labels_follow_the_style() {
        let label = SpeakerLabel { card: 1, name: "Ana".to_owned(), color: [1, 2, 3], score: 0.82, unsure: false };
        let mut s = MatchSettings::default();
        assert_eq!(shown_line("Hi.", Some(&label), &s), ("Ana: Hi.".to_owned(), Some([1, 2, 3])));
        s.style = LabelStyle::Name;
        assert_eq!(shown_line("Hi.", Some(&label), &s), ("Ana: Hi.".to_owned(), None));
        s.style = LabelStyle::Colour;
        assert_eq!(shown_line("Hi.", Some(&label), &s), ("Hi.".to_owned(), Some([1, 2, 3])));
        s.style = LabelStyle::Both;
        s.show_percent = true;
        let guess = SpeakerLabel { unsure: true, ..label.clone() };
        assert_eq!(shown_line("Hi.", Some(&guess), &s).0, "Ana? (82%): Hi.");
        assert_eq!(exported_line("Hi.", Some(&guess)), "Ana?: Hi.");
        assert_eq!(exported_line("Hi.", None), "Hi.");
    }

    #[test]
    fn store_round_trip_and_damaged_file() {
        let dir = std::env::temp_dir().join(format!("salin-voiceid-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = store_path(&dir);
        let (store, _, _) = store_with_two_people();
        save(&path, &store).unwrap();
        match load(&path) {
            Loaded::Ok(loaded) => assert_eq!(loaded, store),
            _ => panic!("did not load"),
        }
        fs::write(&path, "{ nope").unwrap();
        assert!(matches!(load(&path), Loaded::Damaged { kept_as: Some(_), .. }));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_a_collection_keeps_its_cards() {
        let (mut store, a, _) = store_with_two_people();
        let group = store.card(a).unwrap().collection.unwrap();
        store.remove_collection(group);
        assert_eq!(store.cards.len(), 2);
        assert!(store.cards.iter().all(|card| card.collection.is_none()));
    }

    #[test]
    fn odd_clip_and_similar_cards_are_found() {
        let (mut store, a, b) = store_with_two_people();
        store.add_clip(a, vec![print(0), mixed(0, 2, 0.1)], 5.0);
        assert!(odd_clips(store.card(a).unwrap()).is_empty());
        store.add_clip(a, vec![print(1)], 5.0);
        let odd = odd_clips(store.card(a).unwrap());
        assert_eq!(odd.len(), 1);
        assert_eq!(odd[0].0, 2);
        assert!(similar_cards(&store).is_empty());
        store.add_clip(b, vec![print(0), print(0), print(0)], 5.0);
        let c = store.add_card(Some("Cy".to_owned()), None);
        store.add_clip(c, vec![mixed(1, 0, 0.45)], 5.0);
        assert!(similar_cards(&store).iter().any(|(x, y, _)| (*x == b && *y == c) || (*x == c && *y == b)));
    }

    #[test]
    fn old_settings_get_find_defaults() {
        let s: MatchSettings = serde_json::from_str(r#"{ "confidence": 0.5 }"#).unwrap();
        assert_eq!(s.confidence, 0.5);
        assert_eq!(s.find, FindSettings::default());
        assert!(s.clean_live);
    }

    #[test]
    fn quality_steps() {
        assert_eq!(quality(0.0), Quality::Empty);
        assert_eq!(quality(4.0), Quality::Weak);
        assert_eq!(quality(12.0), Quality::Fair);
        assert_eq!(quality(45.0), Quality::Good);
    }
}
