use crate::events::UiEvent;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc::Sender};
use std::thread::{self, JoinHandle};

/// A model file Salin downloads once and checks with SHA-256.
pub struct ModelFile {
    pub file: &'static str,
    pub name: &'static str,
    pub size_label: &'static str,
    url: &'static str,
    sha256: &'static str,
    pub min_bytes: u64,
}

pub const WHISPER: ModelFile = ModelFile {
    file: "ggml-medium.bin",
    name: "Whisper Medium",
    size_label: "about 1.53 GB",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/fb5ed9369c26eaf08392504d8446da431e0fffb9/ggml-medium.bin",
    sha256: "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
    min_bytes: 1_400_000_000,
};

/// [Claude] 1.0.5: Whisper Large-v2 (full precision), the large model with
/// the strongest translation into English; same pinned revision as Medium.
pub const WHISPER_LARGE_V2: ModelFile = ModelFile {
    file: "ggml-large-v2.bin",
    name: "Whisper Large-v2",
    size_label: "about 3.09 GB",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/fb5ed9369c26eaf08392504d8446da431e0fffb9/ggml-large-v2.bin",
    sha256: "9a423fe4d40c82774b6af34115b8b935f34152246eb19e80e376071d3f999487",
    min_bytes: 3_000_000_000,
};

/// [Claude] 1.0.5: Whisper Large-v3 (full precision; not Large-v3 Turbo,
/// which was not trained to translate).
pub const WHISPER_LARGE_V3: ModelFile = ModelFile {
    file: "ggml-large-v3.bin",
    name: "Whisper Large-v3",
    size_label: "about 3.10 GB",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/fb5ed9369c26eaf08392504d8446da431e0fffb9/ggml-large-v3.bin",
    sha256: "64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2",
    min_bytes: 3_000_000_000,
};

/// [Claude] 1.0.5: the speech detector (Silero VAD v6.2.3, MIT), pinned to
/// the release commit. Downloaded with the Whisper model.
pub const VAD: ModelFile = ModelFile {
    file: "silero_vad.onnx",
    name: "speech detector",
    size_label: "about 2.3 MB",
    url: "https://raw.githubusercontent.com/snakers4/silero-vad/5cd7945676eb32225748052e2e6a0580e4686a08/src/silero_vad/data/silero_vad.onnx",
    sha256: "1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3",
    min_bytes: 2_300_000,
};

/// [Claude] 1.0.5: the Whisper model Salin translates with (Settings →
/// Engine). Each is its own file, so switching back never downloads again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WhisperModel {
    #[default]
    Medium,
    LargeV2,
    LargeV3,
}

impl WhisperModel {
    pub const ALL: [WhisperModel; 3] = [WhisperModel::Medium, WhisperModel::LargeV2, WhisperModel::LargeV3];

    pub fn file(self) -> &'static ModelFile {
        match self {
            WhisperModel::Medium => &WHISPER,
            WhisperModel::LargeV2 => &WHISPER_LARGE_V2,
            WhisperModel::LargeV3 => &WHISPER_LARGE_V3,
        }
    }

    pub fn name(self) -> &'static str {
        self.file().name
    }

    /// The text in the model list.
    pub fn choice_label(self) -> String {
        let note = match self {
            WhisperModel::Medium => "fastest",
            WhisperModel::LargeV2 => "best translation",
            WhisperModel::LargeV3 => "best transcription",
        };
        format!("{} ({}, {})", self.name(), self.file().size_label.trim_start_matches("about "), note)
    }

    pub fn path(self, model_dir: &Path) -> PathBuf {
        model_dir.join(self.file().file)
    }

    /// The model file and the speech detector are both installed.
    pub fn is_ready(self, model_dir: &Path) -> bool {
        file_is_ready(self.file(), &self.path(model_dir)) && file_is_ready(&VAD, &model_dir.join(VAD.file))
    }

    /// What still has to be downloaded, with its size, for the install note.
    pub fn missing(self, model_dir: &Path) -> Vec<&'static ModelFile> {
        [self.file(), &VAD].into_iter().filter(|m| !file_is_ready(m, &model_dir.join(m.file))).collect()
    }
}

/// [Claude] 1.0.0: VoiceID's voiceprint model (WeSpeaker ResNet34, VoxCeleb2,
/// CC BY 4.0), pinned to one revision.
pub const VOICEPRINT: ModelFile = ModelFile {
    file: "wespeaker-voxceleb-resnet34-LM.onnx",
    name: "VoiceID voiceprint model",
    size_label: "about 27 MB",
    url: "https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM/resolve/f0c48c298fd835726c27956a5d617bad7115627e/voxceleb_resnet34_LM.onnx",
    sha256: "7bb2f06e9df17cdf1ef14ee8a15ab08ed28e8d0ef5054ee135741560df2ec068",
    min_bytes: 26_000_000,
};

/// [Claude] 1.0.1: Find speakers' segmentation model (pyannote segmentation
/// 3.0, MIT, as ONNX by the sherpa-onnx project), pinned to one revision.
pub const SEGMENTATION: ModelFile = ModelFile {
    file: "pyannote-segmentation-3.0.onnx",
    name: "speaker-finding model",
    size_label: "about 6 MB",
    url: "https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/9403a6902bb58e3d5ae8c7e77c3422de279db2e0/model.onnx",
    sha256: "220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079",
    min_bytes: 5_900_000,
};

/// [Claude] 1.0.1: voice isolation (Deezer Spleeter 2-stems, MIT, as ONNX by
/// the sherpa-onnx project): the voices half and the music half.
pub const ISOLATION_VOCALS: ModelFile = ModelFile {
    file: "spleeter-2stems-vocals.onnx",
    name: "voice isolation model (voices)",
    size_label: "about 39 MB",
    url: "https://huggingface.co/csukuangfj/sherpa-onnx-spleeter-2stems/resolve/7001ba316a615cacddb3f9ef3ec416661a277e26/vocals.onnx",
    sha256: "bdc16ab6bf6117ddd4842c19e80e40e2be188fc555295064d424616b0224ac97",
    min_bytes: 39_000_000,
};

pub const ISOLATION_MUSIC: ModelFile = ModelFile {
    file: "spleeter-2stems-accompaniment.onnx",
    name: "voice isolation model (music)",
    size_label: "about 39 MB",
    url: "https://huggingface.co/csukuangfj/sherpa-onnx-spleeter-2stems/resolve/7001ba316a615cacddb3f9ef3ec416661a277e26/accompaniment.onnx",
    sha256: "671ace17acd3720674a2bc14de32ac6292453dec20d9eb0ba4255d4ad8e3d8c0",
    min_bytes: 39_000_000,
};

pub fn file_is_ready(model: &ModelFile, path: &Path) -> bool {
    path.metadata().map(|meta| meta.len() >= model.min_bytes).unwrap_or(false)
}

/// [Claude] 1.0.5: downloads the chosen Whisper model and the speech
/// detector (whichever are missing) in the background.
pub fn start_download(
    choice: WhisperModel,
    model_dir: PathBuf,
    events: Sender<UiEvent>,
    cancel: Arc<AtomicBool>,
) -> std::io::Result<JoinHandle<()>> {
    let progress_events = events.clone();
    start_models_download(
        choice.missing(&model_dir),
        model_dir,
        cancel,
        move |downloaded, total| {
            let _ = progress_events.send(UiEvent::ModelProgress { downloaded, total: Some(total) });
        },
        move |result| {
            let _ = events.send(match result {
                Ok(()) => UiEvent::ModelReady,
                Err(error) => UiEvent::ModelError(error),
            });
        },
    )
}

/// [Claude] 1.0.0: downloads VoiceID's voiceprint model in the background.
pub fn start_voiceprint_download(destination: PathBuf, events: Sender<UiEvent>, cancel: Arc<AtomicBool>) -> JoinHandle<()> {
    thread::Builder::new()
        .name("salin-voiceprint-download".to_owned())
        .spawn(move || {
            let result = download_file(&VOICEPRINT, &destination, &cancel, &mut |downloaded, total| {
                let _ = events.send(UiEvent::VoiceModelProgress { downloaded, total });
            });
            let _ = events.send(match result {
                Ok(()) => UiEvent::VoiceModelReady,
                Err(error) => UiEvent::VoiceModelError(format!("{error:#}")),
            });
        })
        .expect("could not start the voiceprint model download thread")
}

/// [Claude] 1.0.1: downloads one or more model files in turn in the
/// background (Find speakers and voice isolation). progress gets the bytes so
/// far and the total of all files; done gets the result.
pub fn start_models_download(
    models: Vec<&'static ModelFile>,
    folder: PathBuf,
    cancel: Arc<AtomicBool>,
    mut progress: impl FnMut(u64, u64) + Send + 'static,
    done: impl FnOnce(Result<(), String>) + Send + 'static,
) -> std::io::Result<JoinHandle<()>> {
    thread::Builder::new().name("salin-voiceid-models-download".to_owned()).spawn(move || {
        let total: u64 = models.iter().map(|m| m.min_bytes).sum();
        let mut before = 0_u64;
        for model in models {
            let destination = folder.join(model.file);
            if file_is_ready(model, &destination) {
                before += model.min_bytes;
                continue;
            }
            let result = download_file(model, &destination, &cancel, &mut |downloaded, _| progress(before + downloaded, total.max(before + downloaded)));
            if let Err(error) = result {
                done(Err(format!("{}: {error:#}", model.name)));
                return;
            }
            before += model.min_bytes;
        }
        done(Ok(()));
    })
}

fn download_file(model: &ModelFile, destination: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).context("could not create the model folder")?;
    }

    let temporary = destination.with_file_name(format!("{}.download", model.file));
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("Salin/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("could not initialize the download client")?;
    let mut response = client
        .get(model.url)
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
        progress(downloaded, (total > 0).then_some(total));
    }
    output.flush().context("could not finish writing the model file")?;
    drop(output);

    if downloaded < model.min_bytes {
        let _ = fs::remove_file(&temporary);
        bail!("the downloaded file is too small to be the {}", model.name);
    }
    let actual_hash = format!("{:x}", hasher.finalize());
    if actual_hash != model.sha256 {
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
