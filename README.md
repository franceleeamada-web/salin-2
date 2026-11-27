# Salin 0.1.0

A standalone Windows desktop app that listens to PC playback audio and produces an English transcript locally.

## First milestone

- Captures the default Windows playback mix through WASAPI loopback. YouTube, browser audio, media players and other desktop apps all use the same capture path.
- Whisper Medium multilingual model, with the model language list populated from Whisper itself.
- Three modes: **Automatic** (detect the source language; translate non-English speech to English and transcribe English speech), **Always English** (always use Whisper's English translation task), and **Manual language**.
- The destination is English. Malay (`ms`) is included in Whisper's multilingual language set.
- English transcript with timestamps, Copy, TXT export and SRT export.
- No cloud speech service. Once the model is downloaded, the audio capture and translation run locally.
- Main window based on Bakal 1.2.16: a compact tab row, dockable/resizable side panel that moves left or right, and a central transcript area. It follows Bakal’s square corners, dark panel colors, compact spacing, raised buttons, sunken controls and low-profile scrollbars.

## Install on Windows 10/11

1. Put `Salin-0.1.0.zip` and `Install-Salin-FromZip.ps1` in `B:\Downloads`.
2. Run this one command in PowerShell:

   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File B:\Downloads\Install-Salin-FromZip.ps1
   ```

   The default program folder is `E:\dev\programs\Salin`. To choose another folder, add `-InstallRoot 'D:\Apps\Salin'`.

3. The script extracts the ZIP, copies the source to `E:\dev\programs\Salin`, builds it there and creates Start Menu and Desktop shortcuts. You can override the destination with `-InstallRoot` on the installer command. The source ZIP does not contain a prebuilt EXE; the installer compiles Salin on your PC.
4. The first launch offers a one-time Whisper Medium model download (about 1.53 GB). The file is SHA-256 verified before installation.

## Build requirements

- Windows 10 or 11, 64-bit.
- Rust 1.85 or newer (edition 2024).
- Visual Studio 2022 Build Tools with **Desktop development with C++**.
- CMake available on `PATH`.
- CUDA Toolkit and `nvcc` for the optional CUDA build. `Build-Salin.ps1` tries CUDA first when available; if that build fails, it retries the CPU build.

To rebuild after changing source files, run `Build-Salin.ps1` from the installed folder. It runs `cargo build --release` without `--locked`.

## Current behavior and known limits

- **Whisper is chunk-based, not simultaneous speech translation.** Salin processes overlapping 8-second audio windows, advancing 6 seconds at a time. There is a delay before the first translated text appears, and speed depends on the GPU/CPU and the audio.
- The Automatic mode uses Whisper's own language detector and a confidence threshold. Very short, noisy, musical or mixed-language clips may be uncertain or misclassified.
- The current capture source is the default Windows playback device. It captures the system mix, not one chosen application, and may include notification sounds or other audio playing at the same time.
- The model is downloaded separately from the application ZIP. The source project does not include a 1.53 GB model file.
- CUDA is optional. A CPU build is used when the CUDA Toolkit is not available or the CUDA build cannot complete.
- This milestone does not yet include a floating subtitle overlay, per-application capture, imported video/audio file transcription, speaker identification, or a SeamlessStreaming backend.

## Local files

- Program: `E:\dev\programs\Salin`
- Model and app data: `%LOCALAPPDATA%\Salin\models\ggml-medium.bin`
- Uninstall the program and keep the model: run `Uninstall-Salin.ps1`.
- Remove the model too: run `Uninstall-Salin.ps1 -RemoveModel`.

## License

Salin's original source is MIT licensed. Third-party dependencies and the Whisper model retain their own licenses. See `THIRD_PARTY.md`.
