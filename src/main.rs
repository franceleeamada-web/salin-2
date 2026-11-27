mod app;
mod audio;
mod engine;
mod events;
mod model;
mod theme;
mod transcript;

use anyhow::Result;
use eframe::egui;
use std::path::PathBuf;

fn main() -> Result<()> {
    let data_dir = salin_data_dir();
    std::fs::create_dir_all(data_dir.join("models"))?;

    let model_path = data_dir.join("models").join("ggml-medium.bin");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1040.0, 720.0])
            .with_min_inner_size([760.0, 500.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Salin 0.1.0",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Box::new(app::SalinApp::new(model_path, data_dir))
        }),
    )
    .map_err(|e| anyhow::anyhow!("Salin could not start: {e}"))?;

    Ok(())
}

fn salin_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("Salin");
        }
    }

    dirs_fallback()
}

fn dirs_fallback() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .join(".salin")
}
