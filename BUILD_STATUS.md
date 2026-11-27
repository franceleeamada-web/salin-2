# Salin 0.1.3 — build status

## Included in this source milestone

- Native Rust/egui desktop window using the Bakal 1.2.16 main-panel pattern: compact Translate / Settings tab row, dockable left/right resizable side panel, central transcript, dark colors, square controls and low-profile scrollbars.
- WASAPI shared-mode system loopback capture from the default Windows playback device.
- Whisper Medium multilingual speech model, populated source-language list, automatic source-language detection, and Whisper's built-in English translation task.
- Automatic, Always English, and Manual language modes.
- English transcript with timestamps, Copy, TXT and SRT export.
- One-time model download with SHA-256 verification.
- PowerShell build, install, launch and uninstall scripts.
- Build script detects the Visual Studio x64 Clang runtime and avoids selecting an ARM64 libclang.dll for the x86_64 Windows target.

## Verification status

- The Windows build passed the whisper-rs-sys binding-generation stage after the Visual Studio Clang component was installed and the x64 library was selected.
- The first application compilation exposed three Rust source errors. Version 0.1.3 corrects:
  - WASAPI 0.27 initialize_mta() returns an HRESULT; it is checked as an HRESULT rather than treated as a Rust Result.
  - eframe 0.29's application-creator closure must return Ok(Box<dyn App>).
  - The model-ready flag is computed before the model path is moved into the app structure.
- **Not yet verified:** the complete 0.1.3 Windows build, CUDA backend, first launch, live audio capture, model download and transcription. A successful compile has not yet been reported.

## Windows build requirements

- Windows 10 or 11, 64-bit.
- Rust 1.85 or newer (edition 2024).
- Visual Studio 2022 Build Tools with **Desktop development with C++**.
- The **C++ Clang tools for Windows** optional component, including the x64 libclang.dll runtime.
- CMake available on PATH or bundled with Visual Studio.
- CUDA Toolkit and nvcc for the optional NVIDIA CUDA build. The build script tries CUDA first when available and retries with the CPU backend if the CUDA build fails.

Build using cargo build --release through Build-Salin.ps1; the script does not use --locked.

## Known first-milestone limits

- **Whisper is chunk-based, not simultaneous/zero-delay speech translation.** Salin processes overlapping 8-second audio windows, advancing 6 seconds at a time.
- Automatic language detection may be uncertain with very short, noisy, musical or mixed-language clips.
- Capture listens to the default Windows playback mix, not an individual application.
- The Whisper Medium model is downloaded separately; it is not included in the repository.
- CUDA is optional. CPU inference remains the fallback.
- No floating subtitle overlay, per-application capture, imported media-file transcription, speaker identification or SeamlessStreaming backend yet.

## Installation and local files

- Program: E:\dev\programs\Salin
- Whisper model: E:\dev\programs\Salin\models\ggml-medium.bin
- The model is stored in the models folder beside the application, separate from the source/build files.
- Normal uninstall preserves models; Uninstall-Salin.ps1 -RemoveModel removes it too.

## License

Salin's original source is MIT licensed. Third-party dependencies and the Whisper model retain their own licenses. See THIRD_PARTY.md.
