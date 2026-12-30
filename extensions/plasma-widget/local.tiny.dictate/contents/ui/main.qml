pragma ComponentBehavior: Bound
import QtQuick
import QtWebSockets
import org.kde.plasma.plasmoid
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.plasma5support as Plasma5Support

PlasmoidItem {
    id: root

    readonly property var cfg: Plasmoid.configuration
    readonly property bool vertical: Plasmoid.formFactor === PlasmaCore.Types.Vertical

    // Live daemon state synchronized over localhost WebSocket (zero polling).
    property bool connected: false
    property string dictationState: "offline" // "offline" | "idle" | "listening" | "finalizing"
    property string languageMode: "auto"
    property var activeLanguages: ["fi", "en"]
    property string lastDetectedLang: ""
    property real lastDetectedConfidence: 0.0
    property bool lidEnabled: true
    property string outputMode: ""
    property string outputPreset: "paste"
    property bool handsFree: cfg.handsFreeDefault

    // Synced daemon settings object.
    property var settings: ({
        archive_enabled: true,
        archive_dir: "",
        archive_layout: "daily",
        archive_min_chars: 0,
        persist_history: true,
        chimes_enabled: true,
        chimes_volume: 0.35,
        portal_shortcuts_enabled: false,
        portal_shortcuts_active: false,
        portal_shortcuts_error: null,
        restore_clipboard: false,
        auto_stop_on_eou: false,
        trailing_space: false,
        audio_source: "mic",
        diarization_enabled: false,
        meeting_mode: false,
        speaker_threshold: 0.48,
        speaker_model_downloaded: false,
        speaker_model_loaded: false,
        owner_voice: null,
        auto_adapt_owner: false,
        ai_prompt_template: "",
        ai_cleanup_command: "",
        ai_helper_path: null,
        vision_model: "Qwen3-VL-8B-Vision",
        auto_analyze_live: false,
        enrolled_voices: [],
        context_phrases: [],
        history_limit: 20,
        meeting_max_secs: 0
    })

    // WebSocket authentication state (per-start 0600 runtime token).
    property bool wsAuthenticated: false
    property string wsAuthToken: ""
    property bool aiCleanPendingAck: false
    property string lastStartupWarningShown: ""

    // Voiceprint enrollment, live bookmark toast & AI cleanup / comparison review state.
    property bool enrollingVoice: false
    property string enrollingVoiceName: ""
    property real enrollProgressSecs: 0.0
    property string lastBookmarkText: ""
    property int aiCleaningId: -1
    property string aiProgressStage: ""
    property string aiProgressMessage: ""
    property int aiProgressCurrent: 0
    property int aiProgressTotal: 0
    property string aiStatusMessage: ""
    property var aiResults: ({})
    // Live meeting attachments & per-history-entry attachments map (keyed by String(entryId)).
    property var liveAttachments: []
    property string liveAttachmentsDir: ""
    property var historyAttachments: ({})

    // Language catalog & active model download progress.
    property var catalog: []
    property string downloadingCode: ""
    property string downloadingPack: ""
    property int downloadPercent: 0

    // Live audio + streaming partial transcript state.
    property real audioLevel: 0.0
    property var levelBars: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    property string partialLang: ""
    property string partialCommitted: ""
    property string partialOpen: ""
    property string partialTail: ""
    property string lastError: ""

    // Recent finalized dictations (newest first).
    ListModel {
        id: historyModel
    }
    readonly property alias history: historyModel

    // Launcher used only for starting the daemon offline (single-level single-quoted command).
    Plasma5Support.DataSource {
        id: launcher
        engine: "executable"
        onNewData: function(source) {
            disconnectSource(source)
        }
    }

    // Reads the 0600 per-start WebSocket auth token from $XDG_RUNTIME_DIR/tiny-dictate.ws-token.
    Plasma5Support.DataSource {
        id: tokenReader
        engine: "executable"
        onNewData: function(source, data) {
            disconnectSource(source)
            const tok = (data && data.stdout ? String(data.stdout) : "").trim()
            root.wsAuthToken = tok
            if (ws.status === WebSocket.Open) {
                if (tok.length > 0) {
                    ws.sendTextMessage(JSON.stringify({ cmd: "auth", token: tok }))
                } else {
                    root.lastError = i18n("Missing daemon auth token — restart tiny-dictate daemon.")
                }
            }
        }
    }

    // Hidden native Wayland/Qt clipboard helper for offline fallback without child process argv.
    TextEdit {
        id: offlineClipboardHelper
        visible: false
    }

    function shellSingleQuote(value) {
        return "'" + String(value).replace(/'/g, "'\\''") + "'"
    }

    function requestWsToken() {
        tokenReader.connectSource("cat \"${XDG_RUNTIME_DIR:-/tmp}/tiny-dictate.ws-token\" 2>/dev/null || true")
    }

    function copyToClipboard(text) {
        if (!text) return
        if (connected && wsAuthenticated && ws.status === WebSocket.Open) {
            sendCommand({ cmd: "copy", text: text })
            return
        }
        offlineClipboardHelper.text = text
        offlineClipboardHelper.selectAll()
        offlineClipboardHelper.copy()
        offlineClipboardHelper.text = ""
    }

    function openArchiveFolder() {
        const dir = (settings.archive_dir || "").trim()
        if (!dir) return
        // Use Qt.openUrlExternally with an encoded file:// URL — zero shell invocation.
        const url = "file://" + encodeURI(dir).replace(/#/g, "%23").replace(/\?/g, "%3F")
        Qt.openUrlExternally(url)
    }

    function startDaemon() {
        const bin = (cfg.binaryPath || "").trim()
        if (!bin) {
            lastError = "Set binaryPath in widget settings."
            return
        }
        lastError = ""
        // Single-level command with strict single-quoting (no nested sh -c double quotes).
        launcher.connectSource("setsid -- " + shellSingleQuote(bin) + " daemon </dev/null >/dev/null 2>&1 &")
        reconnectTimer.interval = 600
        reconnectTimer.restart()
    }

    function sendCommand(obj) {
        if (!connected || !wsAuthenticated || ws.status !== WebSocket.Open) {
            lastError = "Daemon is offline."
            return false
        }
        lastError = ""
        ws.sendTextMessage(JSON.stringify(obj))
        return true
    }

    function toggleDictation() {
        if (dictationState === "listening") {
            sendCommand({ cmd: "stop" })
        } else {
            const payload = { cmd: "toggle" }
            if (handsFree) payload.auto_stop = true
            sendCommand(payload)
        }
    }

    function cancelDictation() {
        sendCommand({ cmd: "cancel" })
    }

    function addBookmark(note) {
        sendCommand({ cmd: "bookmark", note: note || "" })
    }

    function renameSpeaker(id, from, to, learnVoice) {
        sendCommand({ cmd: "rename_speaker", id: id, from: from, to: to, learn_voice: !!learnVoice })
    }

    function enrollVoice(name) {
        if (!name || !name.trim()) return
        sendCommand({ cmd: "enroll_voice", name: name.trim() })
    }

    function deleteVoice(name) {
        if (!name) return
        sendCommand({ cmd: "delete_voice", name: name })
    }

    function copyAiPrompt(id) {
        sendCommand({ cmd: "copy_ai_prompt", id: id })
    }

    function cleanWithAi(id) {
        aiCleaningId = id
        aiCleanPendingAck = true
        aiStatusMessage = ""
        if (!sendCommand({ cmd: "clean_with_ai", id: id })) {
            aiCleaningId = -1
            aiCleanPendingAck = false
        }
    }

    function cancelAiCleanup() {
        sendCommand({ cmd: "cancel_ai_cleanup" })
    }

    function captureScreenshot(entryId) {
        const payload = { cmd: "capture_screenshot" }
        if (entryId !== null && entryId !== undefined && entryId >= 0) payload.entry_id = entryId
        sendCommand(payload)
    }

    function attachImages(entryId) {
        const payload = { cmd: "attach_images", paths: [] }
        if (entryId !== null && entryId !== undefined && entryId >= 0) payload.entry_id = entryId
        sendCommand(payload)
    }

    function pasteClipboardImage(entryId) {
        const payload = { cmd: "paste_clipboard_image" }
        if (entryId !== null && entryId !== undefined && entryId >= 0) payload.entry_id = entryId
        sendCommand(payload)
    }

    function updateAttachment(entryId, attachmentId, patch) {
        const payload = { cmd: "update_attachment", attachment_id: attachmentId, patch: patch || {} }
        if (entryId !== null && entryId !== undefined && entryId >= 0) payload.entry_id = entryId
        sendCommand(payload)
    }

    function removeAttachment(entryId, attachmentId) {
        const payload = { cmd: "remove_attachment", attachment_id: attachmentId }
        if (entryId !== null && entryId !== undefined && entryId >= 0) payload.entry_id = entryId
        sendCommand(payload)
    }

    function analyzeAttachment(entryId, attachmentId, force) {
        const payload = { cmd: "analyze_attachment", attachment_id: attachmentId, force: !!force }
        if (entryId !== null && entryId !== undefined && entryId >= 0) payload.entry_id = entryId
        sendCommand(payload)
    }

    function parseMmSs(text, fallbackSecs) {
        const s = String(text || "").trim()
        if (!s) return fallbackSecs || 0
        if (s.indexOf(":") >= 0) {
            const parts = s.split(":")
            const m = parseInt(parts[0], 10)
            const sec = parseFloat(parts[1])
            if (!isNaN(m) && !isNaN(sec) && m >= 0 && sec >= 0) return m * 60 + sec
        }
        const n = parseFloat(s)
        return (!isNaN(n) && n >= 0) ? n : (fallbackSecs || 0)
    }

    function attachmentsSnapshotKey(atts) {
        if (!Array.isArray(atts) || atts.length === 0) return ""
        const parts = []
        for (let i = 0; i < atts.length; i++) {
            const a = atts[i]
            if (a.include_in_ai === false) continue
            const an = a.analysis || null
            parts.push(
                (a.id || "") + "|" + Math.round((a.timestamp_secs || 0) * 10)
                + "|" + (a.sha256 || "") + "|" + (a.title || "") + "|" + (a.comment || "")
                + "|" + (an ? ((an.summary || "") + "|" + (an.extracted_text || "") + "|" + (an.visual_observations || []).join(",")) : "")
            )
        }
        return parts.join("\n")
    }

    function isAiSummaryOutdated(entryId) {
        const key = String(entryId)
        const res = aiResults[key]
        const info = historyAttachments[key]
        if (!res) return false
        const curKey = info ? attachmentsSnapshotKey(info.attachments || []) : ""
        return (res.attachmentsKey || "") !== curKey
    }

    function saveAiResult(id, label, text, copy) {
        sendCommand({ cmd: "save_ai_result", id: id, label: label || "", text: text || "", copy: !!copy })
    }

    function selectAiVariant(id, idx) {
        const key = String(id)
        const existing = aiResults[key]
        if (!existing) return
        const next = Object.assign({}, aiResults)
        next[key] = Object.assign({}, existing, { selectedIdx: idx })
        aiResults = next
    }

    function dismissAiResult(id) {
        const key = String(id)
        if (!aiResults[key]) return
        const next = Object.assign({}, aiResults)
        delete next[key]
        aiResults = next
    }

    function aiHelperCommand(preset) {
        const helper = (settings.ai_helper_path || "tiny-dictate-cleanup").trim()
        if (preset === "compare") return helper + " --compare"
        if (preset === "compare5") return helper + " --compare --include-poro3"
        if (preset === "gemma") return helper
        if (preset === "qwen") return helper + " --model qwen"
        if (preset === "poro") return helper + " --model poro"
        if (preset === "gemma12") return helper + " --model gemma12"
        if (preset === "poro3") return helper + " --model poro3"
        return ""
    }

    function currentAiPreset() {
        const cmd = (settings.ai_cleanup_command || "").trim()
        if (!cmd) return "off"
        const tokens = cmd.split(/\s+/)
        if (tokens.length === 0) return "custom"
        const exe = tokens[0].replace(/^["']|["']$/g, "")
        if (!exe.endsWith("tiny-dictate-cleanup")) return "custom"
        const args = tokens.slice(1)
        if (args.length === 0) return "gemma"
        if (args.length === 1 && args[0] === "--compare") return "compare"
        if (args.length === 2
            && ((args[0] === "--compare" && args[1] === "--include-poro3")
                || (args[0] === "--include-poro3" && args[1] === "--compare"))) {
            return "compare5"
        }
        let modelVal = null
        if (args.length === 2 && args[0] === "--model") {
            modelVal = args[1].replace(/^["']|["']$/g, "").toLowerCase()
        } else if (args.length === 1 && args[0].indexOf("--model=") === 0) {
            modelVal = args[0].slice(8).replace(/^["']|["']$/g, "").toLowerCase()
        }
        if (modelVal === "gemma" || modelVal === "gemma-4-e4b-it-q4_k_m") return "gemma"
        if (modelVal === "qwen" || modelVal === "qwen3.5-9b-q8_0") return "qwen"
        if (modelVal === "poro3" || modelVal === "poro-3-35b-a3b.i1-q4_k_m") return "poro3"
        if (modelVal === "poro" || modelVal === "llama-poro-2-8b-instruct.i1-q6_k") return "poro"
        if (modelVal === "gemma12" || modelVal === "gemma-4-12b-it-q5_k_m") return "gemma12"
        return "custom"
    }

    function shortModelLabel(label) {
        if (!label) return i18n("Cleaned")
        const low = label.trim().toLowerCase()
        if (low === "gemma-4-12b-it-q5_k_m" || low === "gemma12" || low.indexOf("gemma-4-12b") >= 0 || low.indexOf("gemma 4 12b") >= 0 || low.indexOf("gemma 12b") >= 0) {
            return "Gemma 12B"
        }
        if (low === "gemma-4-e4b-it-q4_k_m" || low === "gemma" || low.indexOf("gemma-4-e4b") >= 0 || low.indexOf("gemma 4 e4b") >= 0 || low.indexOf("gemma e4b") >= 0) {
            return "Gemma E4B"
        }
        if (low === "poro-3-35b-a3b.i1-q4_k_m" || low === "poro3" || low.indexOf("poro-3") >= 0 || low.indexOf("poro 3") >= 0 || low.indexOf("poro3") >= 0) {
            return "Poro 3 35B"
        }
        if (low === "llama-poro-2-8b-instruct.i1-q6_k" || low === "poro" || low.indexOf("poro-2") >= 0 || low.indexOf("poro 2") >= 0 || low.indexOf("poro") >= 0) {
            return "Poro 2 8B"
        }
        if (low === "qwen3.5-9b-q8_0" || low === "qwen" || low.indexOf("qwen") >= 0) {
            return "Qwen 9B"
        }
        return label
    }

    function modelPresetForLabel(label) {
        if (!label) return ""
        const low = label.trim().toLowerCase()
        if (low === "gemma-4-12b-it-q5_k_m" || low === "gemma12" || low.indexOf("gemma-4-12b") >= 0 || low.indexOf("gemma 4 12b") >= 0 || low.indexOf("gemma 12b") >= 0) {
            return "gemma12"
        }
        if (low === "gemma-4-e4b-it-q4_k_m" || low === "gemma" || low.indexOf("gemma-4-e4b") >= 0 || low.indexOf("gemma 4 e4b") >= 0 || low.indexOf("gemma e4b") >= 0) {
            return "gemma"
        }
        if (low === "poro-3-35b-a3b.i1-q4_k_m" || low === "poro3" || low.indexOf("poro-3") >= 0 || low.indexOf("poro 3") >= 0 || low.indexOf("poro3") >= 0) {
            return "poro3"
        }
        if (low === "llama-poro-2-8b-instruct.i1-q6_k" || low === "poro" || low.indexOf("poro-2") >= 0 || low.indexOf("poro 2") >= 0 || low.indexOf("poro") >= 0) {
            return "poro"
        }
        if (low === "qwen3.5-9b-q8_0" || low === "qwen" || low.indexOf("qwen") >= 0) {
            return "qwen"
        }
        return ""
    }

    function formatMmSs(secs) {
        const total = Math.max(0, Math.floor(secs || 0))
        const m = Math.floor(total / 60)
        const s = total % 60
        return (m < 10 ? "0" : "") + m + ":" + (s < 10 ? "0" : "") + s
    }

    function setLanguageMode(mode) {
        sendCommand({ cmd: "set_lang", mode: mode })
    }

    function cycleLanguageMode() {
        sendCommand({ cmd: "cycle_lang" })
    }

    function addLanguage(code) {
        sendCommand({ cmd: "add_language", code: code })
    }

    function removeLanguage(code) {
        sendCommand({ cmd: "remove_language", code: code })
    }

    function setOutputPreset(preset) {
        sendCommand({ cmd: "set_output", mode: preset })
    }

    function updateSettings(patch) {
        sendCommand({ cmd: "update_settings", patch: patch })
    }

    function setVocabulary(phrases) {
        sendCommand({ cmd: "set_vocabulary", phrases: phrases })
    }

    function deleteHistory(id, deleteCleaned) {
        sendCommand({ cmd: "delete_history", id: id, delete_cleaned: !!deleteCleaned })
    }

    function toggleStar(id) {
        sendCommand({ cmd: "toggle_star", id: id })
    }

    function clearHistory() {
        sendCommand({ cmd: "clear_history" })
    }

    function shutdownDaemon() {
        sendCommand({ cmd: "shutdown" })
    }

    function shortLangLabel(mode) {
        if (!mode) return "—"
        if (mode.toLowerCase() === "auto") return "AUTO"
        return mode.toUpperCase()
    }

    function replaceHistory(list) {
        historyModel.clear()
        const attMap = {}
        if (!Array.isArray(list)) {
            historyAttachments = attMap
            return
        }
        for (let i = 0; i < list.length; i++) {
            const h = list[i]
            const eid = h.id || 0
            historyModel.append({
                entryId: eid,
                timestampMs: h.timestamp_ms || 0,
                lang: h.lang || "",
                confidence: h.confidence !== undefined && h.confidence !== null ? h.confidence : -1.0,
                text: h.text || "",
                durationSecs: h.duration_secs || 0.0,
                decodeMs: h.decode_ms || 0,
                starred: !!h.starred,
                learnableSpeakers: Array.isArray(h.learnable_speakers)
                    ? h.learnable_speakers.join("|")
                    : (h.speaker_embeddings ? Object.keys(h.speaker_embeddings).join("|") : "")
            })
            attMap[String(eid)] = {
                dir: h.attachments_dir || "",
                attachments: Array.isArray(h.attachments) ? h.attachments : [],
                lastAiFingerprint: h.last_ai_attachments_fingerprint || ""
            }
        }
        historyAttachments = attMap
    }

    function applyStatus(st) {
        if (!st) return
        dictationState = st.state || "idle"
        languageMode = st.language_mode || "auto"
        if (Array.isArray(st.active_languages) && st.active_languages.length > 0) {
            activeLanguages = st.active_languages
        }
        lastDetectedLang = st.last_detected_lang || ""
        lidEnabled = !!st.lid_enabled
        outputMode = st.output_mode || ""
        if (st.output_preset) outputPreset = st.output_preset
        if (st.settings) {
            settings = st.settings
            handsFree = !!st.settings.auto_stop_on_eou || cfg.handsFreeDefault
        }
        if (Array.isArray(st.catalog)) catalog = st.catalog
        if (Array.isArray(st.history)) replaceHistory(st.history)
        liveAttachments = Array.isArray(st.live_attachments) ? st.live_attachments : []
        liveAttachmentsDir = st.live_attachments_dir || ""
        if (st.startup_warning && st.startup_warning.length > 0 && st.startup_warning !== lastStartupWarningShown) {
            lastStartupWarningShown = st.startup_warning
            lastError = st.startup_warning
        }
    }

    function pushLevel(rms) {
        const scaled = Math.min(1.0, Math.pow(Math.max(0.0, rms) * 5.5, 0.72))
        audioLevel = scaled
        const next = levelBars.slice(1)
        next.push(scaled)
        levelBars = next
    }

    function resetLiveDisplay() {
        audioLevel = 0.0
        levelBars = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        partialLang = ""
        partialCommitted = ""
        partialOpen = ""
        partialTail = ""
    }

    function handleMessage(raw) {
        let msg
        try {
            msg = JSON.parse(raw)
        } catch (e) {
            return
        }

        if (msg.status === "ok") {
            if (!wsAuthenticated) {
                wsAuthenticated = true
                connected = true
            }
            if (aiCleanPendingAck) {
                aiCleanPendingAck = false
            }
            if (msg.state) applyStatus(msg.state)
            return
        }
        if (msg.status === "error") {
            if (aiCleanPendingAck) {
                aiCleanPendingAck = false
                aiCleaningId = -1
            }
            lastError = msg.error || "Unknown daemon error"
            return
        }

        switch (msg.event) {
        case "state_changed":
            dictationState = msg.state || "idle"
            if (msg.language_mode) languageMode = msg.language_mode
            if (dictationState === "listening") {
                lastError = ""
                liveAttachments = []
                liveAttachmentsDir = ""
                resetLiveDisplay()
            } else if (dictationState === "idle") {
                audioLevel = 0.0
                levelBars = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
                liveAttachments = []
                liveAttachmentsDir = ""
            }
            break
        case "language_mode_changed":
            if (msg.mode) languageMode = msg.mode
            break
        case "languages_changed":
            if (msg.mode) languageMode = msg.mode
            if (Array.isArray(msg.active_languages)) activeLanguages = msg.active_languages
            if (msg.lid_enabled !== undefined) lidEnabled = !!msg.lid_enabled
            if (Array.isArray(msg.catalog)) catalog = msg.catalog
            break
        case "output_mode_changed":
            if (msg.output_mode) outputMode = msg.output_mode
            if (msg.output_preset) outputPreset = msg.output_preset
            break
        case "settings_changed":
            if (msg.settings) settings = msg.settings
            break
        case "history_updated":
            if (Array.isArray(msg.history)) replaceHistory(msg.history)
            break
        case "voices_changed": {
            const nextSettings = Object.assign({}, settings)
            nextSettings.enrolled_voices = Array.isArray(msg.voices) ? msg.voices : []
            settings = nextSettings
            break
        }
        case "voice_enroll_status":
            enrollingVoice = !!msg.active && !msg.done
            enrollingVoiceName = msg.name || ""
            enrollProgressSecs = msg.progress_secs || 0.0
            if (msg.done) {
                if (msg.error) {
                    lastError = msg.error
                } else if (msg.name) {
                    aiStatusMessage = i18n("Voiceprint saved for %1", msg.name)
                    aiStatusTimer.restart()
                }
            }
            break
        case "bookmark_added":
            lastBookmarkText = "★ [" + formatMmSs(msg.timestamp_secs || 0) + "]"
                + (msg.note && msg.note.length > 0 ? " " + msg.note : "")
            bookmarkToastTimer.restart()
            break
        case "attachments_updated":
            if (msg.entry_id === undefined || msg.entry_id === null) {
                liveAttachments = Array.isArray(msg.attachments) ? msg.attachments : []
                liveAttachmentsDir = msg.attachments_dir || ""
            } else {
                const nextMap = Object.assign({}, historyAttachments)
                const prevInfo = nextMap[String(msg.entry_id)] || {}
                nextMap[String(msg.entry_id)] = {
                    dir: msg.attachments_dir || prevInfo.dir || "",
                    attachments: Array.isArray(msg.attachments) ? msg.attachments : [],
                    lastAiFingerprint: prevInfo.lastAiFingerprint || ""
                }
                historyAttachments = nextMap
            }
            break
        case "ai_cleanup_progress":
            if (aiCleaningId === msg.id || aiCleaningId < 0) {
                aiCleaningId = msg.id
                aiProgressStage = msg.stage || ""
                aiProgressMessage = msg.message || ""
                aiProgressCurrent = msg.current || 0
                aiProgressTotal = msg.total || 0
            }
            break
        case "ai_cleanup_finished":
            if (aiCleaningId === msg.id) {
                aiCleaningId = -1
                aiProgressStage = ""
                aiProgressMessage = ""
                aiProgressCurrent = 0
                aiProgressTotal = 0
            }
            aiCleanPendingAck = false
            if (msg.error) {
                lastError = msg.error
            } else {
                const variants = Array.isArray(msg.variants) && msg.variants.length > 0
                    ? msg.variants
                    : [{ label: "Cleaned", duration_secs: null, text: msg.cleaned_text || "" }]
                const warnings = Array.isArray(msg.warnings) ? msg.warnings : []
                const attInfo = historyAttachments[String(msg.id)]
                const next = Object.assign({}, aiResults)
                next[String(msg.id)] = {
                    variants: variants,
                    warnings: warnings,
                    visionDurationSecs: msg.vision_duration_secs !== undefined && msg.vision_duration_secs !== null
                        ? Number(msg.vision_duration_secs)
                        : null,
                    attachmentsKey: attInfo ? attachmentsSnapshotKey(attInfo.attachments || []) : "",
                    savedFile: msg.saved_file || "",
                    selectedIdx: 0
                }
                aiResults = next
                if (variants.length > 1 || warnings.length > 0) {
                    aiStatusMessage = warnings.length > 0
                        ? i18n("Comparison finished (%1 ok, %2 warning) — review & pick preferred version", variants.length, warnings.length)
                        : i18n("Comparison ready (%1 models) — review & pick preferred version", variants.length)
                } else {
                    aiStatusMessage = msg.saved_file
                        ? i18n("AI cleaned note saved to archive & copied")
                        : i18n("AI cleanup completed")
                }
                aiStatusTimer.restart()
            }
            break
        case "ai_result_saved":
            aiStatusMessage = msg.copied
                ? i18n("Saved & copied %1 result", shortModelLabel(msg.label))
                : i18n("Saved %1 result to archive", shortModelLabel(msg.label))
            aiStatusTimer.restart()
            break
        case "model_download_progress":
            if (msg.done) {
                downloadingCode = ""
                downloadingPack = ""
                downloadPercent = 0
                if (msg.error) lastError = msg.error
            } else {
                downloadingCode = msg.code || ""
                downloadingPack = msg.pack || ""
                downloadPercent = msg.percent || 0
            }
            break
        case "language_detected":
            lastDetectedLang = msg.lang || ""
            lastDetectedConfidence = msg.confidence || 0.0
            break
        case "audio_level":
            pushLevel(msg.rms || 0.0)
            break
        case "partial":
            partialLang = msg.lang || partialLang
            partialCommitted = msg.committed || ""
            partialOpen = msg.open || ""
            partialTail = msg.tail || ""
            break
        case "final":
            partialLang = msg.lang || ""
            partialCommitted = msg.text || ""
            partialOpen = ""
            partialTail = ""
            if (msg.text && msg.text.length > 0) {
                historyModel.insert(0, {
                    entryId: msg.id || 0,
                    timestampMs: msg.timestamp_ms || Date.now(),
                    lang: msg.lang || "",
                    confidence: msg.confidence !== undefined && msg.confidence !== null ? msg.confidence : -1.0,
                    text: msg.text,
                    durationSecs: msg.duration_secs || 0.0,
                    decodeMs: msg.decode_ms || 0,
                    starred: !!msg.starred,
                    learnableSpeakers: Array.isArray(msg.learnable_speakers) ? msg.learnable_speakers.join("|") : ""
                })
                const maxHist = (settings.history_limit && settings.history_limit > 0) ? settings.history_limit : 20
                while (historyModel.count > maxHist) {
                    historyModel.remove(historyModel.count - 1)
                }
            }
            break
        case "history_cleared":
            historyModel.clear()
            break
        case "cancelled":
            resetLiveDisplay()
            break
        case "error":
            lastError = msg.message || "Daemon error"
            break
        }
    }

    // Lazily loaded floating OSD HUD pill — zero memory/CPU when disabled or idle.
    Loader {
        active: !!root.cfg.showHud && (root.dictationState === "listening" || root.dictationState === "finalizing")
        sourceComponent: Component {
            HudOverlay {
                applet: root
            }
        }
    }

    WebSocket {
        id: ws
        url: root.cfg.wsUrl || "ws://127.0.0.1:47153"
        active: true

        onStatusChanged: {
            if (ws.status === WebSocket.Open) {
                root.wsAuthenticated = false
                root.lastError = ""
                reconnectTimer.stop()
                reconnectTimer.interval = 2500
                root.requestWsToken()
            } else if (ws.status === WebSocket.Closed || ws.status === WebSocket.Error) {
                root.connected = false
                root.wsAuthenticated = false
                root.dictationState = "offline"
                root.downloadingCode = ""
                root.enrollingVoice = false
                root.aiCleaningId = -1
                root.aiCleanPendingAck = false
                root.lastBookmarkText = ""
                root.resetLiveDisplay()
                if (!reconnectTimer.running) {
                    reconnectTimer.start()
                }
            }
        }

        onTextMessageReceived: function(message) {
            root.handleMessage(message)
        }
    }

    Timer {
        id: bookmarkToastTimer
        interval: 3500
        onTriggered: root.lastBookmarkText = ""
    }

    Timer {
        id: aiStatusTimer
        interval: 4000
        onTriggered: root.aiStatusMessage = ""
    }

    Timer {
        id: reconnectTimer
        interval: 2500
        repeat: true
        onTriggered: {
            if (!root.connected) {
                ws.active = false
                ws.active = true
                interval = 2500
            } else {
                stop()
            }
        }
    }

    Plasmoid.status: dictationState === "listening" || dictationState === "finalizing"
        ? PlasmaCore.Types.ActiveStatus
        : PlasmaCore.Types.PassiveStatus

    Plasmoid.icon: dictationState === "listening"
        ? "microphone-sensitivity-high-symbolic"
        : "audio-input-microphone-symbolic"

    toolTipMainText: {
        if (!connected) return i18n("Tiny Dictate — Offline")
        if (dictationState === "listening") return i18n("Tiny Dictate — Listening…")
        if (dictationState === "finalizing") return i18n("Tiny Dictate — Finalizing…")
        return i18n("Tiny Dictate")
    }

    toolTipSubText: {
        if (!connected) return i18n("Click to open and start daemon")
        const modeLabel = languageMode === "auto"
            ? "Auto-detect (" + activeLanguages.map(l => l.toUpperCase()).join(" + ") + ")"
            : languageMode.toUpperCase()
        const actionHint = cfg.clickToggles
            ? i18n("Click: toggle dictation · Middle-click: cycle language")
            : i18n("Click: open panel · Middle-click: cycle language")
        return modeLabel + "\n" + actionHint
    }

    compactRepresentation: CompactRepresentation {
        applet: root
    }

    fullRepresentation: FullRepresentation {
        applet: root
    }
}
