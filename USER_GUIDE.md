# Tiny Dictate — User Guide

A practical, plain-language guide to using **Tiny Dictate** day to day on **Linux (KDE Plasma 6)** and **Android**. Speech recognition, language detection, speaker diarization, and Markdown archiving all run **100% locally** on your device with zero cloud accounts required.

---

## 1. Everyday Dictation (Linux / KDE Plasma 6)

### Starting and Stopping
- **From the panel icon:** Click the microphone icon in your KDE panel to open the popup, then click **Start Dictating** (or enable *Left-click toggles dictation immediately* in widget settings).
- **From your keyboard:** Bind `tiny-dictate toggle` to a KDE shortcut (e.g. `Meta+D`), or turn on **Hold a key to talk** inside the widget's **Settings** (gear icon).
- **Hands-free single sentence:** Toggle the stopwatch icon (**Hands-free auto-stop**) — or the matching switch in **Settings** — to automatically stop and paste as soon as you finish speaking.
- **Cancel:** Click the **Discard this recording** button (or press your `tiny-dictate cancel` shortcut) to discard a recording without pasting or saving. In Meeting Mode, discarding and shutting down require a second click to confirm so you don't lose a live meeting by accident.

### Switching Languages
- **Auto-detect** listens across your active languages (default: **Finnish + English**) and locks onto the language you start speaking.
  - **Good to know:** Auto-detect locks onto **one language per recording**. Once turns are committed in a meeting, it stays on that language for the rest of that recording. If you plan to switch languages heavily mid-sentence ("Finglish"), pin a language manually.
- **Pin a language (`FI`, `EN`, …):** Click a language button — or middle-click the panel icon — to pin one language directly.
- **Add more languages:** Click **`+`** next to the language buttons to search and add any of the **39 offline TinyASR languages**. Packs marked *Instant* share a model you already downloaded.

### Where Your Text Goes
Use the 3 buttons along the bottom of the popup:
- **Paste** (`Ctrl+V`) — Copies to clipboard and pastes directly into normal apps and Ghostty.
- **Terminal** (`Ctrl+Shift+V`) — Copies and pastes into classic Linux terminals (like Konsole).
- **Copy Only** — Copies to clipboard without auto-pasting.

### Reviewing Recent Dictations
- Click any card under **Recent Dictations** to expand the full text and highlight/copy specific sentences (`Ctrl+C` or the **Selection** button).
- **Star** important entries so **Clear** won't remove them. Clicking **Clear** asks for confirmation first (and warns you if Autosave is off).
- Deleting an entry asks whether to **Remove from list** (keeps all saved files) or **Delete files too** (removes the saved transcript — or, in the Daily archive layout, only that entry's section from `YYYY-MM-DD.md` and that entry's own UID-tagged `*_cleaned*.md` / `*_compare*.md` AI copies, leaving other dictations from the same day untouched — plus any attachments folder and sibling AI files). If an entry's marker cannot be found in a daily file, the daily file is left unchanged while its AI copies are still removed and Tiny Dictate shows an error letting you know the text is still there. Older daily AI copies created without an entry ID are never deleted automatically; if any exist for that date, Tiny Dictate warns you that they may still contain the text.
- Click the **Folder** icon next to *Recent Dictations* to open your Markdown archive folder (`~/.local/share/tiny-dictate/archive` by default). Desktop keeps the most recent `20` items in the widget list (`general.history_limit` in `config.toml`), while all archived `.md` files remain in your archive folder.

### Improving Recognition of Names & Jargon
Open **Settings** (gear icon) → **Boosted Vocabulary** and add project names, technical terms, or people's names (e.g. `PipeWire`, `Ghostty`, `Klipper`). TinyASR immediately boosts those phrases without needing to retrain anything.

---

## 2. Recording Meetings (Desktop)

When you want to record a longer conversation instead of pasting into a text box:

1. Toggle **Meeting Mode (no time limit, saved without pasting)** (people icon next to Start Dictating, or in **Settings**).
   - Removes the 2-minute dictation cap (unlimited by default; configurable via `diarization.meeting_max_secs` in `config.toml`).
   - Skips `Ctrl+V` auto-pasting so it won't overwrite whatever window you're working in.
   - Always saves meetings to a Markdown file in your archive folder (even if Autosave is turned off for regular dictations), appending every completed turn and `★` bookmark straight to disk with periodic `fsync` and atomic rename on stop. If the app crashes or loses power, committed turns are preserved and automatically recovered into history on next start (only the last few seconds of uncommitted speech still in RAM can be lost).
2. Pick your **Audio Source** in **Settings → Meeting Mode & Speakers**:
   - **Mic** — Best for in-person rooms or solo notes.
   - **Mic + System** — Best for online calls (Teams, Meet, Zoom, Discord). Your own microphone is automatically labeled **You**, while the remote audio is captured cleanly from PipeWire's desktop monitor.
   - **System** — Captures desktop/call audio only (e.g. webinars or videos).
3. **Drop Live Bookmarks (`★ Mark`):** While recording, type an optional short note (or leave blank) and click **Mark** (or run `tiny-dictate mark "Decision"`). This inserts a timestamped `> ★ [MM:SS] note` callout right into the transcript.
4. **Attach Visual Material (`Capture`, `Attach`, `Paste`):** While recording (or afterwards on any expanded meeting card):
   - **Capture** opens KDE Spectacle's region selector and saves the screenshot at the exact meeting timestamp when you clicked **Capture** (recording never pauses).
   - **Attach** opens the file picker for one or more PNG, JPEG, or WebP files (slides, invoices, whiteboard photos).
   - **Paste** attaches an image directly from your Wayland clipboard.
   - Click **Attachments (N)** to preview thumbnails, edit titles/timestamps/comments, toggle **Include in AI Summary**, inspect or fix extracted OCR text, click **Analyze Now / Reanalyze**, open the archived image, or remove an attachment.
   - **Retention & privacy:** Tiny Dictate copies, preserves orientation, and strips GPS/EXIF/XMP/camera metadata (across JPEG, PNG, and WebP on both desktop and Android) into `<meeting>_attachments/` (user-private `0700`/`0600`). Removing an attachment (2-click confirm) or meeting deletes only the archived copy — your original source photos are never modified or deleted.

---

## 3. Speaker Identification (Diarization) & Named Voiceprints

By default, **Identify speakers** (speaker diarization) is **off** (0 MB RAM used). Turn it on in **Settings** whenever you want automatic speaker labels (`**Speaker 1:**`, `**Speaker 2:**`, or real names).

### Enrolling Named Voices (5 Seconds)
1. In **Settings**, enter a name (e.g. `Alice`) and click **Enroll (5s)**.
2. Speak naturally for 5 seconds.
3. Future meetings will match that voice automatically before assigning anonymous `Speaker 1` / `Speaker 2` labels.

### Teaching It Different Rooms & Microphones
Voiceprints store up to **6 distinct acoustic prototypes** per person (e.g. desk headset, echoey meeting room, phone mic) rather than blurring everything into one average:
- **Learn from 1-Click Rename:** If a meeting in a new room labels you `Speaker 1`, expand the card, click the **`Speaker 1`** chip, type your name, and keep **"Also learn voiceprint"** checked. That fixes both the transcript and saved `.md` file *and* teaches the device what you sound like in that room.
- **Optional Auto-Adaptation (Desktop):** Click the **Star** next to your own voiceprint in Settings to mark yourself as the device owner, then enable **Auto-adapt from solo mic dictations**. Whenever you dictate solo in a new room or mic, Tiny Dictate safely adds a new prototype only if the clip is clean (`>= 2s`) and already matches your voice closely enough to guarantee it's you.

---

## 4. Cleaning Up Transcripts with AI (Optional)

AI cleanup is completely optional and never modifies your original raw transcript. Note that AI cleanup is local only when the command you configure runs locally (for example, a local `tiny-dictate-cleanup` helper or `ollama`).

- **No local LLM needed — Copy AI Prompt:** Click the **Prompt** icon on any dictation card to copy your transcript wrapped in a clean Markdown cleanup prompt, ready to paste into any chat or tool you like.
- **CLI Cleanup (Optional):** If you have a local cleanup command (such as an installed `tiny-dictate-cleanup` helper or any stdin→stdout script), configure it in **Settings → AI Cleanup**.
  - When `tiny-dictate-cleanup` is detected, 1-click presets appear automatically: **Quick Compare** (2 models: Gemma E4B and Gemma 12B, or 3 with **Include Poro 3 35B**), **Compare All** (4 standard models, or 5 with **Include Poro 3 35B**), and individual model presets (Gemma E4B, Gemma 12B, Poro 2 8B, Poro 3 35B, and Qwen 9B). If no helper is installed, Settings stays clean with just **Prompt Only** and an optional custom shell command box.
  - **Comparing models:** In Compare mode, an inline **AI Comparison** panel appears right under your original transcript with clickable model tabs and timings. Switch between outputs, click **Copy** or **Save .md** on your favorite version (saved separately as `*_cleaned_<model>.md` without overwriting raw notes or earlier `_compare.md` files), or click **Default to `<model>`** once you pick a winner.
  - **Combined Visual + Transcript Summaries:** When a meeting has included attachments, running AI Cleanup automatically runs local `Qwen3-VL-8B-Vision` **once** sequentially over any uncached images (using `http://127.0.0.1:8181` with `local-ai-router.service` and `~/.local/share/local-ai/key` by default, or any other local OpenAI-compatible vision server via `TINY_DICTATE_LOCAL_AI_URL` + `TINY_DICTATE_SKIP_SYSTEMCTL=1`; with a non-blocking VRAM notice if `local-ai vision-status` reports limited GPU memory), caches the extracted text/observations in `analysis.json`, and sends the reviewed visual evidence directly to each selected text model in a single pass (Visual Evidence Interface v1 — supporting both spoken+visual and attachment-only meetings, with **Vision: X.Xs** displayed separately from per-model text timings). When a summary has open questions or verified attachment citations, **Review questions** jumps straight to `## Open Questions` and citation chips open the original archived attachment. If you later add, edit, or toggle attachments, an **Attachments changed** notice offers 1-click **Regenerate** without retranscribing audio.
  - **Cancel anytime:** Click **Cancel AI** on the card to abort a long-running cleanup cleanly.
  - **Customizing prompts:** Edit the prompt template in **Settings → AI Cleanup** (keep `{transcript}` where the text should go), or click **Reset Default** anytime to restore the built-in template.

---

## 5. Android Live Meeting Companion

The Android app focuses on offline, crash-resilient live meeting recording using the exact same Rust core. Transcripts are saved in app-private storage (`files/data/archive/`) and excluded from Android cloud backup (`allowBackup="false"`).

### First-Time Setup
1. Install the APK on your phone and open **Tiny Dictate Meeting**.
2. On the **Live** tab, tap **Download Starter Models** over Wi-Fi (downloads your active languages + VAD + language ID, ~82 MiB total) — or on **debug** builds, copy models directly from your PC over USB/wireless ADB with `./android/build-apk.sh --push-models`.

### Recording a Meeting
- On the **Live** tab, choose **Auto** or pin a single language (`FI`, `EN`, …), and check the **Identify speakers: ON / OFF / Model missing** chip (tap while idle to toggle or download the ~25 MiB WeSpeaker model).
- **Optional Pre-Meeting Roll Call:** Tap **Roll Call** next to *Start Live Meeting*, list participants in speaking order (choose **Permanent** or **This meeting only** per person), let each person speak for 5 seconds, and the meeting starts automatically with their names ready!
- Tap **Start Live Meeting**. A persistent notification keeps recording alive even when you lock the screen (`ForegroundService` + periodically renewed wake lock), and committed turns flush continuously to disk.
- Use the **Mark** bar at any time to drop timestamped `★` highlights (emoji supported).
- Tap **Photo** (camera) or **Gallery** (multi-select images) during recording or on any saved meeting card to attach slides, documents, or whiteboards at the meeting timestamp.
- Tap **Stop & Save** when finished, or **press and hold `Hold ×` for 1.2 seconds** to discard without saving.

### Reviewing, Renaming & Sharing
- Open the **Meetings** tab (keeps up to 50 unstarred + all starred meetings; older `.md` files remain in storage) and tap any meeting to view the full selectable transcript.
- Tap any speaker chip (`Speaker 1`, `Speaker 2`) to rename them across the meeting (keep **"Also update voiceprint"** checked to learn their voice for future meetings!).
- Use **Copy**, **AI Prompt**, **Share** (sends the `.md` file), **Export Bundle (`.zip`)** (when attachments are present — bundles the `.md` and `<meeting>_attachments/` folder so you can transfer it to your PC and run `tiny-dictate import-bundle <file.zip>` for local desktop Qwen3-VL + LLM cleanup), or **Delete** (asks for confirmation first).

### Syncing Voiceprints Between Desktop & Android
In the Android **Settings** tab under **Speakers & Named Voiceprints**:
- Tap **Export `voices.json`** to save your phone's voiceprints, or **Import `voices.json`** to load voiceprints from your desktop (`~/.local/share/tiny-dictate/voices.json`). Both platforms share the exact same multi-prototype format.

---

## 6. Quick Troubleshooting

- **Widget says "Daemon Offline":** Click **Start Daemon** inside the popup, or run `tiny-dictate daemon &` in a terminal. Make sure `tiny-dictate` is on your `PATH` (e.g. symlinked to `~/.local/bin/tiny-dictate`) or set its full path in the widget's right-click **Configure Tiny Dictate…** dialog.
- **Note about `config.toml` comments:** Changing settings from the Plasma widget or CLI rewrites `config.toml`, which strips custom inline comments.
- **Paste doesn't trigger in a terminal:** Switch the footer preset from **Paste** (`Ctrl+V`) to **Terminal** (`Ctrl+Shift+V`) for terminals like Konsole, or keep **Paste** for Ghostty and GUI apps.
- **Wrong microphone selected on Linux:** Tiny Dictate follows your active default microphone in KDE Plasma's Audio Volume applet (`pw-record`). Change your default input in KDE and the next recording uses it automatically.
- **Want zero extra RAM when not using speaker labels?** Turn **Identify speakers** off in Settings — WeSpeaker unloads from memory immediately.
