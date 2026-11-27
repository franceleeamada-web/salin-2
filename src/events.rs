use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslationMode {
    AutoNonEnglish,
    AlwaysEnglish,
    Manual,
}

impl TranslationMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::AutoNonEnglish => "Automatic",
            Self::AlwaysEnglish => "Always English",
            Self::Manual => "Manual",
        }
    }
}

#[derive(Clone, Debug)]
pub struct TranscriptEntry {
    pub start: Duration,
    pub end: Duration,
    pub source_code: String,
    pub source_name: String,
    pub text: String,
    pub translated: bool,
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
    AudioLevel(f32),
    Error(String),
    SessionStopped,
}
