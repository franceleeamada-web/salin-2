# Salin 1.0.6

A standalone Windows desktop app that listens to PC playback audio (YouTube, videos, anything your PC plays) and shows live English subtitles over your screen, translated locally. With VoiceID, each line can start with the name of the person speaking.

**Full user guide:** [GUIDE.md](GUIDE.md), also built into the app (Guide tab). It covers every feature and grows with each new one.

## 1.0.6: song lyrics

- **Music switch** (Translate tab → Music → Song lyrics): **Off**, **On** or **Auto** (switches on by itself while a song plays). In Music mode the singing is taken out of the music, written out line by line (lines start with ♪), and speech is not translated.
- **Song library** (new **Songs** tab): every song heard is kept as "Song N" with its lines and a fingerprint (never the sound). A song heard again is recognised within a few seconds and its saved lines are shown in time; each line keeps the wording heard most often, and lines you fix by hand are never replaced. Rename, delete with Undo, save LRC or SRT.
- **Get lyrics** under Media: reads a whole song file in the background and saves its lyrics to the library; **Save beside the file** (.lrc/.srt) or **Write into the file** (lyrics tag of MP3, FLAC, M4A, OGG, Opus, AAC; the original is kept as a copy, and only the lyrics change).
- Live sung lines are written out about 4 times faster than in the first test build (one language check per song instead of per line, no blurred edges between separated blocks, no retries on live lines), and a long line no longer hides the end of a song or the start of the next.

## 1.0.5: better translation, fewer made-up lines

- **Pick the speech model** in Settings → Engine: **Whisper Medium** (as before), **Whisper Large-v2** (best translation into English; recommended with an NVIDIA graphics card) or **Whisper Large-v3**. Each is its own checked download, used from the next Start.
- **Speech detector** (Silero VAD, about 2.3 MB, downloaded with the model): lines start and end on real speech instead of loudness, so music and noise are no longer sent to Whisper, quiet words are kept and lines break at real pauses. Salin falls back to loudness, and says so, if it can't be used.
- **Beam search on the graphics card** for finished lines (better translations); the line being spoken refreshes about every half second when the PC is fast enough (it was every 1.2 s), and starts after 1 s of speech instead of 1.5 s.
- **Loops removed**: a word or phrase Whisper repeats four or more times in a row is kept once, and a repeated segment is dropped.

## 1.0.4: one half and two quarters

- **Three panels**: one half fills one side (Media at first); the other side is split top and bottom into two quarters (People, Speakers, Map and Matching on top; Translate, Overlay, Transcript, Settings and Guide below).
- **⇄** beside the half's **+** (or **Put the half on the right/left** in any tab's right-click menu) switches which side gets the half. Both dividers can be dragged; the side and the sizes are saved.
- A layout saved by 1.0.3 opens as the nearest new layout; settings.json is never treated as damaged because of it.

## 1.0.3: two halves, and VoiceID editing you can find

- **Two halves side by side**, split by a vertical divider you can drag (based on Lalim's four-panel dock, with two panels). Every part of Salin is a tab: **Media** (the VoiceID player, timeline and speaker lanes) on the left; **People**, **Speakers**, **Map**, **Matching**, **Translate**, **Overlay**, **Transcript**, **Settings** and **Guide** on the right. Drag tabs between the halves, right-click to move them, close them into the **+** menu, double-click one to fill the window. The layout is saved; **Settings → Reset layout** puts it back.
- **Panels scale like a desktop app**: settings flow into side-by-side columns when a half is wide, cards fill the width in a grid with the selected person's details beside them, the voice map grows with its panel, and the Guide has its contents beside the text. The window opens at 1280 × 800 (or as you left it) and is never resized by Salin.
- **VoiceID editing in the open**: a bar over the lanes shows the selection with **▶ Play**, **✂ Cut** (C, at the playhead), **🗑 Delete** (Delete), **Give to** (or the person's number, 1–9) and **↶ Undo** (Ctrl+Z).
  - Click a piece to select it (Shift/Ctrl for more); double-click to hear it.
  - Drag pieces to another lane or onto a person's card; drag a speaker's name onto a card to pair them, or onto another lane to merge.
  - Double-click (or F2) renames people, speakers and collections in place. Cards have ✎ and 🗑 on hover and a right-click menu.
  - Collections are chips: drop a card on one to move it there.
  - Undo covers cuts, deletes, moves, merges, pairings, renames and deleted cards and collections.

## 1.0.1: VoiceID finds the speakers for you

- **Find speakers**: listens to a whole file and works out who speaks when. Every stretch of speech gets start and end marks, grouped by voice (Speaker A, B, …), like Bakal finds and groups faces. Settings (Bakal controls with ↺): number of speakers (Automatic or exact), Strictness, Shortest piece, Fill gaps, Padding, Overlaps (leave out / use), Smallest speaker, Scan detail (Fast / Normal / Fine), "Same voice?" level. The grouping settings apply straight away without listening again. Models: pyannote segmentation 3.0 (MIT, about 6 MB) plus the WeSpeaker voiceprint model.
- **Voice isolation**: removes music, laughter and sound effects before finding speakers, making clips, Test and (optionally) live naming. Strength slider and a **Hear: Original / Voices only** switch in the player. Model: Deezer Spleeter 2-stems (MIT, two files, about 79 MB).
- **Speaker lanes** under the timeline: one lane per speaker with its own wave, striped overlaps where two people talk at once, "same voice?" links with **Merge**. Click a piece to hear it, drag its edges, right-click to move it, add it to a VoiceID or delete it.
- **Speakers list** (Speakers side panel): play a speaker's pieces, **Add to VoiceID** (or New VoiceID), Merge into, and "Sounds like Ana (78%)" hints for your cards.
- **Wave badges** on the video for whoever is talking (two during overlaps).
- **Voice map** (Map side panel): every piece as a dot, coloured by speaker; alike voices sit close together. Circle dots to move them or add them to a VoiceID.
- **Warnings**: a clip that doesn't sound like the rest of its card (⚠ on the card and the clip), cards that sound very alike, and pieces that may belong to someone else (amber on the lanes and the map).
- All of it runs on the CPU. On this laptop: a 4:44 video's voices were cleaned in 6.3 s and its speakers found in 10.5 s; changing the number of speakers regrouped it in 5 ms.

## 1.0.0: VoiceID and the Guide

- **VoiceID tab**: a media player (Itsurang Bakal's libmpv player, ported) with play/pause, frame stepping, 5 s jumps, speed and volume, and a waveform timeline under the video. Drag on the timeline to mark a part where one person talks (I/O markers, adjustable), then **New VoiceID from part** or **Add clip** to an existing card. Only the file's sound is used.
- **VoiceID cards**: one card per person, Bakal-style (number badge, colour, blue outline when selected), with clip count, seconds of speech, a quality meter and hints. Rename, recolour, move to a collection, switch off for live names, remove clips, delete.
- **Collections**: group people (for example one idol group). Live naming can use one collection, so only those people are considered.
- **Live names**: each translated line is compared with the cards in use; the best match's name is added (`Ana: text`), in the person's colour, or both. Matching settings: Needed (how alike), Lead (over the second best), Shortest line, When unsure (no name / `Name?` guess, with a guess range), Show %. Copy, TXT and SRT exports include the names.
- **Test**: runs the open file through VoiceID like live translation would and lists who each line would be given to (best and next best with percentages), plus a coloured band on the timeline. Moving the Matching sliders updates it at once; click a line to hear it.
- **Guide tab** and `GUIDE.md`: the comprehensive user guide, with clickable sections.
- Voiceprints come from the WeSpeaker ResNet34 model (about 27 MB, downloaded once from the VoiceID tab, SHA-256 checked), run through ONNX Runtime on the CPU (about 50 ms per line). Only voiceprints are saved, in `voiceid\voiceid.json`; no audio is kept.

## First milestone

- Captures the default Windows playback mix through WASAPI loopback. YouTube, browser audio, media players and other desktop apps all use the same capture path.
- Whisper Medium multilingual model, with the model language list populated from Whisper itself.
- Three modes: **Automatic** (detect the source language; translate non-English speech to English and transcribe English speech), **Always English** (always use Whisper's English translation task), and **Manual language**.
- The destination is English. Malay (`ms`) is included in Whisper's multilingual language set.
- English transcript with timestamps, Copy, TXT export and SRT export.
- **Subtitle overlay**: a see-through, always-on-top subtitle window at the bottom of the screen, outside the Salin window, with no title bar. Unlocked: drag anywhere on it to move it, drag its edges to resize. Only the subtitles are drawn on it: no outline and no hint text, so while it is empty it can't be seen. Locked: clicks pass through to the video. The Overlay tab sets overall opacity; font (any installed Windows font), size, bold, italic, alignment, text colour and opacity; live-line colour; background style (box per line, one box, none), colour and opacity; outline width, colour and opacity; shadow colour and opacity; number of lines, how long text stays and line gap. Each box hugs its own text, and when the overlay is too small for its lines the text shrinks to fit.
- **Compact window**: one narrow column with Translate, Overlay, VoiceID, Settings and Guide tabs (the window grows while the VoiceID tab is open and goes back afterwards). While the overlay is on, the text appears only there (Copy, TXT and SRT still export everything); with the overlay off, a Transcript tab shows it.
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
5. VoiceID's player needs `libmpv-2.dll` (the same mpv library Itsurang Bakal uses). Salin looks for it in `SALIN_MPV_DLL`, beside `salin.exe`, in an `mpv` folder inside Salin's folder, and in `E:\dev\toolchains\Media\mpv`. The voiceprint model is downloaded from the VoiceID tab the first time.

## Auto build (same as Bakal and Lalim)

- `watch.bat`: start it and leave it minimized. It builds only when `target\.build_trigger` changes (an AI touches it when a task is done) or when GitHub Desktop pulls (`.git\ORIG_HEAD` changes). Every build is logged to `target\build.log`.
- `build.bat`: one build now, the same way.
- Before each build, `sync_version.ps1` sets the version in `Cargo.toml` to the branch's number (or a `vX.Y.Z` tag at HEAD); on `main` it leaves it alone. The app shows the version from `Cargo.toml`.
- `salin.exe` is renamed to `salin.exe.old.<random>` only when Salin is running (so the build can write a new one). Every rename is undone if the build fails. Before and after each build, a missing `salin.exe` is restored from the newest saved copy, so a build never leaves you without one.
- The build runs `Build-Salin.ps1` (Visual Studio tools, libclang, CUDA first, CPU fallback).
- After a successful build, the Desktop and Start Menu `Salin` shortcuts are created if missing. They run `target\release\salin.exe`.

## Settings

Salin remembers the translation mode, the Manual language, the panel side, every overlay option, where the overlay is and how big it is, and the VoiceID matching settings. They are saved in `settings.json` next to the `models` folder, one second after a change and when Salin closes. A damaged file is copied to `settings.damaged.json` and the defaults are used; Salin says so in the window. An overlay saved on a monitor that is no longer connected goes back to the bottom centre.

VoiceID cards and collections are saved in `voiceid\voiceid.json` (only voiceprints, no audio), each time they change. A damaged file is copied to `voiceid.damaged.json` and Salin says so.

## Build requirements

- Windows 10 or 11, 64-bit.
- Rust 1.85 or newer (edition 2024).
- Visual Studio 2022 Build Tools with **Desktop development with C++**.
- The **C++ Clang tools for Windows** optional component (provides `libclang.dll` for Whisper binding generation).
- CMake available on `PATH`.
- CUDA Toolkit and `nvcc` for the CUDA build (strongly recommended: Whisper Medium on the CPU is usually too slow for live subtitles). `Build-Salin.ps1` tries CUDA first when available; if that build fails, it prints the end of the error, keeps the full log in `build-cuda.log`, and builds the CPU version instead. The build result line says which backend was built, and the running app shows it in the top bar.

The first build downloads ONNX Runtime (used by VoiceID) through the `ort` crate, so it needs internet once. `build.rs` delay-loads `DirectML.dll`, which ONNX Runtime's Windows build links but Salin never uses, so `salin.exe` needs no extra DLLs beside it.

To rebuild after changing source files, run `Build-Salin.ps1` from the installed folder. It runs `cargo build --release` without `--locked`.

## Current behavior and known limits

- **How live it is.** Salin splits the audio into phrases at natural pauses (or at the quietest point once a phrase reaches 7 seconds) and translates each finished phrase. Text appears shortly after each phrase ends; the delay is the phrase's pause plus Whisper's processing time.
- The top bar shows the backend and speed, for example `NVIDIA CUDA · 0.2× real time`. Above 1.0× the PC cannot keep up: Salin then skips the oldest waiting audio so the subtitles stay close to what is playing, and says so in the status line.
- Automatic mode lets Whisper detect the language inside the translation pass and re-checks it every 30 seconds. Very short, noisy, musical or mixed-language clips may be misclassified.
- The current capture source is the default Windows playback device. It captures the system mix, not one chosen application, and may include notification sounds or other audio playing at the same time.
- The model is downloaded separately from the application source. The project does not include the 1.53 GB model file.
- CUDA is optional. A CPU build is used when the CUDA Toolkit is not available or the CUDA build cannot complete.
- VoiceID names whole lines: a line where two people speak gets one name or none. Overlapping speech, music, laughter and very short lines lower accuracy. Speakers are not separated automatically yet (planned: automatic speaker finding with start/end marks, voice isolation, speaker lanes on the timeline, a voice map).
- Not included yet: per-application capture, imported video/audio file transcription, a SeamlessStreaming backend.

## Local files

- Program: `E:\dev\programs\Salin`
- Whisper model: `E:\dev\programs\Salin\models\ggml-medium.bin`
- VoiceID voiceprint model: `models\wespeaker-voxceleb-resnet34-LM.onnx`; VoiceID cards: `voiceid\voiceid.json`
- The model is stored in the `models` folder beside Salin's project/install root, not in `%LOCALAPPDATA%`.
- Uninstall and keep the models, settings and VoiceID cards: run `Uninstall-Salin.ps1`. It removes the shortcuts and the application files and keeps `models`, `settings.json` and `voiceid`.
- Remove them too: run `Uninstall-Salin.ps1 -RemoveModel`.
- When the folder is a Git repository (it has `.git`), the script never deletes the source or `.git`: it removes the shortcuts and the build output (`target`), plus the models, settings and VoiceID cards with `-RemoveModel`.
- The script stops if Salin is running, or if the folder does not look like Salin's.

## License

Salin's original source is MIT licensed. Third-party dependencies and the Whisper model retain their own licenses. See `THIRD_PARTY.md`.
