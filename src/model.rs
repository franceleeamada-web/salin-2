use crate::events::UiEvent;
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc::Sender};
use std::thread::{self, JoinHandle};

pub const MODEL_FILE: &str = "ggml-medium.bin";
pub const MODEL_SIZE_LABEL: &str = "about 1.53 GB";
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/fb5ed9369c26eaf08392504d8446da431e0fffb9/ggml-medium.bin";
const MODEL_SHA256: &str = "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208";
const MIN_MODEL_BYTES: u64 = 1_400_000_000;

pub fn model_path(model_dir: &Path) -> PathBuf {
    model_dir.join(MODEL_FILE)
}

pub fn model_is_ready(path: &Path) -> bool {
    path.metadata().map(|meta| meta.len() >= MIN_MODEL_BYTES).unwrap_or(false)
}

pub fn start_download(
    destination: PathBuf,
    events: Sender<UiEvent>,
    cancel: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("salin-model-download".to_owned())
        .spawn(move || {
            let result = download_model(&destination, &events, &cancel);
            match result {
                Ok(()) => {
                    let _ = events.send(UiEvent::ModelReady);
                }
                Err(error) => {
                    let _ = events.send(UiEvent::ModelError(format!("{error:#}")));
                }
            }
        })
        .expect("could not start the model download thread")
}

fn download_model(destination: &Path, events: &Sender<UiEvent>, cancel: &AtomicBool) -> Result<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).context("could not create the model folder")?;
    }

    let temporary = destination.with_extension("bin.download");
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("Salin/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("could not initialize the download client")?;
    let mut response = client
        .get(MODEL_URL)
        .send()
        .context("could not connect to the model host")?
        .error_for_status()
        .context("the model host returned an error")?;
    let total = response.content_length().unwrap_or(0);
    let mut output = File::create(&temporary).context("could not create the model download file")?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 1024 * 1024];
    let mut downloaded = 0_u64;

    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(output);
            let _ = fs::remove_file(&temporary);
            bail!("model download cancelled");
        }
        let count = response.read(&mut buffer).context("model download was interrupted")?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count]).context("could not write the model file")?;
        hasher.update(&buffer[..count]);
        downloaded += count as u64;
        let _ = events.send(UiEvent::ModelProgress { downloaded, total: (total > 0).then_some(total) });
    }
    output.flush().context("could not finish writing the model file")?;
    drop(output);

    if downloaded < MIN_MODEL_BYTES {
        let _ = fs::remove_file(&temporary);
        bail!("the downloaded file is too small to be the Whisper Medium model");
    }
    let actual_hash = format!("{:x}", hasher.finalize());
    if actual_hash != MODEL_SHA256 {
        let _ = fs::remove_file(&temporary);
        bail!("model checksum did not match; the incomplete file was discarded");
    }

    if cancel.load(Ordering::Relaxed) {
        let _ = fs::remove_file(&temporary);
        bail!("model download cancelled");
    }
    if destination.exists() {
        fs::remove_file(destination).context("could not replace the previous model file")?;
    }
    fs::rename(&temporary, destination).context("could not install the downloaded model")?;
    Ok(())
}
