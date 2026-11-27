# Salin 0.1.0 — build status

## Included in this source milestone

- Native Rust/egui desktop window using the Bakal 1.2.16 main-panel pattern: compact Translate / Settings tab row, dockable left/right resizable side panel, central transcript, dark colors, square controls and low-profile scrollbars.
- WASAPI shared-mode system loopback capture from the default Windows playback device.
- Whisper Medium multilingual speech model, populated source-language list, automatic source-language detection, and Whisper's built-in English translation task.
- Automatic, Always English, and Manual language modes.
- English transcript with timestamps, Copy, TXT and SRT export.
- One-time model download with SHA-256 verification.
- PowerShell build, install, launch and uninstall scripts.

## Verification status

- Reviewed the Whisper Rust API and WASAPI 0.27 API signatures against their current crate documentation.
- Confirmed the pinned Whisper Medium download URL and SHA-256 against the upstream Hugging Face model file.
- Corrected the manual-language lookup to handle `get_lang_id` returning `Option<i32>`.
- Corrected `WaveFormat::new` to pass `SampleType::Float` by value as required by WASAPI 0.27. Added same-thread COM apartment cleanup after the capture objects are released.
- Reduced the audio queue to a bounded 12-second backlog so slow inference cannot build an unbounded delay.
- **Not compiled or run:** this build environment does not have Cargo/Rust installed and is not a Windows runtime. No Windows executable is included. Build and live audio capture still need validation on the target Windows PC.

## Windows build

The installer builds the program locally using `cargo build --release` (no `--locked`). Requirements: Rust 1.85+, Visual Studio 2022 C++ Build Tools, CMake, and optionally the CUDA Toolkit for the NVIDIA build.

## Known first-milestone limits

- Translation is chunk-based, not true simultaneous/streaming translation. The first output arrives after an audio window has accumulated and been processed.
- Capture listens to the default system playback mix, not an individual app.
- Whisper Medium runs in CUDA mode only when Salin is compiled with its `cuda` feature; otherwise it uses CPU.
- No floating overlay, app-specific capture, file-import transcription, speaker labeling, or SeamlessStreaming backend yet.

## Installation destination

- Default program installation folder: `E:\dev\programs\Salin`.
- The large Whisper model and per-user application data remain under `%LOCALAPPDATA%\Salin` so they are separate from the program files.
- `Install-Salin.ps1` and `Uninstall-Salin.ps1` both accept `-InstallRoot` if the installation folder is changed later.
