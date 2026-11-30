# Salin 1.0.9 — tray icon

## What changed in 1.0.9

- **Tray icon** (new `src/tray.rs`, Franz: on/off for live translate in the tray, minimize to the tray, right-click closes everything). Built on Windows' own tray support (Shell_NotifyIconW, windows-sys feature `Win32_UI_Shell`); no new library. `raw-window-handle` 0.6 (already in Cargo.lock through eframe) is now a direct dependency, used to read the main window's HWND.
- **Left-click** opens a GDI-drawn panel beside the icon, on the taskbar's side, inside the work area of the icon's monitor and at its DPI: a **Live translate** switch (Off → Start, Starting/On → Stop, Stopping does nothing; disabled without a model), the status line, and **Show full app**. It closes when it loses the focus or on Esc; a click on the icon right after it closed leaves it closed. **Right-click** shows one item, **Close**: it stops translation and sends `ViewportCommand::Close`, so `on_exit` saves settings and removes the icon, as the window's × does. The icon is gold while live/starting and grey while off; the tooltip says which.
- **Minimize to the tray** (Settings → Tray, `Settings.minimize_to_tray`, on when missing). "In the tray" means minimized with `WS_EX_TOOLWINDOW` (no taskbar button, not in Alt+Tab), not hidden: a hidden eframe window stops calling update(), and subtitles reach the overlay through update(). Checked first with an off-screen eframe 0.29.1 probe: about 24 updates per 2 s normal, minimized and minimized as a tool window; 0 when hidden.
- Threads: "salin-tray" (icon, panel, menu) never waits for the main window; "salin-window" polls `IsIconic` every 150 ms, swaps the style (hide, change, show minimized) and brings the window back for Show full app (hide, remove the style, SW_RESTORE, SetForegroundWindow while Salin's panel is in front). The app writes the live state into `TrayState` every frame and takes the switch and Close requests. If the icon can't be added, minimizing keeps the taskbar button and the window shows a warning.
- GUIDE (new section "Tray icon", in `guide_has_the_main_sections`), README 1.0.9 notes.
- Verification (laptop, 2026-11-29, CPU build): `Build-Salin.ps1` builds 1.0.9. `cargo test --release`: 85 passed, 0 failed, 11 ignored (new: panel parts fit and don't overlap at 100–200 %, icon picture, switch rules, panel placement for a taskbar at the bottom, left, top and hidden; settings: an old file gets minimize_to_tray on). Launched salin.exe on a separate hidden desktop (not on Franz's screen): main window, overlay, tray window and panel created; minimizing kept the taskbar button there (that desktop has no taskbar to put an icon in, so this is the fallback); WM_CLOSE while minimized exited cleanly (exit code 0). settings.json was put back afterwards.
- Not tested here (needs Franz's real screen): clicking the icon, the panel, the switch, Show full app, Close in the menu, and the window leaving and coming back to the taskbar. First check on the desktop.

# Salin 1.0.8 — captions keep their size

## What changed in 1.0.8

- **Caption text never shrinks** (`src/overlay.rs`, Franz: text was much smaller with many lines and much bigger with few). The shrink-to-fit in `draw_lines` is gone; lines are always laid out at the chosen size.
- **The overlay grows instead**, and shrinks back when the room is no longer needed. `BASE` is the size and place the user gave it (this is what is saved); `LAST_SET` is the rectangle the overlay last gave its window, so `follow_user` can tell a move by the bar (the user's rectangle moves with it) from a resize by the grip or a DPI change (that becomes the user's rectangle). `needed_height` lays the lines out against a bottom edge at 0; `grown_rect` grows downwards when the user's rectangle is centred in the top third of its monitor's work area, upwards in the bottom third and both ways in the middle, clamped to the work area. While a move or resize is under way the window keeps its size. Place, size and picture are set together by `UpdateLayeredWindow` (`pptDst` + `psize`).
- When even the whole work-area height is not enough, the oldest lines reaching past the top are left out; the newest line always stays.
- Overlay tab hint, Size tooltip, GUIDE and README updated.
- Verification (laptop, 2026-11-29, CPU build): `Build-Salin.ps1` builds 1.0.8 (LIBCLANG_PATH pointed at a libclang.dll already under E:\dev\toolchains, as Visual Studio's Clang tools are not installed). `cargo test --release`: 81 passed, 0 failed, 11 ignored. `overlay_preview` at 900×300 and 900×90: the same text size in both. Not tested here: the live window growing and shrinking on screen (no test windows on Franz's screen); first check on the desktop.

# Salin 1.0.7 — overlay handle

## What changed in 1.0.7

- **Overlay handle back** (`src/overlay.rs`, Franz: the unlocked overlay was in the way all the time). Unlocked, the overlay no longer catches the mouse everywhere (the full-window alpha-1 fill is gone). Only a 22 px move bar along the top and an 18 px resize grip in the bottom-right corner (both × display scale, from `GetDpiForWindow`) catch it; the rest passes clicks through. Resizing from the four edges is gone; the grip resizes width and height.
- How: `tick()` (50 ms timer) sets `WS_EX_TRANSPARENT` unless the cursor is on a handle or a move/resize is under way (`MOVING` between WM_ENTERSIZEMOVE/WM_EXITSIZEMOVE, or the grip drag). HTTRANSPARENT alone only passes clicks to windows of the same thread. WM_CAPTURECHANGED ends a grip drag; locking during a drag ends it. Unlocked, the text shrinks to stay clear of the bar.
- Known limits: the hover check runs every 50 ms, so a click in the first 50 ms after the cursor reaches a handle can go through to the window underneath, and a click in the first 50 ms after it leaves a handle can be caught by the overlay instead of the video. The minimum size (240 × 60 px) does not grow with display scale, so at 200 % the bar and grip fill a minimum-height overlay.
- Branch: 1.0.7 is 1.0.6's commits plus this change. The uncommitted 1.0.6 work in progress (see below) was set aside with git stash while building and put back on 1.0.6 afterwards; it is not on 1.0.7. Merging 1.0.7 and 1.0.6 later will conflict in README.md, GUIDE.md, src/app.rs and this file.
- Not changed (seen while working): `initial_rect` uses `GetDpiForSystem`, so the default size is off on a second monitor with a different scale.

# Salin 1.0.6 — work in progress (handed off 2026-11-29)

Not finished. Franz asked to save the work here and continue in a new thread that uses the subagents (audit, advisor).

## What 1.0.6 is (agreed with Franz)

- **Music switch** Off / On / Auto (Translate tab, saved as `Settings.music`, shared with the engine through an `AtomicU8` so a change applies at once). Auto: voice isolation judges how much of the last 4 s is music, every 3 s; a song already in the library also switches it on. The top bar shows "♪ Music mode · Song N".
- **Music mode** (`src/engine.rs` `MusicWorker`): the last 45 s of sound are kept; the singing is separated from the music in 5 s blocks (`music::VocalStream`), cut into lines by Silero VAD on the voices, and written out by Whisper Large-v3 when installed (else the model in use). Lines start with ♪. Speech phrases are dropped while it is on. Sung lines: no-speech limit 0.85, ♪ notes stripped (`clean_lyric`), whole looped lines (up to 24 words) kept once, at most 8 tokens a second + 24 (stops loops and their retries).
- **Song library** (`src/songs.rs`): one file per song, `songs\song-N.json`: landmark fingerprint (6 bytes a number, base64) and the lines with their times and takes. No sound. "Song N" names. A line shows the wording heard most often; two agreeing takes = settled; a hand edit is always shown and never replaced. Damaged files are renamed `.damaged.json` and reported.
- **Live tracking** (`src/music.rs` `SongTracker`): records a new song (kept after 2 lines with words and 20 s), recognises a known song from 5–8 s of sound (checked every 2 s), shows its saved lines on time, re-hears unsettled lines when idle, joins a recording into a known song when it turns out to be one, ends a song after 4 s of silence.
- **Get lyrics** (`src/lyrics.rs`): for a file open under Media, in the background without playing it: fingerprint, isolate, find lines (the library's own lines first), 3 decode passes (GPU: beam full window / greedy / beam with some music; CPU: greedy / greedy with some music / beam), save to the library.
- **Songs tab + lyrics row under Media** (`src/songs_page.rs`): list (settled count, heard count), rename, edit lines (double-click, ↺ undoes an edit), delete with Undo, Save LRC/SRT. Under Media: Get lyrics with progress/Stop, "Save beside the file" (.lrc for audio, .srt for video; asks inline before replacing), "Write into the file" (lofty; MP3/FLAC/M4A/OGG/Opus/AAC; the original is copied to `<file>.salin-original` first unless one is already there).
- Dock: new `PanelTab::Songs` (bottom quarter). Layouts saved before 1.0.6 get it; a 1.0.6 layout with it closed stays closed (`songs_tab` marker).
- New dependency: `lofty 0.25.5` (MIT OR Apache-2.0) for writing lyrics tags.

## Verified so far (laptop, CPU build, no CUDA)

- `cargo test --release`: 81 passed, 0 failed, 10 ignored (before the last edits to the engine test; rerun).
- New unit tests: fingerprint finds a song and its place from an 8 s noisy, quieter clip; other music, hiss and silence do not match; 4 min fingerprint under 150 KB; part-of-song prints equal the whole song's; takes settle, edits win; joining a later recording; library save/load/damaged file/delete/Undo; LRC/SRT; tracker records a song then recognises it within 8 s and shows the due line on time with plays = 1; short music not kept; Auto detector on/off; vocal blocks in order; dock layouts; Songs tab and lyrics row draw headless at 3 sizes.
- Real models (ignored test `lyrics::tests::get_lyrics_on_a_real_song`): a made-up 26 s "song" (Windows TTS voice over synthetic chords and beat), Whisper Medium on the CPU, isolation and Silero: all 4 lines word-perfect and settled; 79 s for 26 s of song (about 3× its length); a second run found the same song (offset 0) and finished in about 2 s. Found and fixed on the way: a release-build u64 underflow in the first recognition check, a self-match during recording that counted an extra play, and Whisper looping a 10-word line 18 times (66 s for one line) before the token limit.

## Not done yet

- **Live Music mode FAILS its end-to-end test** (`engine::tests::music_mode_live_twice`, Medium on the laptop CPU): the first play wrote out 2 of 4 lines correctly, but each sung line took about 26 s (7.6× real time, against about 5.5 s a line in Get lyrics with the same decoding; cause not found yet). While Whisper works, the worker loop is blocked, so the tracker missed the 6 s of silence between the two plays and did not recognise the second play: it was recorded into the same song as new lines (Song 1: 3 lines, plays 0). To fix: find why live lyric decoding is so slow; let silence detection and recognition look at all the sound since the last check (or run the tracker outside the Whisper loop) so long decodes cannot hide a song's end or start. Run it: SALIN_TEST_MODEL (ggml-medium.bin), SALIN_TEST_SONG (16 kHz mono WAV), SALIN_TEST_MODELS (folder with silero_vad.onnx and both spleeter files), optional SALIN_TEST_MUSIC=auto.
- **Advisor review of 598d763 (not fixed yet; fix these first):**
  1. Undo can lose a deleted song: `Library::create` reuses the highest id, so a new song can take a deleted song's number and `restore` fails after `deleted.pop()`. Use an id counter that only goes up (count Undo songs and song-N files too); push the song back if restore fails.
  2. Two different known songs can be merged and one file deleted: the `Some(_)` arm in `SongTracker::recognise` joins even when the current song is itself known (crossfade A to B). Join only when `!c.known` and the recording's own prints line up at that offset; else finish and `start_known`.
  3. A repeated chorus can make it resync to the earlier chorus and store takes on the wrong lines; it also sets `known` on a recording matching itself. Prefer the offset nearest the current origin; resync only after two checks agree; never set `known` there.
  4. A kept recording matches itself, so joining into a known song rarely triggers: pass `skip = c.id` while `!c.known`.
  5. Save LRC/SRT opens the blocking file dialog while the Songs tab holds the library lock, so live translation stops: drop the lock first.
  6. A hand edit is remembered by line index; lines inserted meanwhile make it land on another line. Remember (start, end).
  7. Auto can stay in Music mode after a known song ends (place past the covered end, "expected" false), and all speech is dropped meanwhile. Count past-the-end or 2×LOST_AFTER misses as lost.
  8. **Needs Franz's decision:** lines are stored translated (Auto/Always English), so a Japanese song is saved, exported and written into tags in English, and takes from different modes never agree. Option: transcribe for the library, translate only on screen, store the language per take.
  9. Write into the file: `save_to_path` on the whole file rewrites every tag lofty read (unknown frames can drop); saving only the primary tag changes less. When an old .salin-original exists, no new copy is made: say so before writing. It runs on the UI thread (freezes on big files). The tag text includes [ti:Song N].
  10. Smaller: a failed isolation on a retake is not reported; one Whisper error on a sung line ends the session (report and skip instead); status forced back to "Listening" after loading Large-v3; the Media row needs a repaint when the match result arrives; `media_file` was inserted under `cleanup`'s doc comment.
  - Still to do after fixing: audit, then advisor, on the final diff.
- Docs: GUIDE.md section "Songs and lyrics" (and add it to `guide_has_the_main_sections`), README 1.0.6 notes, THIRD_PARTY.md (lofty). Version line in README/Cargo (sync_version.ps1 sets Cargo.toml from the branch at build).
- Not checked: on screen, a real song, Large-v3 (not on the laptop), the CUDA build, Write into the file on real MP3/FLAC/M4A files, Auto on real content (talk shows with background music).
- Local build note: the laptop needs LIBCLANG_PATH=E:\dev\toolchains\tmp\libclang\libclang-18.1.1.data\platlib\clang\native (no Visual Studio Clang tools installed).

# Salin 1.0.5 — build status

## What changed in 1.0.5

- **Model choice** (`src/model.rs`): `WhisperModel` (Medium, LargeV2, LargeV3; saved as `Settings.whisper_model`, Medium when missing). `WHISPER_LARGE_V2` / `WHISPER_LARGE_V3` are the full-precision GGML files from the same pinned `ggerganov/whisper.cpp` revision as Medium, with their SHA-256 from the Hugging Face listing. `start_download` now fetches whatever is missing of the chosen model and `VAD` through `start_models_download`. `model_path`, `model_is_ready`, `MODEL_FILE` and `MODEL_SIZE_LABEL` are gone; `SalinApp::new` takes only the data folder. Settings → Engine → Model is a `controls::dropdown_row` (disabled while downloading); a change applies at the next Start.
- **Speech detector** (`src/vad.rs`, new): Silero VAD v6.2.3 (MIT) through ONNX Runtime on the CPU, stateful, 512-sample chunks with 64 samples of context, start at 0.5 and keep at 0.35. `PhraseSplitter` has a `Detector` (Loudness as before, or Silero) and frames of the detector's size; a detector error switches to loudness and the worker shows a warning. The worker warns when the detector file can't be loaded. Existing installs see the 2.3 MB file as missing and press Download model once (the Whisper file already there is skipped).
- **Decoding** (`src/engine.rs`): finished lines use beam search (5) in the CUDA build; greedy on the CPU and for live lines. Live lines: every max(0.5 s, 2 × the last live pass) instead of 1.2 s, from 1 s of speech instead of 1.5 s, while finished lines run below 0.6× real time (was 0.45×); in the CUDA build live lines use the short audio window too (finished lines keep the full 30 s window).
- **Loops**: `collapse_repeats` keeps once any run of the same 1–8 words repeated 4+ times; a segment equal to the one before is dropped.
- Docs: GUIDE.md **Speech model** section, Speed and Troubleshooting notes; THIRD_PARTY.md (Large models, Silero VAD).
- Tests: `repeated_loops_are_kept_once`; ignored real-model tests `vad::tests::silero_runs_on_real_model` and `engine::tests::vad_splitter_on_real_model` (`SALIN_TEST_VAD`, optional `SALIN_TEST_WAV`); `wav_end_to_end_at_real_time` uses `SALIN_TEST_VAD` when set. `guide_has_the_main_sections` expects Speech model.
- Verification (laptop, 2026-11-28, CPU build; the laptop has no CUDA): `Build-Salin.ps1` built 1.0.5 (CPU only); `cargo test --release`: 67 passed, 0 failed, 9 ignored. Real models: `silero_runs_on_real_model` (silence ≤ 0.009, steady tone ≤ 0.135, a TTS speech recording 202 of 295 chunks speech) and `vad_splitter_on_real_model` (tone and silence: no phrases; the recording: three phrases at its sentence ends) passed; `wav_end_to_end_at_real_time` with Whisper Medium on the CPU and added noise gave three correct lines cut at sentence ends with the detector, two lines cut mid-sentence without it. Not checked: the CUDA build, beam search on the GPU, Large-v2/v3 (not downloaded on the laptop), non-English speech, on screen.

# Salin 1.0.4

## What changed in 1.0.4

- **The half and two quarters** (`src/dock.rs`, Franz): `DockState.panels` is now three panels (0 the half, 1 the top quarter, 2 the bottom quarter), with `split` (the half's width), `split_quarters` (the top quarter's height) and `half_right` (which side the half is on). `rects` lays them out; two dividers (`one_divider`); ⇄ after the half's + and a right-click item swap the sides. `PanelTab::home`: Media → half, People/Speakers/Map/Matching → top, the rest → bottom. Default split 0.5.
- **Old layouts**: `DockState` deserializes through `SavedDock`, so 1.0.3's two halves load (left half → the half, right half's tabs → the quarter each belongs in, front tab and divider kept). `Settings.dock` uses `dock::lenient`: an unreadable layout gives the default, never a damaged settings.json.
- Tests: `two_halves_from_1_0_3_load`, `half_and_quarters_split_swap_and_fill`; `dock_draws_and_wraps_headless` draws all three panels with the half on each side; `every_tab_draws_in_both_halves_headless` puts every tab in each panel, half on the left and the right.
- Verification (laptop, 2026-11-28): `Build-Salin.ps1` (CPU build; no CUDA toolkit on the laptop; LIBCLANG_PATH set to an existing libclang.dll); `cargo test --release`: 66 passed, 0 failed, 7 ignored. Not checked: on screen.

## What changed in 1.0.3

- **Two halves** (`src/dock.rs`, new): Lalim 1.0.15's dock (`src/dock.rs` there) cut to two panels split by one vertical divider. `PanelTab` (Media, People, Speakers, Map, Matching, Translate, Overlay, Transcript, Settings, Guide), `DockState` (tabs per half, front tab, divider as a part of the width, focus; saved as `Settings.dock`; a half filling the window is not saved). Tab rows wrap instead of hiding tabs. Drag a tab to the other half's row, right-click Move to / Fill window / Close, + menu, double-click to fill. Transcript is left out of the rows while the overlay is on. The old tab bar, `Tab`, `COLUMN_WIDTH` and the 1.0.2 wide/narrow VoiceID switch are gone. Window: 1280 × 800 by default, at least 760 × 480 (a saved size below that, such as 1.0.2's 400 × 640, falls back to the default).
- **Scaling** (`controls::flow_sections`, `column_count`, `split_columns`): a page's sections go into as many columns of at least 320 points as fit (up to 4), split in order so the tallest column is as short as possible (by the heights drawn last frame). Used by Translate, Overlay, Settings, Speakers and Matching. People: card grid (cards at least 190 wide) with the details 340 wide beside it when there is room. Map: as big as the panel allows (up to 900). Guide: contents column beside the text (text at most 820 wide) from 620 wide.
- **VoiceID page** (`src/voiceid_page.rs`): `show()` is split into `tick()` (jobs, finder, play queue, keys; every frame) and `media_tab`, `people_tab`, `speakers_tab`, `map_tab`, `matching_tab`. Keys (`Keys { media, people }`): Ctrl+Z, Delete/Backspace, C, F2, 1–9, Esc, plus the player keys while Media shows. Number n gives the selection to card n (a new card past the last one); with only a marked part, adds the part. Cards are deleted at once with an undo step (no confirm). Collections are chips (drop a card to move it, double-click to rename, right-click Rename/Delete). Cards: drag to a collection, double-click/F2/✎ rename in place, 🗑 delete, right-click menu; drop pieces or a speaker on a card to give/pair; "Drop here for a new person" while dragging.
- **Lanes** (`src/speakers.rs`): one selection (`selected`, also the map's circle) replaces `selected_piece` and `map_selected`. Click selects and seeks, Shift/Ctrl adds, double-click plays, drag a piece body = `PieceDrag` (to a lane: move; to a card: assign), drag a lane name = `SpeakerDrag` (to a card: pair; to a lane: merge), edges resize as before. `toolbar()` over the lanes. New `cut` (at the playhead, 0.1 s from either edge; the selected pieces under it, else all under it), `delete_chosen`, `assign` (to the card's lane, pairs a whole speaker, else a new lane), `pair` (joins the card's lane if there is one), `rename_group` (renames the card when paired), `give`. Speech given to a card is queued while another clip is being made. `Undo` steps (lanes snapshot, deleted card, card name, deleted collection, collection name), 60 kept. `new_group` never reuses an id in use. Speakers tab sections use `flow_sections`; group rows get rename, Give to, 🗑.
- `controls::rename_box`: the in-place name box (Enter or click away keeps, Esc cancels).
- Tests: `dock` (move/close/reveal, sanitize and JSON, split and fill, headless draw with wrapping rows and a hidden front tab), `sections_flow_into_balanced_columns`, `cut_delete_and_undo`, `assign_and_pair`, `drag_piece_to_another_lane_headless`, `page_tabs_draw_headless` (all five VoiceID tabs from 300 × 200 to 1920 × 1080, nothing wider than its panel from 380 up), `numbers_give_pieces_and_undo_brings_cards_back`, `every_tab_draws_in_both_halves_headless` (the whole window, every tab in each half, 760 × 480 to 1920 × 1080). The lanes test now expects click = select and seek, double-click = play.

# Salin 1.0.2

## What changed in 1.0.2

- **The window never changes size or shape by itself.** The VoiceID tab no longer grows the window and shrinks it back (`fit_window_to_tab` and `VOICEID_WINDOW` are gone). Leaving VoiceID still pauses its player.
- **The window opens the way it was left**: `Settings.window_size` (points, while not maximized) and `Settings.window_maximized`, read in `main.rs` before the window opens. A missing or unreasonable size falls back to 400 × 640. The minimum is still 340 × 420.
- **Translate, Overlay, Settings and Guide** keep a 560-point column at the same left edge (`COLUMN_WIDTH`), so a maximized window no longer stretches them.
- **VoiceID adapts to the window**: from 900 points wide the side panel sits beside the player; below 860 the video stays on top and the controls, timeline, lanes and side tools scroll under it at full width. The 40-point gap stops it flickering between the two. In the narrow layout the transport wraps (volume under the file name, speeds on their own row) and the wheel over the timeline or lanes zooms without scrolling the page.
- **Subtitle overlay**: no dashed outline and no "drag to move" hint text. Only the subtitles are drawn, so an empty unlocked overlay can't be seen, but it can still be dragged.
- Tests: the headless page test now also draws 880 × 600, 400 × 560 and 340 × 340, checks nothing is wider than the window, and checks the wide/narrow switch and its gap. New `saved_window_size_is_used_only_when_sensible`.


# Salin 1.0.1

## Build speed (1.0.2, 2026-11-27)

- [Claude] `Build-Salin.ps1` remembers which CMake generator built CUDA on this PC (`target\salin-cuda-generator.txt`) and goes straight to it next time. On the desktop the Visual Studio generator always fails (no CUDA Visual Studio integration) and Ninja works; before, every build tried Visual Studio first and cleaned Whisper twice, so each build compiled Whisper's CUDA code from scratch (10+ minutes). Now the Ninja-built Whisper is kept. If Ninja fails later, the marker is removed and the old order runs (Visual Studio, then Ninja, then CPU).
- Checked on the desktop in a separate clone: first build 8.5 min (Visual Studio failed, Ninja built, marker written), second build after a source change 1.0 min, both "Backend: NVIDIA CUDA".

## What changed in 1.0.1

- **Find speakers** (`src/diarize.rs`): pyannote segmentation 3.0 (MIT, ONNX by sherpa-onnx, 6 MB, SHA-256 checked) on 10 s windows (step 5 / 2.5 / 1 s for Fast / Normal / Fine), WeSpeaker voiceprints per local speaker (overlap frames left out when ≥ 1 s of clean speech remains), average-linkage clustering on cosine distance with a nearest-neighbour chain (merge tree made once; cut at a distance from Strictness or at a fixed speaker count; more than 3000 voiceprints are grouped from an even sample), frame-by-frame stitching as in sherpa-onnx's `speaker-diarization-onnx.py`, then pieces with Fill gaps / Shortest / Padding / Smallest (small speakers go to Unsorted). Overlaps are reported separately.
- **Voice isolation** (`src/isolation.rs`, `src/dsp.rs`): Deezer Spleeter 2-stems (MIT, ONNX by sherpa-onnx, two 39 MB files, SHA-256 checked). 16 kHz → 44.1 kHz windowed-sinc resampling, 4096/1024 STFT, both networks, soft mask v²/(v²+m²), inverse STFT, back to 16 kHz, in 20 s blocks with 1 s margins. Strength blends the rest back. Used for Find speakers, clips (marked parts and speakers), Test, the "Voices only" preview and, with **Remove music before naming** (Matching, on by default, needs the models), live naming in the engine.
- **VoiceID page** (`src/speakers.rs`, `src/voiceid_page.rs`): new **Speakers** and **Map** side tabs; **Find speakers** button under the timeline; speaker lanes under the timeline (own waves, striped overlaps, "same voice?" links with Merge, click to play, drag edges, right-click menu: play / move to / add to VoiceID / delete; wheel zooms like the timeline); wave badges on the video; voice map (principal components of the pieces' voiceprints, lasso, click to play); speakers list (play all pieces in turn, Add to VoiceID / New VoiceID up to 2 min of speech, Merge into, "sounds like" hints). A play queue plays a speaker's pieces one after another.
- **Warnings** (`src/voiceid.rs`): odd clips (under 35% like the rest of the card; ⚠ on the card and the clip row), similar cards (over 70%), odd pieces (under 30% like their speaker).
- Settings: `MatchSettings.find` (Find speakers and isolation) and `MatchSettings.clean_live`; older settings files load with the defaults. Settings tab: rows for the two new model groups.
- "Hear: Voices only" writes the cleaned sound to `voiceid\voices-preview-*.wav` and plays it as an extra mpv sound track (`VideoPlayer::add_sound_track` / `select_sound_track` / `remove_sound_track`); deleted when the file closes, on exit, and at start-up if left behind.
- Version 1.0.1 (Cargo.toml / Cargo.lock).

Verification (laptop, 2026-11-27): `cargo test --release`: see the handoff for the counts. Headless UI tests (off-screen egui, simulated pointer events inside egui only): the whole VoiceID page with a file, speakers and cards, every side tab at four window sizes; lanes (click plays a piece, dragging an edge moves its mark, right-click opens the menu); map (a lasso selects the dots). Real-model checks run by hand: isolation of speech over a loud chord (distance to the clean speech 0.147 → 0.034, 0.03× real time); Find speakers on a made-up two-voice conversation with an overlap (2 groups, every turn to the right voice, the overlap found, at Fast / Normal / Fine: 0.018× / 0.030× / 0.065× real time); the finder's own background jobs on a 4:44 live video (sound read 0.7 s, voices cleaned 6.3 s, speakers found 10.5 s, piece voiceprints 0.9 s, regroup 5 ms). Not checked: the new UI on screen (headless testing only), real idol / variety content accuracy, the "Voices only" sound track switching in mpv, the CUDA build, the desktop.

## What changed in 1.0.0

- **VoiceID** (`src/voiceid.rs`, `src/voiceid_page.rs`, `src/voiceprint.rs`): names the speaker of each translated line. VoiceID tab with a media player ported from Itsurang Bakal 1.2.18 (`src/video_player.rs`, libmpv loaded at run time), a waveform timeline (click to seek, drag to mark, drag the I/O markers, wheel zoom, Shift+wheel/middle-drag scroll), Bakal-style person cards with collections, live matching settings, and Test (the whole file through VoiceID, with a coloured band on the timeline). Keys: Space, ←/→ frame, Shift+←/→ 5 s, I, O, P, Esc.
- Voiceprints: WeSpeaker ResNet34 (CC BY 4.0, 27 MB, downloaded from the VoiceID tab, SHA-256 checked) through ONNX Runtime (`ort` 2.0.0-rc.13, the version Bakal uses) on the CPU. Kaldi filter banks computed in Rust (`rustfft`). Only voiceprints are saved (`voiceid\voiceid.json`); a file's sound is read with a second, silent mpv into a temporary WAV in `voiceid\` that is deleted straight away.
- The engine names each finished line (`engine::VoiceSetup`); the overlay draws each line in its speaker's colour; Copy/TXT/SRT write `Name: text`. Translate tab: Speaker names on/off and the collection in use. Settings tab: VoiceID model and card count. VoiceID problems that don't stop translation show in an amber box.
- **Guide tab** and `GUIDE.md` (built into the exe): the full user guide with clickable sections.
- `build.rs`: delay-loads `DirectML.dll` (linked by ONNX Runtime's Windows build, never used) so salin.exe starts without it. `ort`'s `copy-dylibs` is off: with Cargo 1.100's new build folder layout it fails to copy DLLs.
- `Uninstall-Salin.ps1` keeps the `voiceid` folder like the settings (it would have deleted the cards). `.gitignore`: `/voiceid/`, `/mpv/`.

Verification (laptop, 2026-11-27): `cargo test --release`: 34 pass, 4 ignored. Real-model checks run by hand: voiceprints of one Windows voice 0.89–0.91 alike, of two different voices 0.20, about 50–65 ms each on the CPU; mpv sound reading of a WAV, a 44.1 kHz stereo WAV and a 4:44 WebM video (0.8 s). In the running app: VoiceID tab (window grows and shrinks back), Open… dialog, video and waveform, drag-marking, New VoiceID from part, naming, Test (47 lines on a live-performance video), Matching side, Guide tab. **End to end:** two VoiceIDs made from two Windows voices, Start, a clip with both voices played through the speakers: the transcript read "David: Hello everyone, …" and "Zira: Thank you so much, …", and the overlay showed each line in that person's colour. Not checked: real human voices / idol content accuracy, the CUDA build with VoiceID (no NVIDIA GPU here), libmpv on the desktop.


## What changed in 0.1.7

- Auto builder fix: builds could leave only `salin.exe.old.*` copies and no `salin.exe`. Now the exe is moved aside only when Salin is running, each rename is recorded as it happens and undone if the build fails, and a missing `salin.exe` is restored from the newest saved copy before and after every build. Tested on the laptop: the "only .old copies" state plus a failing build (restored, kept), and a normal build (no rename, new exe). Not tested: the rename while Salin is running.


## What changed in 0.1.6

- The overlay is now a native Windows layered window drawn with GDI+ (`src/overlay.rs`), so text and background have real per-pixel transparency and any installed font works. No top bar: drag anywhere to move, drag the edges to resize; a dashed outline shows on hover while unlocked. New settings: overall opacity, font, bold, italic, alignment, text colour and opacity, live-line colour, background style/colour/opacity, outline width/colour/opacity, shadow colour/opacity, line gap. Boxes hug their text; a small overlay shrinks the text to fit. Settings from 0.1.5 still load.
- Compact main window (400 × 640): one column with Translate, Overlay and Settings tabs. While the overlay is on the text is shown only there; with it off, a Transcript tab shows it.
- `src/controls.rs`: Itsurang Bakal 1.2.16's slider row, number box, ↺ reset, dropdown and divider, ported. Every slider and dropdown uses them.

Verification (laptop): `cargo test --release` 17 pass, 2 ignored (real-model test; overlay preview). The overlay drawing was checked with the off-screen preview test (default, no background with outline, one box in Georgia italic, a 320 × 70 overlay). Not checked on screen: dragging/resizing the overlay, lock click-through, the compact window's look.


## What changed in 0.1.5

- Settings are saved in `settings.json` (mode, Manual language, panel side, overlay options, overlay position and size). See README → Settings.
- Auto builder like Bakal's and Lalim's: `watch.bat`, `build.bat`, `auto_build.ps1`, `sync_version.ps1`. It also creates the Desktop and Start Menu shortcuts after a successful build. These files are in Git (Franz may move them to `.gitignore` later).
- No console window: release builds are Windows GUI programs. A startup failure is shown in a message box.
- `Uninstall-Salin.ps1` keeps `settings.json`, never deletes the source or `.git` of a Git checkout, stops when Salin is running, and refuses a folder that is not Salin's.
- The version shown by the app, the installer and the build script comes from `Cargo.toml`.

Verification (laptop): `cargo test --release` 15 pass, 1 ignored (the real-model test). `build.bat` built Salin, synced the version and created both shortcuts. `watch.bat`'s loop built on a touch of `target\.build_trigger`. `Uninstall-Salin.ps1` tested on throwaway folders (Git checkout, plain install, unrelated folder). Not tested: a GitHub Desktop pull triggering a build, and the settings save/restore in the running app (only the unit tests for load/save, defaults and damaged files).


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
