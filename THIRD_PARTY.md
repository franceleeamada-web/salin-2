# Third-party components

Salin is an original Rust application. Its dependencies are distributed under their own licenses; check each upstream project before redistributing a modified Salin build.

- `whisper-rs`: Unlicense. `whisper.cpp`: MIT license. The multilingual model file is a separately downloaded GGML conversion of OpenAI Whisper Medium from the MIT-licensed `ggerganov/whisper.cpp` model repository; model weights are not included in this source ZIP.
- `wasapi`: MIT license.
- `eframe` / `egui`: MIT OR Apache-2.0.
- `reqwest`: MIT OR Apache-2.0.
- `sha2`: MIT OR Apache-2.0.
- `arboard`: MIT OR Apache-2.0.
- `rfd`: MIT OR Apache-2.0.
- `anyhow`: MIT OR Apache-2.0.
- `ort` (ONNX Runtime bindings): MIT OR Apache-2.0. ONNX Runtime itself (downloaded by `ort` at build time and linked into salin.exe): MIT license.
- `rustfft`: MIT OR Apache-2.0.
- VoiceID voiceprint model: WeSpeaker ResNet34 (`Wespeaker/wespeaker-voxceleb-resnet34-LM` on Hugging Face, revision f0c48c29), trained on VoxCeleb2, **CC BY 4.0**. Separately downloaded; not included in the source. Credit: H. Wang, C. Liang, S. Wang et al., "WeSpeaker: A research and production oriented speaker embedding learning toolkit", ICASSP 2023 (https://github.com/wenet-e2e/wespeaker).
- libmpv (`libmpv-2.dll`, used by the VoiceID player): LGPL-2.1+ or GPL-2.0+ depending on the build. Loaded at run time and not included; the user provides it.
- The VoiceID player (`src/video_player.rs`) and the panel controls (`src/controls.rs`) are ports of Itsurang Bakal's own code.

See each crate's published license metadata and repository for the full license text.
