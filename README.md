# Salin 0.1.7

A standalone Windows desktop app that listens to PC playback audio (YouTube, videos, anything your PC plays) and shows live English subtitles over your screen, translated locally.

## First milestone

- Captures the default Windows playback mix through WASAPI loopback. YouTube, browser audio, media players and other desktop apps all use the same capture path.
- Whisper Medium multilingual model, with the model language list populated from Whisper itself.
- Three modes: **Automatic** (detect the source language; translate non-English speech to English and transcribe English speech), **Always English** (always use Whisper's English translation task), and **Manual language**.
- The destination is English. Malay (`ms`) is included in Whisper's multilingual language set.
- English transcript with timestamps, Copy, TXT export and SRT export.
- **Subtitle overlay**: a see-through, always-on-top subtitle window at the bottom of the screen, outside the Salin window, with no title bar. Unlocked: drag anywhere on it to move it, drag its edges to resize (a dashed outline shows while the mouse is over it). Locked: clicks pass through to the video. The Overlay tab sets overall opacity; font (any installed Windows font), size, bold, italic, alignment, text colour and opacity; live-line colour; background style (box per line, one box, none), colour and opacity; outline width, colour and opacity; shadow colour and opacity; number of lines, how long text stays and line gap. Each box hugs its own text, and when the overlay is too small for its lines the text shrinks to fit.
- **Compact window**: one narrow column with Translate, Overlay and Settings tabs. While the overlay is on, the text appears only there (Copy, TXT and SRT still export everything); with the overlay off, a Transcript tab shows it.
- All sliders, number boxes and dropdowns are Itsurang Bakal's controls (‹ track ›, number box with mouse wheel, ↺ reset).
- A live line shows the phrase being spoken while it is still being translated (only when the PC is fast enough; see below).
- No cloud speech service. Once the model is downloaded, the audio capture and translation run locally.
- Main window based on Bakal 1.2.16: a compact tab row, dockable/resizable side panel that moves left or right, and a central transcript area. It follows Bakal’s square corners, dark panel colors, compact spacing, raised buttons, sunken controls and low-profile scrollbars.

## Install on Windows 10/11

1. Open the Salin source/repository folder in PowerShell.
2. Run:

   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File .\Install-Salin.ps1
   ```

   The default program folder is `E:\dev\programs\Salin`. To choose another folder, add `-InstallRoot 'D:\Apps\Salin'`.

3. The installer copies the source files to the install folder when needed, builds Salin there and creates Start Menu and Desktop shortcuts. The source project does not include a prebuilt EXE; the installer compiles Salin on your PC.
4. The first launch offers a one-time Whisper Medium model download (about 1.53 GB). The file is SHA-256 verified before installation.

## Auto build (same as Bakal and Lalim)

- `watch.bat`: start it and leave it minimized. It builds only when `target\.build_trigger` changes (an AI touches it when a task is done) or when GitHub Desktop pulls (`.git\ORIG_HEAD` changes). Every build is logged to `target\build.log`.
- `build.bat`: one build now, the same way.
- Before each build, `sync_version.ps1` sets the version in `Cargo.toml` to the branch's number (or a `vX.Y.Z` tag at HEAD); on `main` it leaves it alone. The app shows the version from `Cargo.toml`.
- `salin.exe` is renamed to `salin.exe.old.<random>` only when Salin is running (so the build can write a new one). Every rename is undone if the build fails. Before and after each build, a missing `salin.exe` is restored from the newest saved copy, so a build never leaves you without one.
- The build runs `Build-Salin.ps1` (Visual Studio tools, libclang, CUDA first, CPU fallback).
- After a successful build, the Desktop and Start Menu `Salin` shortcuts are created if missing. They run `target\release\salin.exe`.

## Settings

Salin remembers the translation mode, the Manual language, the panel side, every overlay option, and where the overlay is and how big it is. They are saved in `settings.json` next to the `models` folder, one second after a change and when Salin closes. A damaged file is copied to `settings.damaged.json` and the defaults are used; Salin says so in the window. An overlay saved on a monitor that is no longer connected goes back to the bottom centre.

## Build requirements

- Windows 10 or 11, 64-bit.
- Rust 1.85 or newer (edition 2024).
- Visual Studio 2022 Build Tools with **Desktop development with C++**.
- The **C++ Clang tools for Windows** optional component (provides `libclang.dll` for Whisper binding generation).
- CMake available on `PATH`.
- CUDA Toolkit and `nvcc` for the CUDA build (strongly recommended: Whisper Medium on the CPU is usually too slow for live subtitles). `Build-Salin.ps1` tries CUDA first when available; if that build fails, it prints the end of the error, keeps the full log in `build-cuda.log`, and builds the CPU version instead. The build result line says which backend was built, and the running app shows it in the top bar.

To rebuild after changing source files, run `Build-Salin.ps1` from the installed folder. It runs `cargo build --release` without `--locked`.

## Current behavior and known limits

- **How live it is.** Salin splits the audio into phrases at natural pauses (or at the quietest point once a phrase reaches 7 seconds) and translates each finished phrase. Text appears shortly after each phrase ends; the delay is the phrase's pause plus Whisper's processing time.
- The top bar shows the backend and speed, for example `NVIDIA CUDA · 0.2× real time`. Above 1.0× the PC cannot keep up: Salin then skips the oldest waiting audio so the subtitles stay close to what is playing, and says so in the status line.
- Automatic mode lets Whisper detect the language inside the translation pass and re-checks it every 30 seconds. Very short, noisy, musical or mixed-language clips may be misclassified.
- The current capture source is the default Windows playback device. It captures the system mix, not one chosen application, and may include notification sounds or other audio playing at the same time.
- The model is downloaded separately from the application source. The project does not include the 1.53 GB model file.
- CUDA is optional. A CPU build is used when the CUDA Toolkit is not available or the CUDA build cannot complete.
- This milestone does not yet include per-application capture, imported video/audio file transcription, speaker identification, or a SeamlessStreaming backend.

## Local files

- Program: `E:\dev\programs\Salin`
- Whisper model: `E:\dev\programs\Salin\models\ggml-medium.bin`
- The model is stored in the `models` folder beside Salin's project/install root, not in `%LOCALAPPDATA%`.
- Uninstall and keep the model and settings: run `Uninstall-Salin.ps1`. It removes the shortcuts and the application files and keeps `models` and `settings.json`.
- Remove the model and settings too: run `Uninstall-Salin.ps1 -RemoveModel`.
- When the folder is a Git repository (it has `.git`), the script never deletes the source or `.git`: it removes the shortcuts and the build output (`target`), plus the model and settings with `-RemoveModel`.
- The script stops if Salin is running, or if the folder does not look like Salin's.

## License

Salin's original source is MIT licensed. Third-party dependencies and the Whisper model retain their own licenses. See `THIRD_PARTY.md`.
