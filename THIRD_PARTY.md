# Third-Party Components, Models & Licenses

`tiny-dictate` itself is licensed under the **Apache License 2.0** (see [`LICENSE`](LICENSE)).
It vendors or downloads the following third-party software and model weights, each subject to its own upstream license terms. Model weights are downloaded on demand and are not committed to this repository.

---

## 1. Vendored Source Code

### TinyASR (`vendor/tinyasr`)
- **Upstream:** <https://github.com/dkaraush/tinyasr>
- **Vendored Snapshot:** Unmodified subset of upstream commit `c2e03f2` (upstream model weights and benchmark files omitted; full upstream license retained at [`vendor/tinyasr/LICENSE`](vendor/tinyasr/LICENSE)).
- **License:** Apache License 2.0.

---

## 2. Downloaded Neural Network Models (Not Bundled in Source)

### TinyASR Speech & Language ID Weights (`*.tzf`, `tinylid.bin`, `tinypar.tpar`)
- **Source:** <https://huggingface.co/TelegramMessenger/TinyASR>
- **License:** Apache License 2.0 (see upstream repository and Hugging Face model card for model-specific notices and training-data details).

### Silero VAD (`silero_vad.onnx`)
- **Upstream:** <https://github.com/snakers4/silero-vad> (distributed via `TelegramMessenger/TinyASR`)
- **License:** MIT License.

### WeSpeaker ResNet34-LM (`speaker_wespeaker.onnx`, optional)
- **Upstream:** <https://github.com/wenet-e2e/wespeaker> (ONNX export hosted at `k2-fsa/sherpa-onnx` release `speaker-recongition-models`)
- **WeSpeaker Code License:** Apache License 2.0.
- **Pretrained Model Weights License (`voxceleb_resnet34_LM`):** **Creative Commons Attribution 4.0 International (CC BY 4.0)** with attribution to the **VoxCeleb2** dataset (<https://www.robots.ox.ac.uk/~vgg/data/voxceleb/>). Per WeSpeaker's upstream documentation, pretrained checkpoints follow the license of their training dataset. Verify compliance with VoxCeleb2's CC BY 4.0 terms and attribution requirements before redistributing weights or derived artifacts.

---

## 3. Rust Crates (`Cargo.lock`)

Direct dependencies (and their primary licenses):
- `tract-onnx` — MIT / Apache-2.0
- `serde`, `serde_json` — MIT / Apache-2.0
- `toml` — MIT / Apache-2.0
- `flate2` — MIT / Apache-2.0
- `ureq` — MIT / Apache-2.0
- `clap` — MIT / Apache-2.0
- `wl-clipboard-rs` — MIT / Apache-2.0
- `evdev` — MIT / Apache-2.0
- `zbus` — MIT

> **Transitive dependencies & Android licence bundle:** Transitive crates resolved in `Cargo.lock` also include licenses such as **Unicode-3.0**, **ISC**, **BSD-2-Clause / BSD-3-Clause**, **Zlib**, and **CDLA-Permissive-2.0** (e.g. via `icu_*`, `ring`/`webpki-roots`, `flate2`/`miniz_oxide`, etc.). Android APK builds automatically generate and bundle a full third-party licence and model-attribution asset (`assets/licences.txt`, generated via `android/licences.py` and viewable in the app under **Settings → Licences**).

---

## 4. Android & Gradle Dependencies (`android/`)

- **AndroidX Core KTX, Lifecycle, Activity Compose, Jetpack Compose & Material 3** — Apache License 2.0
- **Kotlin Standard Library & Kotlinx Coroutines** — Apache License 2.0
- **Android Gradle Plugin & Gradle Wrapper (`gradlew`)** — Apache License 2.0

---

## 5. Optional External Desktop Tools & Local AI Runtimes (Not Bundled)

When optional features are used on Linux desktop, `tiny-dictate` invokes user-installed system tools or local services at runtime rather than bundling them:
- **KDE Spectacle** & **KDialog** (optional screenshot region capture and file picker for Meeting Attachments) — GPL / LGPL (KDE).
- **Python 3** & **Pillow** (optional desktop EXIF auto-orientation, metadata scrubbing, thumbnail generation, and safe `.zip` bundle import; pure-Rust JPEG/PNG/WebP metadata scrubbing is built in when Pillow is absent or on Android) — PSF / HPND-style MIT-CMU licenses.
- **Optional Local LLM / Vision Models** (e.g., `llama.cpp` / OpenAI-compatible localhost endpoints running Gemma, Qwen, Poro, or Qwen3-VL weights) — installed and managed separately by the user under each model's own license terms.
