# Salin 0.1.4 — build status

## What changed in 0.1.4

- **Text was being thrown away (main reason nothing translated).** 0.1.3 decoded overlapping 8 s windows and kept only text that ended inside the first 6 s. Whisper usually returns one segment for the whole window, so almost every line was discarded. 0.1.4 splits the audio into phrases at natural pauses (or at the quietest point once a phrase reaches 7 s) and keeps all of each phrase's text.
- **Speed.** Language detection is no longer a separate full pass on every window; Whisper detects the language inside the translation pass and Salin re-checks it every 30 s. Threads follow the CPU (2 to 8). On the CPU backend the encoder only covers the phrase's own length (`audio_ctx`), about 3× faster. When the engine still falls behind, the oldest waiting audio is skipped so subtitles stay current, and the status line says how much was skipped.
- **Whisper was compiled without optimisation on Windows.** cmake-rs (used by whisper-rs-sys) replaces CMake's Release flags and drops `/O2` with the Visual Studio generator. `Build-Salin.ps1` now sets `CMAKE_C_FLAGS_RELEASE` / `CMAKE_CXX_FLAGS_RELEASE` with `/O2` and rebuilds whisper-rs-sys once (marker: `target\salin-whisper-flags.txt`).
- **CUDA build fixes.** The 0.1.3 script cleared `CMAKE_CUDA_FLAGS` with `''`, which deletes the variable in PowerShell, so the GCC-only `-Xcompiler=-fPIC` still reached MSVC. It now sets a valid MSVC value. `CUDA_PATH` is set from `nvcc.exe` when missing (whisper-rs-sys panics without it). If the CUDA build with the Visual Studio generator fails, the script retries CUDA with the Ninja generator bundled with Visual Studio before falling back to the CPU. Build output is kept in `build-cuda.log` / `build-cuda-vs.log` / `build-cpu.log`, and the last 40 lines of a failed CUDA build are printed. The final line says which backend was built.
- **Subtitle overlay.** An always-on-top, borderless subtitle window at the bottom of the screen, outside the main window. It is see-through using a Windows layered-window colour key (OpenGL window transparency does not work on Windows with this setup). Unlocked: a move bar, border and resize grip. Locked: clicks pass through. Settings → Subtitle overlay: on/off, lock, live line, text size, number of lines, dark box or outlined text, how long text stays.
- **Live line.** While a phrase is still being spoken, its text is shown in grey and replaced by the final line, only when the PC processes audio at under 0.45× real time.
- The top bar shows the backend and speed, for example `CPU · 4.5× real time — too slow`.
- `.gitignore` added (`target/`, `models/`, logs). Without it GitHub Desktop listed thousands of build files as changes.

## Verification (laptop, 2026-11-27)

- `cargo test --release`: 11 unit tests pass, plus 1 ignored real-model test run by hand (phrase splitting, no audio dropped on steady loud audio, click rejection, text cleanup, overlay line handling, existing tests).
- `Build-Salin.ps1` CPU path builds end to end. The Ninja generator build was also checked on the CPU.
- Real model, real time: a 30 s English speech clip produced correct text ("Good evening, and welcome to the news.", "That is all for tonight.", "Thank you, and good night."). On this laptop's Ryzen 7 4700U CPU, Whisper Medium runs at about 3 to 4× real time, so Salin skipped audio to keep up, as designed. The CPU is not fast enough for live Medium; a CUDA GPU is needed.
- Full app with WASAPI loopback: the clip played through the speakers appeared in the transcript and in the overlay over other windows. Overlay transparency was checked against a bright window.
- **Not verified here:** the CUDA build and GPU speed (no NVIDIA GPU or CUDA Toolkit on the laptop), non-English translation (only English Windows voices were available to generate test speech), lock-mode click-through (not tested: Franz closed the test windows).

## Windows build requirements

- Windows 10 or 11, 64-bit.
- Rust 1.85 or newer (edition 2024).
- Visual Studio 2022 Build Tools with **Desktop development with C++**.
- The **C++ Clang tools for Windows** optional component, including the x64 libclang.dll runtime (or `LIBCLANG_PATH` pointing at a libclang.dll).
- CMake available on PATH or bundled with Visual Studio.
- CUDA Toolkit and nvcc for the NVIDIA CUDA build.

## Known limits

- Overlay settings are not saved between launches.
- Capture listens to the default Windows playback mix, not one application.
- No per-application capture, imported media-file transcription, speaker identification or SeamlessStreaming backend yet.

## Installation and local files

- Program: E:\dev\programs\Salin
- Whisper model: E:\dev\programs\Salin\models\ggml-medium.bin
- Normal uninstall preserves models; Uninstall-Salin.ps1 -RemoveModel removes it too.

## License

Salin's original source is MIT licensed. Third-party dependencies and the Whisper model retain their own licenses. See THIRD_PARTY.md.
