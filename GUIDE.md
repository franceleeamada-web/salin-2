# Salin Guide

Salin listens to what your PC is playing and shows live English subtitles over your screen. Everything runs on this PC: no audio or text is sent anywhere. This guide covers every part of Salin and grows as new features are added.

> Salin gives you the gist of what is being said, live. Machine translation makes mistakes, mixes up names and misses jokes and context. It is not a replacement for official captions: when the creator releases those, use them.

## Getting started

1. Open Salin. The first time, it offers to download the **Whisper Medium** speech model (about 1.53 GB). Press **Download model** and wait for it to finish. The file is checked after download, so a broken download is never used.
2. Press **Start** at the bottom of the window.
3. Play any video or audio on your PC: YouTube, a streaming site, a video file, a call.
4. English subtitles appear in the see-through overlay at the bottom of your screen, a moment after each sentence ends.
5. Press **Stop** when you are done.

The top bar shows whether Salin is listening (**LIVE**), how loud the sound is, and how fast this PC translates (see **Speed**).

## Translate

The **Translate** tab sets what language Salin listens for.

- **Automatic**: Salin works out the language from the speech and re-checks it every 30 seconds. English speech is written down as it is; other languages are translated to English.
- **Always English**: everything is translated to English, even when the language is detected wrongly.
- **Manual language**: you pick the spoken language. Use this when Automatic keeps guessing wrong, for example with short clips, music or mixed languages.
- **Detected language** shows what Salin thinks is being spoken.
- **Speaker names** (VoiceID) can be turned on here, together with the collection of people to use. See **VoiceID**.

## Overlay

The overlay is the subtitle window that floats over everything, outside Salin's own window.

- **Show overlay** turns it on or off. While it is on, subtitles are shown only there.
- **Lock**: clicks go through the overlay to the video underneath. Unlock it to move or resize it: drag anywhere on it to move it, drag its edges to resize. A dashed outline shows while the mouse is over it.
- **Live line** shows the sentence still being spoken, in its own colour. It only appears when the PC is fast enough.
- **Text**: font (any installed Windows font), size, bold, italic, alignment, colour and opacity.
- **Background**: a box behind each line, one box behind all lines, or none, with its colour and opacity.
- **Outline and shadow**: an edge around the letters and a drop shadow, each with colour and opacity.
- **Lines**: how many lines are shown, how long each stays, and the gap between them.
- When the overlay is too small for its lines, the text shrinks to fit.
- Every slider has ‹ › step arrows, a number box (click it, then use the mouse wheel) and ↺ to go back to the default.

## Transcript and exports

- With the overlay off, a **Transcript** tab shows every line with its time and language.
- **Copy** puts the whole transcript on the clipboard. **TXT** saves it as text, **SRT** as a subtitle file.
- With VoiceID names on, exported lines start with the person's name, for example `Ana: Thank you.`
- **Clear** empties the transcript and the overlay.

> Exports are for your own use. Sharing translations of shows you don't own the rights to may break copyright.

## VoiceID

VoiceID adds the name of the person speaking to each subtitle, for example `Ana: Thank you so much.` It is made for following a group of people, such as the members of an idol group in variety shows and interviews that have no captions.

VoiceID does not change anyone's voice. It only recognises voices: for each person you make a **VoiceID card**, give it a few clips of that person talking, and Salin compares every translated line with the cards.

The first time, the **People** side panel offers to download the voiceprint model (about 27 MB).

### Opening a file

1. Open the **VoiceID** tab. The window grows to make room for the player; it goes back to its size when you leave the tab.
2. Press **Open…** and choose a video or audio file. Only its sound is used.
3. Salin reads the file's sound (a bar shows the progress), then the video appears with the sound's waveform underneath.

### Player and keys

- **▶ Play / ⏸ Pause** (Space), **◀|** and **|▶** one frame back or forward (← and →), **⏮** and **⏭** 5 seconds back or forward (Shift+← and Shift+→).
- Speed buttons from 0.25× to 2×, a volume slider and a mute button.
- The time shows hundredths of a second.
- If Translate is running, the player's sound is translated too, like any other sound on the PC.

### Marking a part

The timeline under the video shows the sound as a waveform. The white line is where the player is.

- **Click** the timeline to go there.
- **Drag** across it to mark a part. The marked part is shaded, with **I** (in) and **O** (out) markers.
- **Drag a marker** to adjust it. **Set in** (I) and **Set out** (O) set them at the player's position.
- **Play part** (P) plays only the marked part. **Clear** (Esc) removes the marks.
- **Mouse wheel** zooms in and out around the mouse. **Shift+wheel** or dragging with the middle button scrolls. **Fit** shows the whole file again.

Mark a part where **only one person** talks: no one else speaking at the same time, as little music and laughter as possible. 3 to 15 seconds is a good length. Silence inside the part is left out automatically.

### Cards (people)

- **New VoiceID from part** makes a new card from the marked part and puts the cursor in its name box: type the person's name.
- To add more clips to someone, mark another part, choose the person under **Add the marked part to**, and press **Add clip**.
- **New VoiceID** makes an empty card.
- Each card shows its number, name, colour, clip count and seconds of speech, with a meter: red is weak, amber fair, green good. 30 seconds of speech or more, from several different videos, works best.
- Click a card to select it. Below the cards you can rename it, change its colour (the colour of that person's lines), move it to a collection, turn it off for live names, remove single clips, or delete the card.
- Clips added from the open file are shown in the card's colour along the bottom of the timeline.

### Collections

A collection is a group of people, for example one idol group.

- **New collection** makes one; type its name under the list. **Show** picks which cards are listed. New cards go into the collection shown.
- **Delete collection** removes the group but keeps its cards.
- In **Matching → Use** (or **Translate → Speaker names**) pick the collection you are watching. Salin then only considers those people, which means fewer mix-ups.

### Matching settings

The **Matching** side panel decides when a line gets a name and how it looks.

- **Name who is speaking** turns VoiceID names on or off.
- **Use**: all VoiceIDs, or one collection.
- **Show as**: name and colour, name only (`Ana: text`), or colour only (the line in Ana's colour).
- **Show how sure (%)** adds the match percentage, for example `Ana (82%): text`. Handy while tuning.
- **Needed**: how alike a line's voice and a card must be. Higher gives fewer wrong names but more lines without a name.
- **Lead**: how much better the best card must be than the second best. Raise it when two people who sound alike get mixed up.
- **Shortest**: lines with less speech than this get no name. Short lines like "yes" or a laugh are hard to tell apart.
- **When unsure**: show no name, or show the best guess with a question mark (`Ana?: text`). **Guess range** sets how far below Needed a guess may be.

### Test

**Test** (under the timeline) runs the whole open file through VoiceID, cut into lines the same way live translation cuts them.

- Each line shows the name it would get, the best and next-best card, and their percentages. Lines too short to judge are marked.
- The coloured band along the top of the timeline shows the same result: one colour per person, faded for guesses, grey for no name.
- Move the Matching sliders and the results change straight away. Click a line to hear it.
- Test uses only VoiceID; it does not translate.

### Tips for idol groups and variety shows

- Make one collection per group, and one card per member.
- Take clips from interviews, solo talking parts and lives: calm speech without music works best.
- Add clips from different videos, days and moods. One long clip helps less than several short ones from different places.
- Pick the group's collection in **Use** before you start, so members of other groups are not considered.
- If two members keep getting mixed up, add more clips for both and raise **Lead**.

### What VoiceID can't do

- It names whole lines. When two people talk in one line (a quick back-and-forth), the line gets one name, or none.
- Talking over each other, loud music, laughter and sound effects make matching less reliable.
- Very short lines get no name.
- Dubbed videos give the voice actor's voice, not the person on screen.
- It is not 100% right. Treat names as a helpful hint.

### What is saved

- VoiceID keeps only **voiceprints**: lists of numbers made from the clips. The sound itself is never saved. The file's sound is read into memory while it is open, through a temporary file in Salin's `voiceid` folder that is deleted straight away.
- Cards and collections are saved in `voiceid\voiceid.json` in Salin's folder. The matching settings are in `settings.json`.
- Clips can't be played back later, because their sound is not kept.

## Settings

The **Settings** tab shows the audio source (the PC's whole sound output), the speech model, whether it runs on the graphics card (CUDA) or the processor (CPU), and the model download when it is missing.

Salin remembers the translation mode, the manual language, every overlay option, the overlay's position and size, and the VoiceID matching settings. A damaged settings file is copied to `settings.damaged.json` and the defaults are used; Salin says so in the window. The same goes for `voiceid.json`.

## Speed

- The top bar shows the speed, for example `NVIDIA CUDA · 0.2× real time`. 0.2× means one second of speech takes 0.2 seconds to translate.
- Above 1.0× the PC can't keep up. Salin then skips the oldest waiting sound so subtitles stay close to what is playing, and says how much it skipped.
- Whisper Medium needs an NVIDIA graphics card (CUDA) for live subtitles. On the processor alone it is usually too slow.
- VoiceID adds very little: about 50 ms per line on the processor.

## Privacy and files

- No cloud service is used. The only downloads are the two models, each checked before use.
- Salin's files are in its own folder: `models` (the speech and voiceprint models), `settings.json`, and `voiceid` (VoiceID cards).
- Uninstalling with `Uninstall-Salin.ps1` keeps the models, settings and VoiceID cards. Add `-RemoveModel` to remove them too.

## Troubleshooting

- **No subtitles appear**: check that Salin says **LIVE** and the sound meter moves while something plays. Salin listens to the default Windows playback device; sound sent to another device is not heard.
- **Wrong language**: switch to **Manual language** and pick the language.
- **Subtitles lag behind**: look at the speed in the top bar. Above 1.0× the PC is too slow for live translation (see **Speed**).
- **The overlay is gone**: turn on **Show overlay** in the Overlay tab. If it is off-screen (a monitor was unplugged), it comes back to the bottom centre on the next start.
- **The player says it can't load libmpv-2.dll**: VoiceID's player uses mpv. Put `libmpv-2.dll` in an `mpv` folder inside Salin's folder, or next to salin.exe, or set the `SALIN_MPV_DLL` environment variable to its full path.
- **A file won't open in VoiceID**: Salin uses mpv to read it; a file mpv can't play can't be used.
- **Names are often wrong**: add more clips to the cards, pick one collection in **Use**, raise **Needed** or **Lead**, and check with **Test**.
- **Names rarely appear**: lower **Needed**, lower **Shortest**, or set **When unsure** to Guess.

## How VoiceID works (for contributors)

Salin is open source. VoiceID is a starting point; better models and smarter matching are welcome.

- **Voiceprints**: the WeSpeaker ResNet34 model (trained on VoxCeleb2, CC BY 4.0) turns speech into 256 numbers through ONNX Runtime on the CPU. Its input is 80 Kaldi log mel filter banks (25 ms frames every 10 ms, Hamming window, mean removed), computed in `src/voiceprint.rs`.
- **Clips**: silence is removed with a simple loudness check, then the speech is cut into pieces of about 3 seconds; each piece gets a voiceprint.
- **Cards**: a card's voice is the average direction of all its voiceprints.
- **Matching** (`src/voiceid.rs`): each finished line's speech gets one voiceprint, compared with every card in use by cosine similarity. The best card wins when it reaches **Needed** and beats the next one by **Lead**.
- **Saved data**: `voiceid/voiceid.json` holds the cards and the model id the voiceprints were made with. Voiceprints from another model can't be compared; Salin then asks for new clips.
- **Ideas**: separating speakers automatically (diarization) with automatic start and end marks, a voice-isolation step that removes music first, splitting lines with two speakers, warnings for clips that don't match the rest of their card, and a voice map.
