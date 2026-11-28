use crate::events::TranscriptEntry;
use crate::voiceid;
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;
use std::time::Duration;

pub fn as_plain_text(entries: &[TranscriptEntry]) -> String {
    let mut output = String::new();
    for entry in entries {
        let stamp = format_timestamp(entry.start);
        output.push_str(&format!("[{stamp}] {}\n", voiceid::exported_line(entry.text.trim(), entry.speaker.as_ref())));
    }
    output
}

pub fn save_txt(path: &Path, entries: &[TranscriptEntry]) -> Result<()> {
    fs::write(path, as_plain_text(entries)).with_context(|| format!("could not save {}", path.display()))
}

pub fn save_srt(path: &Path, entries: &[TranscriptEntry]) -> Result<()> {
    let mut output = String::new();
    for (index, entry) in entries.iter().enumerate() {
        output.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            index + 1,
            format_srt_timestamp(entry.start),
            format_srt_timestamp(entry.end.max(entry.start + Duration::from_millis(500))),
            voiceid::exported_line(entry.text.trim(), entry.speaker.as_ref())
        ));
    }
    fs::write(path, output).with_context(|| format!("could not save {}", path.display()))
}

pub fn format_timestamp(value: Duration) -> String {
    let seconds = value.as_secs();
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let seconds = seconds % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn format_srt_timestamp(value: Duration) -> String {
    let millis = value.as_millis();
    let hours = millis / 3_600_000;
    let minutes = (millis / 60_000) % 60;
    let seconds = (millis / 1_000) % 60;
    let remainder = millis % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02},{remainder:03}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_timestamp_keeps_milliseconds() {
        assert_eq!(format_srt_timestamp(Duration::from_millis(3_723_456)), "01:02:03,456");
    }

    #[test]
    fn plain_text_keeps_timestamp_and_text() {
        let entries = vec![TranscriptEntry {
            start: Duration::from_secs(65),
            end: Duration::from_secs(68),
            source_code: "ms".to_owned(),
            source_name: "Malay".to_owned(),
            text: "Hello from the test.".to_owned(),
            translated: true,
            speaker: None,
        }];
        assert_eq!(as_plain_text(&entries), "[00:01:05] Hello from the test.\n");
    }

    #[test]
    fn exports_name_the_speaker() {
        let entries = vec![TranscriptEntry {
            start: Duration::from_secs(1),
            end: Duration::from_secs(3),
            source_code: "ko".to_owned(),
            source_name: "Korean".to_owned(),
            text: "Thank you.".to_owned(),
            translated: true,
            speaker: Some(voiceid::SpeakerLabel { card: 1, name: "Ana".to_owned(), color: [1, 2, 3], score: 0.7, unsure: false }),
        }];
        assert_eq!(as_plain_text(&entries), "[00:00:01] Ana: Thank you.\n");
    }
}
