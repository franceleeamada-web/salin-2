// Release builds are GUI programs: no console window opens beside Salin.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod controls;
mod diarize;
mod dock;
mod dsp;
mod engine;
mod events;
mod guide;
mod isolation;
mod lyrics;
mod model;
mod music;
mod overlay;
mod settings;
mod songs;
mod songs_page;
mod speakers;
mod theme;
mod transcript;
mod tray;
mod vad;
mod video_player;
mod voiceid;
mod voiceid_page;
mod voiceprint;

use anyhow::{Context, Result};
use eframe::egui;
use std::path::{Path, PathBuf};

fn main() {
    if let Err(error) = run() {
        // Without a console, a startup failure would vanish; show it.
        show_startup_error(&format!("{error:#}"));
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn show_startup_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let text: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    let title: Vec<u16> = "Salin could not start".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

#[cfg(not(windows))]
fn show_startup_error(message: &str) {
    eprintln!("Salin could not start: {message}");
}

fn run() -> Result<()> {
    let app_dir = salin_data_dir()?;
    let model_dir = app_dir.join("models");
    std::fs::create_dir_all(&model_dir)
        .with_context(|| format!("could not create the model folder at {}", model_dir.display()))?;

    // [Claude] 1.0.2: open the window the size it was left; every tab fits
    // any size, so nothing changes it afterwards except the user.
    let (saved_size, maximized) = match settings::load(&settings::settings_path(&app_dir)) {
        settings::Loaded::Ok(saved) => (saved.window_size, saved.window_maximized),
        _ => (None, false),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(window_size(saved_size))
            .with_min_inner_size(MIN_WINDOW)
            .with_maximized(maximized),
        ..Default::default()
    };

    eframe::run_native(
        concat!("Salin ", env!("CARGO_PKG_VERSION")),
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::SalinApp::new(app_dir)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("the window could not be opened: {e}"))?;

    Ok(())
}

// [Claude] 1.0.3: two halves side by side need a desktop-sized window.
const DEFAULT_WINDOW: [f32; 2] = [1280.0, 800.0];
const MIN_WINDOW: [f32; 2] = [760.0, 480.0];

/// The saved window size, or the default when there is none or it is not a
/// sensible size (a hand-edited or damaged file).
fn window_size(saved: Option<[f32; 2]>) -> [f32; 2] {
    match saved {
        Some([w, h]) if w.is_finite() && h.is_finite() && w >= MIN_WINDOW[0] && h >= MIN_WINDOW[1] && w <= 16_000.0 && h <= 16_000.0 => [w, h],
        _ => DEFAULT_WINDOW,
    }
}

// Cargo places the executable in target/debug or target/release. In that
// case, use the project/install root two directories above the executable.
// For a portable Salin.exe placed directly in a folder, use that folder.
fn salin_data_dir() -> Result<PathBuf> {
    let executable = std::env::current_exe().context("could not locate Salin.exe")?;
    app_root_from_executable(&executable)
}

pub(crate) fn app_root_from_executable(executable: &Path) -> Result<PathBuf> {
    let executable_dir = executable
        .parent()
        .context("Salin.exe does not have a parent directory")?;

    let directory_name = executable_dir
        .file_name()
        .map(|name| name.to_string_lossy());
    let parent_name = executable_dir
        .parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy());

    let is_cargo_output = directory_name
        .as_deref()
        .is_some_and(|name| name.eq_ignore_ascii_case("release") || name.eq_ignore_ascii_case("debug"))
        && parent_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("target"));

    if is_cargo_output {
        executable_dir
            .parent()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .context("could not resolve Salin's project/install folder from target output")
    } else {
        Ok(executable_dir.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_release_executable_uses_install_root() {
        let executable = PathBuf::from("E:/dev/programs/Salin/target/release/salin.exe");
        assert_eq!(
            app_root_from_executable(&executable).unwrap(),
            PathBuf::from("E:/dev/programs/Salin")
        );
    }

    #[test]
    fn saved_window_size_is_used_only_when_sensible() {
        assert_eq!(window_size(Some([1300.0, 900.0])), [1300.0, 900.0]);
        assert_eq!(window_size(None), DEFAULT_WINDOW);
        assert_eq!(window_size(Some([100.0, 900.0])), DEFAULT_WINDOW);
        assert_eq!(window_size(Some([400.0, 640.0])), DEFAULT_WINDOW, "the old one-column size is too small for two halves");
        assert_eq!(window_size(Some([f32::NAN, 900.0])), DEFAULT_WINDOW);
    }

    #[test]
    fn portable_executable_uses_its_own_folder() {
        let executable = PathBuf::from("E:/dev/programs/Salin/salin.exe");
        assert_eq!(
            app_root_from_executable(&executable).unwrap(),
            PathBuf::from("E:/dev/programs/Salin")
        );
    }
}
