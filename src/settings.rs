use crate::events::{MusicSwitch, TranslationMode};
use crate::overlay::OverlaySettings;
use crate::voiceid::MatchSettings;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const SETTINGS_FILE: &str = "settings.json";

/// Everything Salin remembers between launches. Missing fields (an older or
/// hand-edited file) fall back to their defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: TranslationMode,
    pub manual_language: String,
    pub panel_right: bool,
    pub overlay: OverlaySettings,
    /// Overlay window position and size in screen points, once it was moved
    /// or resized.
    pub overlay_position: Option<[f32; 2]>,
    pub overlay_size: Option<[f32; 2]>,
    /// [Claude] 1.0.0: VoiceID matching and label settings.
    pub voiceid: MatchSettings,
    /// [Claude] 1.0.5: the Whisper model (Medium when missing, as before).
    pub whisper_model: crate::model::WhisperModel,
    /// [Claude] 1.0.2: the main window's size in points (while not
    /// maximized) and whether it was maximized. Salin never resizes its window
    /// itself; it opens the way it was left.
    pub window_size: Option<[f32; 2]>,
    pub window_maximized: bool,
    /// [Claude] 1.0.3: the two halves: which tabs are where, and the divider.
    /// [Claude] 1.0.4: the half and two quarters; an older or unreadable
    /// layout loads as the nearest layout, never failing the whole file.
    #[serde(deserialize_with = "crate::dock::lenient")]
    pub dock: crate::dock::DockState,
    /// [Claude] 1.0.6: Music mode (Off when missing, as before).
    pub music: MusicSwitch,
    /// [Claude] 1.0.9: minimizing takes Salin off the taskbar into the
    /// tray (on when missing).
    pub minimize_to_tray: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: TranslationMode::AutoNonEnglish,
            manual_language: "ms".to_owned(),
            panel_right: false,
            overlay: OverlaySettings::default(),
            overlay_position: None,
            overlay_size: None,
            voiceid: MatchSettings::default(),
            whisper_model: crate::model::WhisperModel::default(),
            window_size: None,
            window_maximized: false,
            dock: crate::dock::DockState::default(),
            music: MusicSwitch::Off,
            minimize_to_tray: true,
        }
    }
}

pub fn settings_path(app_dir: &Path) -> PathBuf {
    app_dir.join(SETTINGS_FILE)
}

pub enum Loaded {
    Missing,
    Ok(Settings),
    /// The file could not be read or parsed. It was copied aside so the next
    /// save does not destroy it.
    Damaged { error: String, kept_as: Option<PathBuf> },
}

pub fn load(path: &Path) -> Loaded {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Loaded::Missing,
        Err(error) => return damaged(path, format!("could not read {}: {error}", path.display())),
    };
    match serde_json::from_str::<Settings>(&text) {
        Ok(settings) => Loaded::Ok(settings),
        Err(error) => damaged(path, format!("{} is not valid settings JSON: {error}", path.display())),
    }
}

fn damaged(path: &Path, error: String) -> Loaded {
    let backup = path.with_extension("damaged.json");
    let kept_as = fs::copy(path, &backup).ok().map(|_| backup);
    Loaded::Damaged { error, kept_as }
}

/// Writes to a temporary file first, then replaces settings.json, so a crash
/// during the write never leaves a half-written file.
pub fn save(path: &Path, settings: &Settings) -> Result<()> {
    let json = serde_json::to_string_pretty(settings).context("could not encode the settings")?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, json).with_context(|| format!("could not write {}", temporary.display()))?;
    fs::rename(&temporary, path).with_context(|| format!("could not replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("salin-settings-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn round_trip_keeps_every_setting() {
        let dir = temp_dir("round");
        let path = settings_path(&dir);
        let mut settings = Settings::default();
        settings.mode = TranslationMode::Manual;
        settings.manual_language = "ja".to_owned();
        settings.panel_right = true;
        settings.overlay.text_size = 44.0;
        settings.overlay.locked = true;
        settings.overlay_position = Some([120.0, 840.0]);
        settings.overlay_size = Some([900.0, 150.0]);
        settings.minimize_to_tray = false;
        save(&path, &settings).unwrap();
        match load(&path) {
            Loaded::Ok(loaded) => assert_eq!(loaded, settings),
            _ => panic!("settings did not load"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let dir = temp_dir("partial");
        let path = settings_path(&dir);
        fs::write(&path, r#"{ "panel_right": true, "overlay": { "text_size": 40.0 } }"#).unwrap();
        match load(&path) {
            Loaded::Ok(loaded) => {
                assert!(loaded.panel_right);
                assert_eq!(loaded.overlay.text_size, 40.0);
                assert_eq!(loaded.overlay.max_lines, OverlaySettings::default().max_lines);
                assert_eq!(loaded.mode, TranslationMode::AutoNonEnglish);
                // [Claude] 1.0.9: older files: minimizing goes to the tray.
                assert!(loaded.minimize_to_tray);
            }
            _ => panic!("partial settings did not load"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_file_is_kept_aside() {
        let dir = temp_dir("damaged");
        let path = settings_path(&dir);
        fs::write(&path, "{ not json").unwrap();
        match load(&path) {
            Loaded::Damaged { kept_as: Some(backup), .. } => {
                assert_eq!(fs::read_to_string(backup).unwrap(), "{ not json");
            }
            _ => panic!("damaged settings were not reported"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_is_not_an_error() {
        let dir = temp_dir("missing");
        assert!(matches!(load(&settings_path(&dir)), Loaded::Missing));
        let _ = fs::remove_dir_all(&dir);
    }
}
