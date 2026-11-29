use crate::voiceid::SpeakerLabel;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationMode {
    AutoNonEnglish,
    AlwaysEnglish,
    Manual,
}

/// [Claude] 1.0.6: Music mode: lyrics of songs (On), off (speech only), or
/// on by itself while a song plays (Auto).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicSwitch {
    #[default]
    Off,
    On,
    Auto,
}

#[derive(Clone, Debug)]
pub struct TranscriptEntry {
    pub start: Duration,
    pub end: Duration,
    pub source_code: String,
    pub source_name: String,
    pub text: String,
    pub translated: bool,
    /// [Claude] 1.0.0: who said it (VoiceID), when a card matched.
    pub speaker: Option<SpeakerLabel>,
}

#[derive(Debug)]
pub enum UiEvent {
    Status(String),
    ModelProgress { downloaded: u64, total: Option<u64> },
    ModelReady,
    ModelError(String),
    EngineReady { backend: String },
    LanguageDetected {
        code: String,
        name: String,
        confidence: f32,
    },
    Transcript(TranscriptEntry),
    /// The phrase being spoken right now (not final). Empty clears it.
    Partial(String),
    /// Seconds of processing per second of audio, and audio waiting.
    Performance { speed_ratio: f32, backlog_seconds: f32 },
    AudioLevel(f32),
    /// [Claude] 1.0.0: something went wrong that does not stop translation
    /// (for example VoiceID names could not be added).
    Warning(String),
    VoiceModelProgress { downloaded: u64, total: Option<u64> },
    VoiceModelReady,
    VoiceModelError(String),
    Error(String),
    SessionStopped,
    /// [Claude] 1.0.6: Music mode is on or off; the song heard now and
    /// whether it came from the library.
    Music { active: bool, song: Option<String>, known: bool },
}
