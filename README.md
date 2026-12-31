# Sanelma

Offline dictation and meeting notes for Linux (KDE Plasma) and Android.

Sanelma was called Tiny Dictate until version 0.2.0. The name comes from the Finnish word *sanella* (to dictate) and is also a Finnish woman's name.

Powered by [**TinyASR**](https://github.com/dkaraush/tinyasr) (quantized INT4 Zipformer + Silero VAD + `tinylid`) and **WeSpeaker ResNet34-LM** (optional pure-Rust ONNX speaker diarization & multi-prototype named voiceprints).

> **Looking for how to use it day-to-day?** See the **[User Guide](USER_GUIDE.md)** for a plain-language walkthrough of dictation, meeting recording, voiceprints, AI cleanup, and the Android app.

- **Zero GPU usage** — runs purely on CPU with SIMD acceleration (AVX-512 VNNI / AVX2 / NEON).
- **0% idle CPU** — sleeps on Unix + WebSocket IPC until triggered; models stay warm in RAM (~250 MiB for 2 languages; WeSpeaker adds 0 MiB when disabled).
- **Cross-platform Core (`crates/tiny-dictate-core`)** — ASR, `tinylid` language routing, WeSpeaker speaker diarization + named voiceprints, crash-resilient incremental Markdown archiving, and AI cleanup live in a platform-neutral Rust crate shared between Linux and Android.
- **Native Wayland & PipeWire (`crates/tiny-dictate-linux`)** — captures `Mic` (`pw-record`), `System` (`parecord @DEFAULT_MONITOR@`), or `Mic + System` (with auto-restart on channel drop), writes to KDE Klipper via native `zbus` D-Bus / Wayland clipboard, and pastes via persistent `/dev/uinput` (works with Ghostty `Ctrl+V` and Konsole `Ctrl+Shift+V`).
- **Multi-language `auto` mode (`fi` + `en`, or any TinyASR combination from 39 languages)** — incremental O(1) VAD pre-roll + bounded `tinylid` early lock + instant manual pinning. *(Note: `auto` mode locks onto one language per recording; see [Auto Mode Limitations](#how-simultaneous-multi-language-listening-works).)*
- **Meeting Mode, Attachments & Visual AI Summary** — incremental Markdown writer (atomic temp+fsync+rename on finalize), live timestamped bookmarks (`> ★ [MM:SS]`), **Meeting Attachments** (non-blocking KDE Spectacle region capture, disk attach, Wayland clipboard image paste, Android camera/gallery + portable `.zip` bundle export), local **Qwen3-VL-8B-Vision** structured extraction with editable OCR review & caching, unified **Combined Visual + Transcript Meeting Summaries** across all 4/5 text models, named voiceprint enrollment (5s), Pre-Meeting Roll Call on Android, and 1-click speaker renaming across history + saved `.md` files.

---

## Quick Start

### 1. Build (Release)

```bash
cargo build --release
mkdir -p ~/.local/bin
ln -sf "$PWD/target/release/sanelma" ~/.local/bin/sanelma
```

Binary is produced at `target/release/sanelma` and symlinked onto your `PATH` (used by the Plasma widget's default `sanelma` setting and the optional `systemd --user` unit).

#### Updating from 0.2.0

If you already installed Tiny Dictate 0.2.0, rebuild and link both the new command and a compatibility link for the old name:

```bash
cargo build --release
ln -sf "$PWD/target/release/sanelma" ~/.local/bin/sanelma
ln -sf sanelma ~/.local/bin/tiny-dictate
```

An existing `tiny-dictate.service` (or existing shortcuts and custom widget `binaryPath` settings) keeps working through that link. If you later switch to `sanelma.service`, disable `tiny-dictate.service` first — **do not run both services at the same time**.

### 2. Download Models (Finnish + English + VAD + tinylid)

```bash
./target/release/sanelma models download
```

Downloads are verified against pinned SHA-256 digests (for core models) and unpacked atomically into `~/.local/share/tiny-dictate/models/`:
- `hu-fi-et.tzf` (Finnish, Hungarian, Estonian)
- `en-ru-uk.tzf` (English, Russian, Ukrainian)
- `silero_vad.onnx` (Silero VAD)
- `tinylid.bin` (4 MiB spoken language ID)

To download different languages instead (e.g. Finnish, English, Swedish):

```bash
./target/release/sanelma models download --langs fi,en,sv
```

### 3. Optional: Create Config

```bash
./target/release/sanelma init-config
```

Edits live in `~/.config/tiny-dictate/config.toml` (see [`config.example.toml`](config.example.toml)).
> **Note:** Saving settings from the Plasma widget or CLI re-serializes `config.toml`, which removes inline TOML comments.

### 4. Start the Daemon

```bash
./target/release/sanelma daemon
```

### 5. Control It (or Bind to KDE Plasma 6 Shortcuts)

```bash
# Toggle listening on/off (ideal for a single global shortcut)
sanelma toggle

# Or bind explicit start / stop for hold-to-talk setups
sanelma start
sanelma stop

# Hands-free single-sentence mode (auto-stops via TinyASR's End-of-Turn head)
sanelma toggle --auto-stop

# Switch language mode instantly: auto -> fi -> en -> auto
sanelma lang cycle
sanelma lang fi
sanelma lang en
sanelma lang auto

# Cancel without pasting or saving
sanelma cancel

# Drop a live timestamped highlight while recording a meeting (`> ★ [MM:SS] note`)
sanelma mark "Action item for next sprint"

# Manage named voiceprints (5s enrollment, multi-prototype across rooms/mics, matched before Speaker 1 / Speaker 2)
sanelma voice enroll "Alice"
sanelma voice list
sanelma voice delete "Alice"

# Rename a speaker label in both Recent History and the saved Markdown file (add --learn to also update voiceprint)
sanelma rename 12 "Speaker 2" "Matti" --learn

# Copy transcript wrapped in your AI cleanup prompt, or run `ai.cleanup_command`
sanelma ai-prompt 12
sanelma ai-clean 12

# Capture or attach meeting images (non-blocking during active meetings, or post-meeting via --entry)
sanelma capture
sanelma attach slide1.png invoice.jpg --entry 12
sanelma paste-image --entry 12

# Import a portable Android meeting bundle (.zip or folder) into the desktop archive
sanelma import-bundle ~/Downloads/2026-12-30_10-30-00_meeting_bundle.zip

# Inspect status or stream live JSON events (partials, audio level, detected language)
sanelma status
sanelma subscribe
```

### Test Offline on Any WAV File

```bash
sanelma transcribe sample.wav --json
```

---

## KDE Plasma 6 Setup

### KDE Plasma 6 Panel Widget (GUI Expansion)

A native Plasma 6 Plasmoid lives in [`extensions/plasma-widget/local.tiny.dictate`](extensions/plasma-widget/local.tiny.dictate). It connects to the daemon's authenticated localhost WebSocket (`ws://127.0.0.1:47153`, zero polling) and provides:

- **Compact panel icon**: live recording indicator, pulsing dot, mini audio level bar, and `AUTO` / `FI` / `EN` badge (middle-click cycles language; left-click opens popup or toggles dictation directly via widget settings).
- **Expanded popup**: 1-click **Start / Stop**, protected **Discard** & **Shutdown** during meetings, hands-free **EOU auto-stop** toggle (synced with Settings), **Meeting Mode** toggle, **Live Bookmark bar (`★ Mark`)**, **Auto-detect** + active language pin chips + **`+` Manage Languages** drawer (39-language catalog), **Recent Dictations** (showing date for earlier days + recording length, click to expand selectable text, **1-Click Speaker Rename** chips with **"Also learn voiceprint"**, **Copy AI Prompt**, **Run / Cancel AI Cleanup**, interactive **AI Comparison Review**, **Star**, **Copy**, **Copy Selection**, confirmed **Clear unstarred**, clear **Remove from list / Delete files too** confirmation, and **Open Archive Folder**), and a 3-way **Paste / Terminal / Copy Only** footer.
- **Built-in Settings screen (gear icon)**: toggle every feature on/off live — **Meeting Mode (no time limit, saved without pasting)** (unlimited duration by default via `meeting_max_secs = 0`, always saves incremental meeting files to the archive folder even when regular Autosave is off), **Audio Source** (`Mic`, `Mic + System`, or `System`), **Identify speakers** (lazy-loaded WeSpeaker ResNet34-LM ONNX; 0 RAM when off), **Named Multi-Prototype Voiceprints** (5s enrollment, owner voice star + opt-in safe passive adaptation), **AI Cleanup** (optional local helper presets or custom CLI), **Autosave Markdown Archive** (`daily` / `per_entry` + folder path), **Persistent History**, **Boosted Vocabulary (`context_phrases`)**, **Show a small overlay while listening**, **Audio Feedback Chimes**, **Hold a key to talk** (KDE GlobalShortcuts Portal), clipboard restore, and trailing space.

### AI Cleanup Contract & Reference Helper

Sanelma pipes the prompt + transcript on `stdin` to any configured shell command (`ai.cleanup_command`) and reads cleaned Markdown from `stdout`. **AI cleanup is local only when your configured `ai.cleanup_command` runs a local model/service** — you are free to keep `cleanup_command` empty (using **Copy AI Prompt**) or point it at any local or custom CLI tool.

Metadata env vars passed to `ai.cleanup_command`:
- `TINY_DICTATE_PROMPT_MODE`: `"default"` or `"custom"`
- `TINY_DICTATE_HEADER_BYTES`: exact byte offset in `stdin` where the raw transcript starts (when `"default"`)
- `TINY_DICTATE_LANG`: detected language code (e.g. `fi`, `en`)
- `TINY_DICTATE_ENTRY_ID`: history entry ID

When an installed `tiny-dictate-cleanup` helper is detected in `~/.local/bin` or `$PATH`, the Plasma widget enables 1-click presets for:
- **Quick Compare** (`--compare --quick` — runs Gemma E4B and Gemma 12B sequentially with selectable tabs and timings; includes an optional **Include Poro 3 35B** checkbox for `--compare --quick --include-poro3`, running 3 models in order: Gemma E4B, Gemma 12B, Poro 3 35B)
- **Compare All** (`--compare` — runs the 4 standard models sequentially and displays selectable tabs with timings; partial failures appear in a separate warning banner; includes an optional **Include Poro 3 35B** checkbox for `--compare --include-poro3`, running 5 models)
- **Gemma E4B** (default: `gemma-4-E4B-it-Q4_K_M`, saved as `*_cleaned_gemma.md`)
- **Gemma 12B** (`--model gemma12`: `gemma-4-12b-it-Q5_K_M`, saved as `*_cleaned_gemma12.md`)
- **Poro 2 8B** (`--model poro`: `Llama-Poro-2-8B-Instruct.i1-Q6_K`, saved as `*_cleaned_poro.md`)
- **Poro 3 35B** (`--model poro3`: `Poro-3-35B-A3B.i1-Q4_K_M`, optional larger MoE model, saved as `*_cleaned_poro3.md`)
- **Qwen 9B** (`--model qwen`: `Qwen3.5-9B-Q8_0`, saved as `*_cleaned_qwen.md`)
- **Prompt Only** or any custom shell command.

> **Reference helper ownership:** [`scripts/tiny-dictate-cleanup`](scripts/tiny-dictate-cleanup) is a standalone reference implementation (supporting single-model, `--compare`, `--compare --quick`, `--include-poro3` with either comparison mode, and Visual Evidence Interface v1 including attachment-only meetings) for GitHub users and offline contract tests (`python3 scripts/test_cleanup_helper.py`). If your system already has an externally managed `~/.local/bin/tiny-dictate-cleanup`, keep that managed version and do not overwrite it from `scripts/`.

### Meeting Attachments & Visual AI Summary

During a live meeting (or afterwards on any saved meeting card), you can attach **screenshots** (KDE Spectacle rectangular region), **images from disk** (PNG, JPEG, WebP with multi-select), or **Wayland clipboard images** without interrupting audio capture or transcription:

- **Archive layout & portability:** Archived copies are validated (magic bytes, size <= 25 MiB, dimensions 16..12000 px), auto-oriented and scrubbed of GPS/EXIF/XMP/camera metadata (via Pillow on desktop, with a pure-Rust fallback on Android and headless Linux that removes JPEG/PNG/WebP metadata while preserving only a minimal EXIF `Orientation` tag on rotated JPEGs), and stored with `0700`/`0600` permissions in a sibling `<stem>_attachments/` folder (`attachment-001.png`, `thumb-001.jpg`, `metadata.json`, `analysis.json`) referenced by relative Markdown links (`> 📎 [MM:SS] Title` + `![Title](<stem>_attachments/attachment-001.png)`). Moving `<stem>.md` and `<stem>_attachments/` together preserves all links. Importing a bundle always allocates fresh archive filenames and rebuilds metadata from the validated bytes. Removing an attachment or meeting deletes **only** validated single-component archived copies — never your original source image.
- **Local Vision AI (`Qwen3-VL-8B-Vision`):** Connects strictly to localhost OpenAI-compatible endpoints (never logging keys or base64 data). On the default endpoint (`http://127.0.0.1:8181`), it starts `local-ai-router.service` via `systemctl --user` and reads the Bearer token from `~/.local/share/local-ai/key`. If you run a different local OpenAI-compatible vision server (such as standalone `llama-server` on another localhost port), set `TINY_DICTATE_LOCAL_AI_URL=http://127.0.0.1:<port>` (and `TINY_DICTATE_SKIP_SYSTEMCTL=1` if not managed by systemd; optional `TINY_DICTATE_LOCAL_AI_KEY_FILE` for a custom key file — the default key is never sent to non-default ports). Before uncached extraction, optionally checks `~/.local/bin/local-ai vision-status` and displays a non-blocking VRAM warning if `status == "limited"`. Extracts structured JSON separating `extracted_text` (OCR), `visual_observations`, and `uncertainty`, treating image text strictly as untrusted data. Results are cached in `analysis.json` by `(image_sha256, model_id, prompt_version)` so switching text models never reanalyzes unchanged images.
- **Combined Visual + Transcript Summaries (Visual Evidence Interface v1, single model, 2/3-model Quick Compare & 4/5-model Compare All):** Vision runs **once** sequentially across uncached included attachments (avoiding GPU model thrashing). With the managed `tiny-dictate-cleanup` helper and default prompt, reviewed visual evidence is passed via a private `0600` temporary JSON file (`TINY_DICTATE_VISUAL_EVIDENCE_FILE` + `TINY_DICTATE_VISUAL_EVIDENCE_VERSION=1`, automatically removed on completion or cancellation) so each text model runs in **one single pass** (including attachment-only meetings), with attachment anchors re-inserted verbatim into `## Cleaned Transcript`. Custom prompts and third-party commands keep the existing fallback path. In the Plasma results panel, **Review questions** jumps straight to any nonempty `## Open Questions` list section, and verified citation buttons open the meeting's stored original attachment directly by original index and timestamp (never trusting generated paths or URLs). Vision processing time is displayed separately from per-model text times, and an **Outdated Summary** warning appears whenever attachments are added, edited, toggled, or removed after a summary was generated.
- **Android capture & desktop transfer:** The Android companion supports live and post-meeting **Camera Photo** & **Gallery** attachment capture plus **Export Bundle (`.zip`)** via Android's Share sheet — transfer the `.zip` to your PC and run `sanelma import-bundle <file.zip>` to run local Qwen3-VL + text summaries on desktop with zero network exposure or credentials on the phone.

Install or update the Plasma widget for your user (no root required):

```bash
./extensions/plasma-widget/install.sh
```

Then right-click your panel → **Add or Manage Widgets** → search **Sanelma**.

### Global Shortcuts

Open **System Settings → Keyboard → Shortcuts → Add New → Command or Script...**:

| Action | Command | Suggested Shortcut |
|---|---|---|
| Toggle dictation | `/path/to/sanelma toggle` | `Meta+D` (or `F9`) |
| Cycle language (`auto` / `fi` / `en`) | `/path/to/sanelma lang cycle` | `Meta+Shift+D` |
| Cancel dictation | `/path/to/sanelma cancel` | `Meta+Escape` |

### Optional: Autostart via `systemd --user`

Create `~/.config/systemd/user/sanelma.service`:

```ini
[Unit]
Description=Sanelma local speech-to-text daemon
After=graphical-session.target pipewire.service

[Service]
ExecStart=%h/.local/bin/sanelma daemon
Restart=on-failure
RestartSec=2

[Install]
WantedBy=graphical-session.target
```

Then enable it when ready:

```bash
systemctl --user daemon-reload
systemctl --user enable --now sanelma.service
```

---

## Security & Privacy

- **Authenticated Localhost WebSocket (`ws://127.0.0.1:47153`):**
  - Any HTTP Upgrade request containing an `Origin` header is rejected (`403 Forbidden`), blocking browser-based CSRF / Cross-Site WebSocket Hijacking.
  - `Host` must match `127.0.0.1:<port>` or `localhost:<port>`, and total handshake header size is strictly bounded (`8 KiB` / `64` lines).
  - On each startup, the daemon generates a random 256-bit hex token and writes it with `0600` permissions to `$XDG_RUNTIME_DIR/tiny-dictate.ws-token` (sibling of `socket_path`). Clients must send `{"cmd":"auth","token":"..."}` as their first frame before receiving `Status`, subscribing to events, or executing any command.
  - The Unix IPC socket (`$XDG_RUNTIME_DIR/tiny-dictate.sock`) is also restricted to `0600`.
- **Biometric, Attachment & Transcript Privacy:**
  - Raw 256-D speaker embeddings (`speaker_embeddings`) are persisted locally in `history.jsonl` / `voices.json` only and are stripped from wire `Status` / `HistoryUpdated` payloads (clients receive only `learnable_speakers` names).
  - The Linux daemon never logs spoken transcript text to `stderr` / systemd journal (logs only language, duration, decode latency, and character count).
  - Clipboard writes on KDE Plasma 6 use `zbus` over session D-Bus (never passing clipboard text in child-process `argv`).
  - Attachment filenames, thumbnails, and bundle imports enforce strict single-component image-filename validation, symlink rejection, and plain-text UI rendering (`Text.PlainText` / escaped banners and tooltips) so untrusted titles or metadata can neither traverse outside the archive nor trigger rich-text HTML/image fetches.
  - On Android, `android:allowBackup="false"` prevents transcripts and voiceprints from being uploaded to cloud backups or device transfers.

---

## Reliability, Limits & Storage

- **Crash resilience & graceful shutdown:** In Meeting Mode (desktop and Android), every finalized turn and `★` bookmark is appended immediately to a per-meeting Markdown file with periodic `fsync` (`sync_data`), and final saves use atomic temp-file + `fsync` + `rename` + parent-directory `fsync`. Live sessions create an explicit `*.md.inprogress` marker removed on finalize, discard, or recovery; on startup, ONLY genuinely interrupted `.inprogress` meetings (including `_meeting_2.md`, `_meeting_3.md`, ...) are recovered in chronological order without evicting newer history or resurrecting finished/cleared meetings. On Linux, `SIGTERM` and `SIGINT` run the same graceful shutdown path as `sanelma shutdown` (finalizing active recordings and removing socket/token files). **What can still be lost:** only the current uncommitted speech tail still buffered in RAM (~a few seconds of the active turn) if the process is hard-killed (`SIGKILL`) or loses power before a turn boundary.
- **Recording duration limits:** Regular dictation defaults to `general.max_recording_secs = 120.0` (2 minutes). Meeting Mode defaults to `diarization.meeting_max_secs = 0.0` (**unlimited**); if you set a positive limit, the daemon warns 60 seconds before auto-stopping.
- **History limits:**
  - **Linux desktop:** keeps `general.history_limit` entries (default `20`, configurable in `config.toml`; starred entries are preserved when trimming). Older Markdown files remain in `archive_dir` (`~/.local/share/tiny-dictate/archive`).
  - **Android:** keeps up to `50` unstarred entries plus all starred entries in history. All saved `.md` files remain in app-private storage (`<app-files-dir>/data/archive/`) and can be shared via Android's Share sheet.

---

## How Simultaneous Multi-Language Listening Works

TinyASR v10 decodes **one language per streaming session** and pairs it with **`tinylid`** (a 4-bit Whisper-tiny language ID encoder gated by Silero VAD).

1. **Active language packs stay pre-loaded in RAM** (0 ms language switching).
2. **Stage 1 (Bounded Incremental Pre-Lock):** While waiting for speech, an energy pre-gate + incremental Silero VAD scan keeps CPU and RAM O(1) even across 10+ minutes of silence (1.5 s pre-roll). Once speech starts, untranscribed speech is never dropped before the language locks: `tinylid` classifies *only* between your configured `active` languages and locks once confident, or force-locks within **<= 10 seconds** after speech starts (feeding all retained speech since the first word into the session with exact timestamps).
3. **Stage 2 (Short-Clip Verification on Stop):** For short single-turn dictations where no turns were committed yet, stopping re-verifies the clip with `tinylid` and re-decodes in the winning language if needed.
4. **Known Limit — One Language per Recording in `auto` Mode:** Once `auto` mode locks and commits turns in a meeting, it stays on that locked language for the rest of that recording (it will not re-decode or switch languages mid-meeting). For heavily mixed bilingual meetings, pin one language manually or pause/restart between language blocks.

---

## Architecture & Extension Points

```text
Cargo.toml                       # Workspace root (builds `target/release/sanelma`)
crates/
├── tiny-dictate-core/           # Platform-neutral Rust library (Linux & Android)
│   └── src/
│       ├── config.rs            # TOML config, [ai] & [diarization] settings, XDG paths
│       ├── protocol.rs          # Versioned NDJSON IPC protocol (v3)
│       ├── models.rs            # 39-language .tzf catalog + SHA-256 verified downloader
│       ├── wav.rs               # 16 kHz WAV reader & RMS helper
│       ├── engine/
│       │   ├── router.rs        # LanguageRouter (bounded tinylid + sticky fallback + pin)
│       │   └── mod.rs           # ModelStore + O(1) pre-lock Utterance streaming & finalize
│       ├── speaker/mod.rs       # WeSpeaker ResNet34-LM ONNX, named voiceprints, bookmarks, rename
│       ├── archive.rs           # Scoped daily/per-entry Markdown, atomic LiveMeetingWriter, recovery
│       ├── attachments.rs       # Meeting attachment metadata, analysis cache, Markdown anchor sync
│       ├── vision.rs            # Localhost-only Qwen3-VL-8B-Vision client & JSON parser
│       ├── meeting.rs           # Headless cross-platform MeetingEngine (Android/mobile)
│       ├── pipeline.rs          # PostProcessor chain (whitespace, replacements, trailing space)
│       └── ai.rs                # AI cleanup prompt builder, Visual Evidence v1, cancelable runner
├── tiny-dictate-linux/          # Linux / Wayland / KDE Plasma 6 binary (`sanelma`)
│   └── src/
│       ├── audio/               # PipeWire mic + monitor capture (with auto-restart), chimes
│       ├── output/              # zbus Klipper/Wayland clipboard, /dev/uinput paste, timed hook
│       ├── attachments_io.rs    # Spectacle/kdialog/clipboard capture, EXIF scrub, safe .zip import
│       ├── shortcuts.rs         # XDG Desktop Portal GlobalShortcuts (Hold-to-Talk & Capture)
│       ├── ws.rs                # RFC 6455 localhost WebSocket (Origin/Host/header checks, fragments)
│       ├── daemon.rs            # Auth-gated IPC, bounded per-client writer threads, event loop
│       ├── daemon/
│       │   ├── session.rs       # Live dictation, Meeting Mode, & timed 5s voiceprint enrollment
│       │   └── handlers.rs      # DaemonCtx RPC handlers, atomic patch validation, AI/vision runner
│       ├── client.rs            # Sub-ms Unix socket CLI client
│       └── main.rs              # CLI entry point
└── tiny-dictate-android/        # Android ARM64 C-ABI cdylib (pure Rust)
    ├── include/tiny_dictate_android.h
    └── src/lib.rs
android/                         # Native Kotlin + Jetpack Compose Live Meeting companion app
├── build-apk.sh                 # Rust ARM64 (path-remapped) + Gradle APK builder & `--push-models`
└── app/src/main/
    ├── cpp/jni_bridge.c         # Standard UTF-8 byte[] NDK C JNI glue
    └── java/com/tinydictate/meeting/
        ├── NativeEngine.kt      # UTF-8 JNI wrapper, compact LiveMeetingState & MeetingSnapshot
        ├── ModelDownloader.kt   # HTTPS + GZIP + pinned SHA-256 model downloader
        ├── MeetingService.kt    # Non-blocking ForegroundService (`microphone`) + wake-lock renewal
        ├── MeetingViewModel.kt  # Foreground-aware Compose StateFlow + Roll Call + attachment bundles
        └── MainActivity.kt      # 3-tab Material 3 UI (Live, Meetings, Settings & Voices)
extensions/
└── plasma-widget/local.tiny.dictate/  # Native KDE Plasma 6 Plasmoid, AttachmentPanel & SummaryNav
scripts/
├── tiny-dictate-cleanup         # Standalone reference local AI cleanup helper
├── test_cleanup_helper.py       # Offline cleanup helper contract tests
├── test_summary_nav.mjs         # Plasma summary navigation & security regression tests
└── bench_visual_meetings.py     # Offline mock & live local visual meeting benchmark suite
```

---

## Android Live Meeting Companion (`android/`)

Reuses `tiny-dictate-core` directly on ARM64 Android (`aarch64-linux-android` with NEON SIMD):
- **Crash-resilient live meetings** via Android `ForegroundService` (`microphone`) + periodically renewed `PARTIAL_WAKE_LOCK` + `LiveMeetingWriter` (survives screen lock and multi-hour recordings without blocking the UI thread on stop).
- **Dual-language Auto-detect (`FI` + `EN`, or any of 39 TinyASR languages)** downloaded in-app over Wi-Fi with SHA-256 verification (or copied from your PC via `./android/build-apk.sh --push-models`).
- **WeSpeaker speaker diarization + Named Voiceprints + Pre-Meeting Roll Call**: toggle **Identify speakers** right from the Live tab chip or Settings, run an optional 5-second-per-speaker **Roll Call** (permanent or *this meeting only* voiceprints) right before a meeting starts, or **Export / Import `voices.json`** with desktop.
- **Accidental-tap safeguards**: press-and-hold (1.2 s) Discard (`×`) button while recording, and confirmation dialogs before deleting saved meetings or voiceprints.
- **Live `★` Bookmarks** (full UTF-8 / emoji support), **Live & Post-Meeting Photo / Gallery Attachments** (with **Export Bundle `.zip`** for desktop Qwen3-VL analysis), **1-Click Speaker Rename**, **Copy AI Prompt**, and **Share `.md`**.

### Install on Android

- **Requirements:** Android 8.0 (API 26) or newer, **ARM64 (`arm64-v8a`) only**.
- **GitHub Releases:** Download the signed `sanelma-<version>.apk` from [GitHub Releases](https://github.com/VilleNur/sanelma/releases) and open it to install.
- **Obtainium:** Add `https://github.com/VilleNur/sanelma` in [Obtainium](https://github.com/ImranR98/Obtainium) to install and receive updates automatically.

### Build the APK (Debug & Release Signing)

Requires a Rust toolchain with the `aarch64-linux-android` target, Android SDK & NDK (API 26+), and JDK 21 (`JAVA_HOME`, `ANDROID_HOME`, `ANDROID_NDK_HOME`). The project includes the Gradle wrapper (`android/gradlew`), so no system-wide Gradle installation is needed:

```bash
./android/build-apk.sh
# Optional (debug builds only): copy already-downloaded desktop models onto a USB/wireless-ADB phone
./android/build-apk.sh --push-models
```

> **Note on `--push-models` and release builds:** `./android/build-apk.sh --push-models` uses `adb shell run-as com.tinydictate.meeting`, which Android restricts to **debug** builds. On **release** builds, download the starter and language models directly inside the app over Wi-Fi (all in-app model downloads are verified against pinned SHA-256 digests).

For **release builds** (`./android/build-apk.sh --release`), keep your keystore and signing properties outside the repository:
1. Generate a private keystore outside the repo (`keytool -genkey -v -keystore ~/.config/tiny-dictate-signing/release.jks -keyalg RSA -keysize 2048 -validity 10000 -alias tiny-dictate`).
2. Supply signing credentials in one of these ways (checked in order):
   - **Recommended:** Create `~/.config/tiny-dictate-signing/keystore.properties` outside the repository (or point `TINY_DICTATE_SIGNING` to another `.properties` file path) with:
     ```properties
     storeFile=release.jks
     storePassword=...
     keyAlias=tiny-dictate
     keyPassword=...
     ```
   - Or place `android/keystore.properties` locally (ignored by Git), or export `TINY_DICTATE_KEYSTORE_FILE`, `TINY_DICTATE_KEYSTORE_PASSWORD`, `TINY_DICTATE_KEY_ALIAS`, and `TINY_DICTATE_KEY_PASSWORD`.
3. Run `./android/build-apk.sh --release`. When signing is configured, the script writes a verified signed `android/app/build/outputs/apk/release/sanelma-<version>.apk` and prints its signing certificate DN and SHA-256 fingerprint (failing the build if `apksigner` verification fails). If nothing is configured, it produces an unsigned `app-release-unsigned.apk`.

---

## License & Third-Party Notices

Licensed under the **Apache License 2.0** — see [`LICENSE`](LICENSE) and [`THIRD_PARTY.md`](THIRD_PARTY.md) for vendored code, neural model licenses, and training-data notices.
