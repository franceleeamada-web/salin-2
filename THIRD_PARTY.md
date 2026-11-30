# Third-party components

Salin is an original Rust application. Its dependencies are distributed under their own licenses; check each upstream project before redistributing a modified Salin build.

- `whisper-rs`: Unlicense. `whisper.cpp`: MIT license. The multilingual model files are separately downloaded GGML conversions of OpenAI Whisper Medium, Large-v2 and Large-v3 (MIT) from the `ggerganov/whisper.cpp` model repository (revision fb5ed936); model weights are not included in this source ZIP.
- Speech detector (1.0.5): Silero VAD v6.2.3 (`snakers4/silero-vad`, commit 5cd79456, **MIT**), the ONNX model `silero_vad.onnx`, run through ONNX Runtime. Separately downloaded; not included. Credit: Silero Team, "Silero VAD: pre-trained enterprise-grade Voice Activity Detector", https://github.com/snakers4/silero-vad.
- `wasapi`: MIT license.
- `eframe` / `egui`: MIT OR Apache-2.0.
- `reqwest`: MIT OR Apache-2.0.
- `sha2`: MIT OR Apache-2.0.
- `arboard`: MIT OR Apache-2.0.
- `rfd`: MIT OR Apache-2.0.
- `anyhow`: MIT OR Apache-2.0.
- `ort` (ONNX Runtime bindings): MIT OR Apache-2.0. ONNX Runtime itself (downloaded by `ort` at build time and linked into salin.exe): MIT license.
- `rustfft`: MIT OR Apache-2.0.
- `lofty` (1.0.6, writing lyrics into song files' tags): MIT OR Apache-2.0.
- VoiceID voiceprint model: WeSpeaker ResNet34 (`Wespeaker/wespeaker-voxceleb-resnet34-LM` on Hugging Face, revision f0c48c29), trained on VoxCeleb2, **CC BY 4.0**. Separately downloaded; not included in the source. Credit: H. Wang, C. Liang, S. Wang et al., "WeSpeaker: A research and production oriented speaker embedding learning toolkit", ICASSP 2023 (https://github.com/wenet-e2e/wespeaker).
- Find speakers' segmentation model (1.0.1): pyannote segmentation 3.0 (CNRS, **MIT**), as ONNX by the sherpa-onnx project (`csukuangfj/sherpa-onnx-pyannote-segmentation-3-0` on Hugging Face, revision 9403a690). Separately downloaded; not included. The speaker-finding steps in `src/diarize.rs` follow the sherpa-onnx reference script `speaker-diarization-onnx.py` (k2-fsa/sherpa-onnx, Apache-2.0). Credit: H. Bredin, "pyannote.audio 2.1 speaker diarization pipeline", Interspeech 2023; A. Plaquet and H. Bredin, "Powerset multi-class cross entropy loss for neural speaker diarization", Interspeech 2023.
- Voice isolation models (1.0.1): Deezer Spleeter 2-stems (voices and accompaniment, **MIT**), as ONNX by the sherpa-onnx project (`csukuangfj/sherpa-onnx-spleeter-2stems` on Hugging Face, revision 7001ba31). Separately downloaded; not included. Credit: R. Hennequin, A. Khlif, F. Voituret, M. Moussallam, "Spleeter: a fast and efficient music source separation tool with pre-trained models", JOSS 2020 (https://github.com/deezer/spleeter).
- libmpv (`libmpv-2.dll`, used by the VoiceID player): LGPL-2.1+ or GPL-2.0+ depending on the build. Loaded at run time and not included; the user provides it.
- The VoiceID player (`src/video_player.rs`) and the panel controls (`src/controls.rs`) are ports of Itsurang Bakal's own code.

See each crate's published license metadata and repository for the full license text.
