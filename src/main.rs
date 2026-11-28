// Release builds are GUI programs: no console window opens beside Salin.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod controls;
mod diarize;
mod dsp;
mod engine;
mod events;
mod guide;
mod isolation;
mod model;
mod overlay;
mod settings;
mod speakers;
mod theme;
mod transcript;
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

    let model_path = model::model_path(&model_dir);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([400.0, 640.0])
            .with_min_inner_size([340.0, 420.0]),
        ..Default::default()
    };

    eframe::run_native(
        concat!("Salin ", env!("CARGO_PKG_VERSION")),
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::SalinApp::new(model_path, app_dir)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("the window could not be opened: {e}"))?;

    Ok(())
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
    fn portable_executable_uses_its_own_folder() {
        let executable = PathBuf::from("E:/dev/programs/Salin/salin.exe");
        assert_eq!(
            app_root_from_executable(&executable).unwrap(),
            PathBuf::from("E:/dev/programs/Salin")
        );
    }
}
