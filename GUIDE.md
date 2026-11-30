# Salin Guide

Salin listens to what your PC is playing and shows live English subtitles over your screen. Everything runs on this PC: no audio or text is sent anywhere. This guide covers every part of Salin and grows as new features are added.

> Salin gives you the gist of what is being said, live. Machine translation makes mistakes, mixes up names and misses jokes and context. It is not a replacement for official captions: when the creator releases those, use them.

## Getting started

1. Open Salin. The first time, it offers to download the speech model (**Whisper Medium**, about 1.53 GB, unless you picked another in **Settings → Engine → Model**) and the small speech detector (about 2.3 MB). Press **Download model** and wait for it to finish. Each file is checked after download, so a broken download is never used.
2. Press **Start** at the bottom of the window.
3. Play any video or audio on your PC: YouTube, a streaming site, a video file, a call.
4. English subtitles appear in the see-through overlay at the bottom of your screen, a moment after each sentence ends.
5. Press **Stop** when you are done.

The top bar shows whether Salin is listening (**LIVE**), how loud the sound is, and how fast this PC translates (see **Speed**).

## The window

Salin's window has three panels: one **half** that fills one side, and two **quarters** stacked on the other side. Every part of Salin is a tab in one of them. At first **Media** (the VoiceID player) is in the half on the left; **People**, **Speakers**, **Map** and **Matching** are in the top quarter; **Translate**, **Overlay**, **Transcript**, **Settings** and **Guide** are in the bottom quarter.

- **⇄** (beside the half's **+**) puts the half on the other side; the quarters move across. Right-clicking any tab and picking **Put the half on the right/left** does the same. The tabs stay in their panels.
- **Drag the dividers**: the one beside the half makes it wider or narrower; the one between the quarters makes one taller.
- **Drag a tab** onto another panel's tabs to move it there, or right-click it and pick **Move to the half / top quarter / bottom quarter**.
- **Double-click a tab** to let its panel fill the window; double-click again to put it back.
- **×** on a tab closes it. Closed tabs wait in every panel's **+** menu; nothing in them is lost. **+** also moves a tab from another panel.
- When a panel is wide, its settings spread out into columns side by side; when it is narrow they stack. Cards fill the width in a grid.
- A layout saved by Salin 1.0.3 (two halves) opens with its left half as the half and its right half's tabs in the quarters.
- Salin never changes the window's size or shape by itself. It opens at the size you left it (maximized if it was), with the tabs and the half's side where you left them. **Settings → Reset layout** puts them back.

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
- **Lock**: clicks go through the overlay to the video underneath. Unlock it to move or resize it: drag anywhere on it to move it, drag its edges to resize. Only the subtitles are drawn, with no outline or hint text, so an empty overlay can't be seen. Start Translate (or leave a line showing) to find it.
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

## Songs and lyrics

Salin can write out the lyrics of songs and keep them in a song library, so a song it has heard before shows its saved lines in time with it.

### Music switch

In the **Translate** tab, **Music → Song lyrics**:

- **Off**: speech only. Music is ignored.
- **On**: everything that plays is treated as a song.
- **Auto**: Salin switches Music mode on by itself while a song plays, and back off for speech. A song already in the library switches it on too.

While Music mode is on, the top bar shows **♪ Music mode** and the song's name, sung lines start with ♪, and speech is not translated. Voice isolation (installed from the Speakers tab) takes the singing out of the music first; without it, songs are written out with the music in, and Auto only switches on for songs already in the library.

### The song library

- Each song is saved as its own file in the `songs` folder, named **Song 1**, **Song 2** and so on until you rename it. Only a fingerprint of the sound is saved, never the sound itself.
- A new song is kept once it has at least two lines with words and has played for 20 seconds. A song ends after 4 seconds of silence.
- When a known song plays again, Salin recognises it within a few seconds (from anywhere in it), shows its saved lines on time and hears lines that are not settled yet again when the PC has time.
- Each line shows the wording heard most often. A line heard the same way twice is **settled** (✓).
- Lines are saved the way they are shown: in **Automatic** or **Always English** mode, a song in another language is saved in English.
- A song only learns the part it has heard. If a known song plays on past the part Salin has saved (for example, it was first heard halfway through), the rest is saved as a new song after about 24 seconds.

### Songs tab

- The list shows each song, how many of its lines are settled and how often it was heard.
- Double-click a song (or ✎) to rename it. Right-click or 🗑 deletes it, and **Undo** brings it back.
- Double-click a line to fix its wording. Your wording is always shown and never replaced by later hearings; ↺ goes back to the wording heard most often.
- **Save LRC…** saves timed lyrics for music players; **Save SRT…** saves subtitles timed from the start of the song.

### Get lyrics (Media)

Open a song file under **Media** and press **Get lyrics** in the **Song lyrics** row. Salin reads the whole file in the background, without playing it: it takes the singing out of the music, finds the lines and writes each one out up to three times, keeping the wording that comes up most often. The result goes into the library. If the song is already there, its lines are filled in, and lines you edited are left alone. **Stop** cancels; nothing is saved.

Once the file is in the library:

- **Save beside the file** saves `song.lrc` next to a sound file, or `video.srt` next to a video. If one is already there, Salin asks before replacing it.
- **Write into the file** puts the lyrics into the file's own tags (MP3, FLAC, M4A, OGG, Opus and AAC), so they travel with it. Only the lyrics change; the file's other tags are kept. The first time, the original is copied to `song.mp3.salin-original`. If that copy is already there from an earlier write, Salin says so and asks first, because no new copy is made.

### Speed of song lyrics

Writing out sung lines live takes about as long as the song on a laptop processor, so lines can come late or be skipped; an NVIDIA graphics card keeps up. **Get lyrics** has no such limit, because it does not need to keep up with the song. The language of a song's lines is worked out once per song, from its first line with words.

## VoiceID

VoiceID adds the name of the person speaking to each subtitle, for example `Ana: Thank you so much.` It is made for following a group of people, such as the members of an idol group in variety shows and interviews that have no captions.

VoiceID does not change anyone's voice. It only recognises voices: for each person you make a **VoiceID card**, give it a few clips of that person talking, and Salin compares every translated line with the cards.

The first time, the **People** tab offers to download the voiceprint model (about 27 MB). Finding speakers automatically needs one more small model, and voice isolation two more; the **Speakers** tab offers them.

VoiceID has five tabs: **Media** (the player, the timeline and the speaker lanes), **People** (the cards), **Speakers** (voice isolation and Find speakers), **Map** (the voice map) and **Matching** (when a line gets a name). Put Media in one half and the one you are working with in the other.

### Opening a file

1. Show the **Media** tab. The video fills the top of its half; the controls, the timeline and the speaker lanes are under it (they scroll when the half is short).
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

### People

Each person you want named gets a **card** in the **People** tab.

- Each card shows its **number** (#1, #2 …), name, colour, clip count and seconds of speech, with a meter: red is weak, amber fair, green good. 30 seconds of speech or more, from several different videos, works best.
- **New person** makes an empty card and puts the cursor in its name. **New person from part** (under the timeline) makes one from the marked part.
- **Rename**: double-click a card, press **F2**, or click **✎** on the card. Enter keeps the name, Esc cancels.
- **Delete**: click **🗑** on the card, press **Delete** with the card selected, or right-click it. **Ctrl+Z** brings it back.
- **Right-click** a card to rename it, delete it, move it to a collection, or switch it off for live names.
- Click a card to select it. Its details (name, colour, collection, live names on or off, its clips) show beside the cards when the tab is wide, or under them.
- To add more speech to someone, give them pieces from the lanes (see **Editing the lanes**), or mark a part, choose them under **Add the marked part to** and press **Add clip**.
- Clips added from the open file are shown in the card's colour along the bottom of the timeline.

### Collections

A collection is a group of people, for example one idol group. The collections are the chips at the top of **People**: **All**, one chip per collection with how many people are in it, and **Not in a collection**.

- Click a chip to show only those people. New people go into the collection shown.
- **New collection** makes one and puts the cursor in its name. **Double-click** a chip to rename it.
- **Drag a card** onto a chip to move it into that collection.
- **Right-click** a chip to rename or delete it. Deleting keeps its people; **Ctrl+Z** brings the collection back.
- In **Matching → Use** (or **Translate → Speaker names**) pick the collection you are watching. Salin then only considers those people, which means fewer mix-ups.

### Matching settings

The **Matching** tab decides when a line gets a name and how it looks.

- **Name who is speaking** turns VoiceID names on or off.
- **Use**: all VoiceIDs, or one collection.
- **Show as**: name and colour, name only (`Ana: text`), or colour only (the line in Ana's colour).
- **Show how sure (%)** adds the match percentage, for example `Ana (82%): text`. Handy while tuning.
- **Needed**: how alike a line's voice and a card must be. Higher gives fewer wrong names but more lines without a name.
- **Lead**: how much better the best card must be than the second best. Raise it when two people who sound alike get mixed up.
- **Shortest**: lines with less speech than this get no name. Short lines like "yes" or a laugh are hard to tell apart.
- **When unsure**: show no name, or show the best guess with a question mark (`Ana?: text`). **Guess range** sets how far below Needed a guess may be.
- **Remove music before naming**: cleans each line's sound (music, laughter, effects) before comparing its voice, with the Strength from the Speakers tab. It needs the voice isolation models and adds about 0.2 seconds per line.

### Test

**Test** (under the timeline) runs the whole open file through VoiceID, cut into lines the same way live translation cuts them.

- Each line shows the name it would get, the best and next-best card, and their percentages. Lines too short to judge are marked.
- The coloured band along the top of the timeline shows the same result: one colour per person, faded for guesses, grey for no name.
- Move the Matching sliders and the results change straight away. Click a line to hear it.
- Test uses only VoiceID; it does not translate.

### Voice isolation

Variety shows are full of background music, laughter and sound effects. **Voice isolation** removes them so only voices are left, before Salin finds speakers or makes voiceprints. It is on the **Speakers** tab.

- **Remove music and background sound** turns it on (it is on by default). The first time, press **Download** for its two models (about 79 MB).
- When a file is opened, Salin cleans its voices in the background (about 1 to 3 minutes per hour of video). "Voices cleaned." shows when it is done.
- **Strength**: how much of the non-voice sound is removed. Lower it if voices start to sound thin or robotic.
- **Hear**: switch the player between the **Original** sound and **Voices only**, to hear what the cleaning does. Changing Strength switches back to Original; pick Voices only again to hear the new strength.
- Clips you add, Test and Find speakers all use the cleaned voices while isolation is on. Live naming can clean each line too (**Matching → Remove music before naming**).
- Only the naming uses the cleaned sound. Translation always hears the normal sound.

### Find speakers

**Find speakers** listens to the whole file and works out who speaks when: every stretch of speech gets a start and an end mark, grouped by voice into **Speaker A**, **Speaker B** and so on. It works the way Bakal finds faces and groups them.

1. Open a file and press **Find speakers** (under the timeline, or on the Speakers tab). The first time, download the speaker-finding model (about 6 MB).
2. A bar shows the progress. An hour of video takes roughly 2 to 5 minutes on the processor; Fine scan detail takes longer.
3. The speakers appear as lanes under the timeline and as a list on the Speakers tab.

The settings, each with its ↺ reset:

- **Speakers**: **Automatic** finds out how many people talk, or pick an exact number (for example 4 members + 1 host = 5). An exact number groups much more accurately.
- **Strictness** (Automatic only): higher keeps similar voices apart but may split one person into two speakers; lower joins them but may merge two people.
- **Shortest**: pieces shorter than this are left out ("eh?", laughs).
- **Fill gaps**: a silence shorter than this inside one person's speech doesn't split it.
- **Padding**: a little extra before and after each piece so words aren't clipped.
- **Overlaps**: where two people talk at once. **Leave out** (recommended) keeps that speech out of voiceprints; **Use** keeps it.
- **Smallest**: speakers with less speech than this go to **Unsorted** (often laughter or noise).
- **Scan detail**: Fast, Normal or Fine. Fine catches quick back-and-forth best but takes about twice as long as Normal.
- **Same voice?**: speakers at least this alike get a link on the lanes.
- **Wave badges on the video**: see below.

Changing Speakers, Strictness, Shortest, Fill gaps, Padding or Smallest regroups straight away; the file is not listened to again. Changing Scan detail or isolation needs **Find speakers** again. Once you have edited the lanes, a changed setting waits for **Apply**, because applying it replaces your edits.

Each speaker in the list shows its pieces and seconds of speech, and:

- Click its name to select the speaker; double-click it (or **✎**, or **F2**) to rename it. Renaming a speaker that is paired with a person renames the person.
- **▶ Play** plays its pieces one after another.
- **Give to** pairs it with a person (or a **New person**): the lane takes their name and colour and its speech (up to 2 minutes) is added to their card. You can also drag the speaker's name onto the person's card in **People**, or select it and press their number.
- **Merge into** joins it with another speaker. **🗑** deletes its pieces (**Ctrl+Z** brings them back).
- **Sounds like Ana (78%)** appears when a speaker sounds like one of your cards, with a button to give it to that card.
- A warning appears when some of its pieces may be someone else.

### Speaker lanes

Under the timeline, each speaker gets a lane with its own wave, in its colour, on the same time scale as the timeline.

- **Overlaps** (two people at once) are shaded with stripes across all lanes, and both lanes show a wave there.
- **Same voice?** links above the lanes show speakers that sound alike (`Speaker A ↔ 82% Speaker C`) with a **Merge** button.
- **Click** a piece to select it (and move the playhead there); **Shift** or **Ctrl** + click adds more. **Double-click** a piece to hear it.
- **Drag** a piece's left or right edge to adjust its marks.
- **Click** a lane's name to select that speaker; double-click it to rename. **Click** an empty part of a lane to go there.
- **Right-click** a piece to play it, cut it there, give it to a person, move it to another lane, rename its speaker, or delete it.
- A piece with an amber outline and **!** doesn't sound like the rest of its speaker; it was probably given to the wrong one.
- **Mouse wheel** zooms like on the timeline (with more than six lanes it scrolls the lanes instead).

### Editing the lanes

The bar above the lanes says what is selected and has a button for each change, with its key:

- **▶ Play**: the selected pieces one after another.
- **✂ Cut** (**C**): cuts in two at the playhead, so a piece where two people talk one after the other can be split. It cuts the selected pieces; with none of them under the playhead, every piece under it.
- **🗑 Delete** (**Delete**): deletes the selected pieces, or the selected speaker's.
- **Give to** (or the person's number, **1** to **9**): gives the selection to that person. Pieces move to that person's lane (made if there is none) and their speech is added to the card; a whole selected speaker is paired with them. A number with no card yet makes a new person. With nothing selected but a marked part, the number adds the part to that person.
- **↶ Undo** (**Ctrl+Z**): takes back the last change: cuts, deletes, moves, merges, pairings, renames and deleted cards or collections.

Drag and drop:

- Drag pieces onto another lane to move them there, or onto a person's card in **People** to give them to that person.
- Drag a speaker's name onto a person's card to pair them, or onto another lane to merge them.
- While dragging, **People** shows **Drop here for a new person**.

**Esc** clears the selection and the marks. The keys work while Media or People is showing and you are not typing in a box.

### Wave badges

While a file plays, a small badge with a moving wave sits in the top-left corner of the video for whoever is talking: their name if they were added to a VoiceID, otherwise "Speaker B". When two people talk at once, two badges show. This helps you match a voice to the face on screen. Turn them off on the Speakers tab.

### Voice map

The **Map** tab shows every piece as a dot, coloured by speaker. Pieces that sound alike sit close together.

- Two colours mixed together: probably one person split in two, or two very alike voices. Merge them, or add more clips for both.
- A dot far from its own colour (amber ring): probably given to the wrong speaker.
- **Click** a dot to hear it (Shift or Ctrl + click adds it to the selection). **Drag** to draw a circle around dots; then **Give to** a person, **Move to lane**, **Delete**, **Play** them, or **Clear**.
- The map and the lanes share one selection: dots circled here are selected in the lanes too, so the keys work on them.

### Warnings on cards

- A card with a **⚠** has a clip that doesn't sound like the rest of the card. The card's clip list marks it with how alike it is. It was probably given to the wrong person: remove it.
- The People tab warns when two cards **sound very alike**. Add clips from other videos to both, and raise **Lead**.

### Tips for idol groups and variety shows

- Make one collection per group, and one card per member.
- Take clips from interviews, solo talking parts and lives: calm speech without music works best.
- Add clips from different videos, days and moods. One long clip helps less than several short ones from different places.
- Pick the group's collection in **Use** before you start, so members of other groups are not considered.
- If two members keep getting mixed up, add more clips for both and raise **Lead**.
- The quickest way to build cards: open an episode, set **Speakers** to the number of people, **Find speakers**, listen to each lane, then drag each lane's name onto the member's card (or select it and press the member's number).

### What VoiceID can't do

- Live, it names whole lines. When two people talk in one line (a quick back-and-forth), the line gets one name, or none. Find speakers on a file does split them.
- Talking over each other, loud music, laughter and sound effects make matching less reliable. Voice isolation helps with music and effects; overlapping voices are found and left out, not separated.
- Find speakers may split one person into two speakers or join two similar voices. Set the exact number of speakers when you know it, and fix the rest with Merge, Cut, dragging pieces between lanes, and the voice map.
- Very short lines get no name.
- Dubbed videos give the voice actor's voice, not the person on screen.
- It is not 100% right. Treat names as a helpful hint.

### What is saved

- VoiceID keeps only **voiceprints**: lists of numbers made from the clips. The sound itself is never saved. The file's sound is read into memory while it is open, through a temporary file in Salin's `voiceid` folder that is deleted straight away.
- Cards and collections are saved in `voiceid\voiceid.json` in Salin's folder. The matching settings are in `settings.json`.
- Clips can't be played back later, because their sound is not kept.
- The cleaned voices and the speakers found are kept in memory only while the file is open. **Hear: Voices only** writes the cleaned sound to a temporary file in the `voiceid` folder so the player can play it; it is deleted when the file is closed or Salin quits (and at the next start if Salin was stopped abruptly).

## Speech model

Pick the model in **Settings → Engine → Model**. Each one is its own download, and switching back to a model you already have does not download it again. A new choice is used the next time you press **Start**.

- **Whisper Medium** (about 1.53 GB): the fastest. Use it on a PC without an NVIDIA graphics card, or when a large model can't keep up.
- **Whisper Large-v2** (about 3.09 GB): usually the most accurate translation into English. Recommended with an NVIDIA graphics card (it needs about 4 GB of its memory).
- **Whisper Large-v3** (about 3.10 GB): writes down speech more accurately than Large-v2, but its translation into English is often weaker. Try it if Large-v2 gets names or words wrong in your language.

Salin also uses a **speech detector** (Silero VAD, about 2.3 MB, runs on the processor). It tells speech apart from music, noise and silence, so lines start and end on real speech, quiet words are kept, and music alone is never "translated". If it can't be used, Salin says so and listens for loudness instead, as before 1.0.5.

On an NVIDIA graphics card, finished lines are worked out with beam search (Whisper weighs five versions of each line and keeps the best), which translates noticeably better than taking the first guess. The line being spoken is refreshed as often as the PC allows, about every half second on a fast card. When Whisper gets stuck repeating the same word or phrase, Salin keeps it once.

## Settings

The **Settings** tab has **Reset layout** (tabs back where they started) and shows the audio source (the PC's whole sound output), the speech model, whether it runs on the graphics card (CUDA) or the processor (CPU), and the model download when it is missing.

Salin remembers the window's size (and whether it was maximized), where the tabs are, which side the half is on and the dividers, the translation mode, the manual language, every overlay option, the overlay's position and size, and the VoiceID matching settings. A damaged settings file is copied to `settings.damaged.json` and the defaults are used; Salin says so in the window. The same goes for `voiceid.json`.

## Speed

- The top bar shows the speed, for example `NVIDIA CUDA · 0.2× real time`. 0.2× means one second of speech takes 0.2 seconds to translate.
- Above 1.0× the PC can't keep up. Salin then skips the oldest waiting sound so subtitles stay close to what is playing, and says how much it skipped.
- Whisper Medium needs an NVIDIA graphics card (CUDA) for live subtitles. On the processor alone it is usually too slow. The Large models are about twice as slow as Medium; on the graphics card they should still keep up (check the speed in the top bar). If they don't, go back to Medium.
- VoiceID adds very little: about 50 ms per line on the processor, plus about 0.2 seconds when **Remove music before naming** is on.
- On a VoiceID file, voice isolation takes about 1 to 3 minutes per hour of video and Find speakers about 2 to 5 (Normal scan detail), on the processor.

## Privacy and files

- No cloud service is used. The only downloads are the models, each checked before use: the speech model and speech detector, the voiceprint model, and for VoiceID's automatic features the speaker-finding model and the two voice isolation models.
- Salin's files are in its own folder: `models` (all the models), `settings.json`, `voiceid` (VoiceID cards) and `songs` (the song library).
- Uninstalling with `Uninstall-Salin.ps1` keeps the models, settings and VoiceID cards. Add `-RemoveModel` to remove them too.

## Troubleshooting

- **No subtitles appear**: check that Salin says **LIVE** and the sound meter moves while something plays. Salin listens to the default Windows playback device; sound sent to another device is not heard.
- **Wrong language**: switch to **Manual language** and pick the language.
- **Subtitles lag behind**: look at the speed in the top bar. Above 1.0× the PC is too slow for live translation (see **Speed**). With a Large model, try Whisper Medium.
- **Lines appear for music or silence, or words are made up**: make sure the speech detector is installed (no warning about it in the window). Large-v2 makes things up less often than Medium.
- **The overlay is gone**: turn on **Show overlay** in the Overlay tab. If it is off-screen (a monitor was unplugged), it comes back to the bottom centre on the next start.
- **The player says it can't load libmpv-2.dll**: VoiceID's player uses mpv. Put `libmpv-2.dll` in an `mpv` folder inside Salin's folder, or next to salin.exe, or set the `SALIN_MPV_DLL` environment variable to its full path.
- **A file won't open in VoiceID**: Salin uses mpv to read it; a file mpv can't play can't be used.
- **Names are often wrong**: add more clips to the cards, pick one collection in **Use**, raise **Needed** or **Lead**, and check with **Test**.
- **Names rarely appear**: lower **Needed**, lower **Shortest**, or set **When unsure** to Guess.
- **Find speakers makes too many speakers**: set **Speakers** to the exact number, or lower **Strictness**, or raise **Smallest**.
- **Find speakers joins two people**: raise **Strictness**, or set the exact number of speakers; then check the voice map.
- **Voices sound robotic in Voices only**: lower **Strength**.

## How VoiceID works (for contributors)

Salin is open source. VoiceID is a starting point; better models and smarter matching are welcome.

- **Voiceprints**: the WeSpeaker ResNet34 model (trained on VoxCeleb2, CC BY 4.0) turns speech into 256 numbers through ONNX Runtime on the CPU. Its input is 80 Kaldi log mel filter banks (25 ms frames every 10 ms, Hamming window, mean removed), computed in `src/voiceprint.rs`.
- **Clips**: silence is removed with a simple loudness check, then the speech is cut into pieces of about 3 seconds; each piece gets a voiceprint.
- **Cards**: a card's voice is the average direction of all its voiceprints.
- **Matching** (`src/voiceid.rs`): each finished line's speech gets one voiceprint, compared with every card in use by cosine similarity. The best card wins when it reaches **Needed** and beats the next one by **Lead**.
- **Saved data**: `voiceid/voiceid.json` holds the cards and the model id the voiceprints were made with. Voiceprints from another model can't be compared; Salin then asks for new clips.
- **Voice isolation** (`src/isolation.rs`): Deezer's Spleeter 2-stems model (MIT; ONNX export by the sherpa-onnx project). Salin's 16 kHz sound is raised to 44.1 kHz in 20 s blocks (with 1 s margins), a 4096-point STFT goes through the voices and music networks, and the voices keep v² / (v² + m²) of each bin. **Strength** blends back the rest: voices + (1 − strength) × (original − voices). Resampling and the STFT are in `src/dsp.rs`.
- **Find speakers** (`src/diarize.rs`) follows the pyannote 3 pipeline as the sherpa-onnx reference implements it: the pyannote segmentation 3.0 model (MIT) marks up to three local speakers in each 10 s window (17 ms frames, two at once for overlaps); each local speaker gets a WeSpeaker voiceprint (overlapping frames left out when there is enough clean speech); the voiceprints are grouped by average-linkage clustering on cosine distance (the merge tree is made once and cut at **Strictness** or the fixed number); the windows are stitched back frame by frame, and each speaker's frames become pieces (**Fill gaps**, **Shortest**, **Padding**, **Smallest**).
- **Lanes and the map** (`src/speakers.rs`): every piece also gets its own voiceprint; a speaker's voice is the average of its pieces. The map places pieces by the two strongest directions of their voiceprints (principal components). "Same voice?" links compare speakers' voices; odd pieces are under 30% alike to their speaker, odd clips under 35% alike to the rest of their card, and similar cards over 70% alike.
- **Ideas**: separating two overlapping voices from each other, splitting live lines with two speakers, running the models on the graphics card, and better models as they appear.
