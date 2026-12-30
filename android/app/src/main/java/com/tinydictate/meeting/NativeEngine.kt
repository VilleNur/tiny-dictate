package com.tinydictate.meeting

import org.json.JSONArray
import org.json.JSONObject
import java.io.File

data class VoiceProfileInfo(
    val name: String,
    val samplesCount: Int,
    val prototypesCount: Int = 1,
)

data class CatalogEntry(
    val code: String,
    val name: String,
    val nativeName: String,
    val pack: String,
    val downloaded: Boolean,
    val active: Boolean,
    val url: String? = null,
    val sha256: String? = null,
)

data class ModelFileSpec(
    val filename: String,
    val url: String,
    val gzipped: Boolean,
    val downloaded: Boolean,
    val kind: String,
    val sha256: String? = null,
)

data class AttachmentInfo(
    val id: String,
    val timestampSecs: Float,
    val filename: String,
    val relativePath: String,
    val title: String,
    val comment: String = "",
    val includeInAi: Boolean = true,
)

data class HistoryEntry(
    val id: Long,
    val timestampMs: Long,
    val lang: String,
    val confidence: Float?,
    val text: String,
    val durationSecs: Float,
    val decodeMs: Long,
    val starred: Boolean,
    val archiveFile: String?,
    val learnableSpeakers: Set<String> = emptySet(),
    val attachmentsDir: String? = null,
    val attachments: List<AttachmentInfo> = emptyList(),
)

/** Compact live state polled while recording (no history, catalog, or voiceprint payloads). */
data class LiveMeetingState(
    val state: String = "idle",
    val modelsReady: Boolean = false,
    val modelsLoading: Boolean = false,
    val detectedLang: String = "",
    val detectedConfidence: Float = 0f,
    val audioLevel: Float = 0f,
    val elapsedSecs: Float = 0f,
    val committedText: String = "",
    val provisionalText: String = "",
    val lastBookmark: String = "",
    val lastError: String? = null,
)

data class MeetingSnapshot(
    val state: String = "idle", // "idle" | "listening" | "finalizing"
    val modelsReady: Boolean = false,
    val modelsLoading: Boolean = false,
    val languageMode: String = "auto",
    val activeLanguages: List<String> = listOf("fi", "en"),
    val loadedLanguages: List<String> = emptyList(),
    val lidEnabled: Boolean = false,
    val detectedLang: String = "",
    val detectedConfidence: Float = 0f,
    val audioLevel: Float = 0f,
    val elapsedSecs: Float = 0f,
    val committedText: String = "",
    val provisionalText: String = "",
    val lastBookmark: String = "",
    val diarizationEnabled: Boolean = false,
    val speakerThreshold: Float = 0.48f,
    val speakerModelDownloaded: Boolean = false,
    val speakerModelLoaded: Boolean = false,
    val voices: List<VoiceProfileInfo> = emptyList(),
    val contextPhrases: List<String> = emptyList(),
    val aiPromptTemplate: String = "",
    val catalog: List<CatalogEntry> = emptyList(),
    val coreFiles: List<ModelFileSpec> = emptyList(),
    val history: List<HistoryEntry> = emptyList(),
    val liveAttachments: List<AttachmentInfo> = emptyList(),
    val liveAttachmentsDir: String? = null,
    val lastError: String? = null,
)

/**
 * Thin Kotlin JNI bridge to `crates/tiny-dictate-android` (`libtiny_dictate_android.so` via `libtd_jni.so`).
 * All strings cross JNI as standard UTF-8 `ByteArray`s so 4-byte Unicode (emoji) is preserved losslessly.
 */
class NativeEngine(
    dataDir: File,
    val modelsDir: File,
) {
    private var handle: Long = 0L

    init {
        dataDir.mkdirs()
        modelsDir.mkdirs()
        handle = nativeNew(
            dataDir.absolutePath.toByteArray(Charsets.UTF_8),
            modelsDir.absolutePath.toByteArray(Charsets.UTF_8),
        )
        require(handle != 0L) { "Failed to initialize tiny-dictate Rust engine" }
    }

    fun getSnapshot(): MeetingSnapshot {
        val obj = unwrapOk(decodeUtf8(nativeGetSnapshot(handle)))?.optJSONObject("ok")
            ?: return MeetingSnapshot()
        return parseSnapshot(obj)
    }

    fun getLiveState(): LiveMeetingState {
        val obj = unwrapOk(decodeUtf8(nativeGetLiveState(handle)))?.optJSONObject("ok")
            ?: return LiveMeetingState()
        return LiveMeetingState(
            state = obj.optString("state", "idle"),
            modelsReady = obj.optBoolean("models_ready", false),
            modelsLoading = obj.optBoolean("models_loading", false),
            detectedLang = obj.optString("detected_lang", ""),
            detectedConfidence = obj.optDouble("detected_confidence", 0.0).toFloat(),
            audioLevel = obj.optDouble("audio_level", 0.0).toFloat(),
            elapsedSecs = obj.optDouble("elapsed_secs", 0.0).toFloat(),
            committedText = obj.optString("committed_text", ""),
            provisionalText = obj.optString("provisional_text", ""),
            lastBookmark = obj.optString("last_bookmark", ""),
            lastError = if (obj.isNull("last_error")) null else obj.optString("last_error"),
        )
    }

    fun reloadModels(): Result<Unit> = runUnit(nativeReloadModels(handle))

    fun startMeeting(langOverride: String? = null): Result<Unit> =
        runUnit(nativeStartMeeting(handle, langOverride?.toByteArray(Charsets.UTF_8)))

    fun pushPcm(samples: ShortArray, length: Int) {
        if (handle != 0L && length > 0) {
            nativePushPcm(handle, samples, length)
        }
    }

    fun addBookmark(note: String): Result<String> =
        runString(nativeAddBookmark(handle, note.toByteArray(Charsets.UTF_8)))

    fun stopMeeting(): Result<HistoryEntry?> {
        val raw = decodeUtf8(nativeStopMeeting(handle))
        val root = JSONObject(raw)
        if (root.has("error")) return Result.failure(IllegalStateException(root.getString("error")))
        val ok = root.optJSONObject("ok")
        return Result.success(ok?.let(::parseHistoryEntry))
    }

    fun cancelMeeting(): Result<Unit> = runUnit(nativeCancelMeeting(handle))

    fun setLanguageMode(mode: String): Result<Unit> =
        runUnit(nativeSetLanguageMode(handle, mode.toByteArray(Charsets.UTF_8)))

    fun setActiveLanguages(langs: List<String>): Result<Unit> {
        val arr = JSONArray(langs)
        return runUnit(nativeSetActiveLanguages(handle, arr.toString().toByteArray(Charsets.UTF_8)))
    }

    fun setDiarization(enabled: Boolean, threshold: Float = -1f): Result<Unit> =
        runUnit(nativeSetDiarization(handle, enabled, threshold))

    fun setVocabulary(phrases: List<String>): Result<Unit> {
        val arr = JSONArray(phrases)
        return runUnit(nativeSetVocabulary(handle, arr.toString().toByteArray(Charsets.UTF_8)))
    }

    fun setAiPrompt(template: String): Result<Unit> =
        runUnit(nativeSetAiPrompt(handle, template.toByteArray(Charsets.UTF_8)))

    fun enrollVoice(name: String, pcm: ShortArray): Result<List<VoiceProfileInfo>> =
        enrollVoiceScoped(name, pcm, temporary = false)

    fun enrollVoiceScoped(
        name: String,
        pcm: ShortArray,
        temporary: Boolean,
    ): Result<List<VoiceProfileInfo>> {
        val raw = decodeUtf8(
            nativeEnrollVoiceScoped(handle, name.toByteArray(Charsets.UTF_8), pcm, pcm.size, temporary)
        )
        val root = JSONObject(raw)
        if (root.has("error")) return Result.failure(IllegalStateException(root.getString("error")))
        val arr = root.optJSONArray("ok") ?: JSONArray()
        return Result.success(parseVoices(arr))
    }

    fun clearTempVoices(): Result<Unit> = runUnit(nativeClearTempVoices(handle))

    fun importVoicesJson(rawJson: String): Result<List<VoiceProfileInfo>> {
        val raw = decodeUtf8(
            nativeImportVoicesJson(handle, rawJson.toByteArray(Charsets.UTF_8))
        )
        val root = JSONObject(raw)
        if (root.has("error")) return Result.failure(IllegalStateException(root.getString("error")))
        val arr = root.optJSONArray("ok") ?: JSONArray()
        return Result.success(parseVoices(arr))
    }

    fun deleteVoice(name: String): Result<List<VoiceProfileInfo>> {
        val raw = decodeUtf8(nativeDeleteVoice(handle, name.toByteArray(Charsets.UTF_8)))
        val root = JSONObject(raw)
        if (root.has("error")) return Result.failure(IllegalStateException(root.getString("error")))
        val arr = root.optJSONArray("ok") ?: JSONArray()
        return Result.success(parseVoices(arr))
    }

    fun renameSpeaker(id: Long, from: String, to: String, learnVoice: Boolean = false): Result<HistoryEntry> {
        val raw = decodeUtf8(
            nativeRenameSpeaker(
                handle,
                id,
                from.toByteArray(Charsets.UTF_8),
                to.toByteArray(Charsets.UTF_8),
                learnVoice,
            )
        )
        val root = JSONObject(raw)
        if (root.has("error")) return Result.failure(IllegalStateException(root.getString("error")))
        return Result.success(parseHistoryEntry(root.getJSONObject("ok")))
    }

    fun buildAiPrompt(id: Long): Result<String> = runString(nativeBuildAiPrompt(handle, id))

    fun deleteMeeting(id: Long, deleteFile: Boolean = true): Result<Unit> =
        runUnit(nativeDeleteMeeting(handle, id, deleteFile))

    fun attachImage(
        entryId: Long?,
        sourcePath: String,
        title: String? = null,
        comment: String? = null,
        timestampSecs: Float? = null,
    ): Result<AttachmentInfo> {
        val raw = decodeUtf8(
            nativeAttachImage(
                handle,
                entryId ?: -1L,
                sourcePath.toByteArray(Charsets.UTF_8),
                title?.toByteArray(Charsets.UTF_8),
                comment?.toByteArray(Charsets.UTF_8),
                timestampSecs ?: -1f,
            )
        )
        val root = JSONObject(raw)
        if (root.has("error")) return Result.failure(IllegalStateException(root.getString("error")))
        return Result.success(parseAttachment(root.getJSONObject("ok")))
    }

    fun removeAttachment(entryId: Long?, attachmentId: String): Result<Unit> =
        runUnit(nativeRemoveAttachment(handle, entryId ?: -1L, attachmentId.toByteArray(Charsets.UTF_8)))

    fun close() {
        if (handle != 0L) {
            nativeFree(handle)
            handle = 0L
        }
    }

    private fun decodeUtf8(bytes: ByteArray?): String =
        bytes?.toString(Charsets.UTF_8) ?: """{"error":"null native response"}"""

    private fun unwrapOk(raw: String): JSONObject? {
        val root = JSONObject(raw)
        return if (root.has("error")) null else root
    }

    private fun runUnit(rawBytes: ByteArray?): Result<Unit> {
        val root = JSONObject(decodeUtf8(rawBytes))
        return if (root.has("error")) {
            Result.failure(IllegalStateException(root.getString("error")))
        } else {
            Result.success(Unit)
        }
    }

    private fun runString(rawBytes: ByteArray?): Result<String> {
        val root = JSONObject(decodeUtf8(rawBytes))
        return if (root.has("error")) {
            Result.failure(IllegalStateException(root.getString("error")))
        } else {
            Result.success(root.optString("ok", ""))
        }
    }

    private fun parseSnapshot(obj: JSONObject): MeetingSnapshot = MeetingSnapshot(
        state = obj.optString("state", "idle"),
        modelsReady = obj.optBoolean("models_ready", false),
        modelsLoading = obj.optBoolean("models_loading", false),
        languageMode = obj.optString("language_mode", "auto"),
        activeLanguages = parseStringList(obj.optJSONArray("active_languages")),
        loadedLanguages = parseStringList(obj.optJSONArray("loaded_languages")),
        lidEnabled = obj.optBoolean("lid_enabled", false),
        detectedLang = obj.optString("detected_lang", ""),
        detectedConfidence = obj.optDouble("detected_confidence", 0.0).toFloat(),
        audioLevel = obj.optDouble("audio_level", 0.0).toFloat(),
        elapsedSecs = obj.optDouble("elapsed_secs", 0.0).toFloat(),
        committedText = obj.optString("committed_text", ""),
        provisionalText = obj.optString("provisional_text", ""),
        lastBookmark = obj.optString("last_bookmark", ""),
        diarizationEnabled = obj.optBoolean("diarization_enabled", false),
        speakerThreshold = obj.optDouble("speaker_threshold", 0.48).toFloat(),
        speakerModelDownloaded = obj.optBoolean("speaker_model_downloaded", false),
        speakerModelLoaded = obj.optBoolean("speaker_model_loaded", false),
        voices = parseVoices(obj.optJSONArray("voices")),
        contextPhrases = parseStringList(obj.optJSONArray("context_phrases")),
        aiPromptTemplate = obj.optString("ai_prompt_template", ""),
        catalog = parseCatalog(obj.optJSONArray("catalog")),
        coreFiles = parseModelSpecs(obj.optJSONArray("core_files")),
        history = parseHistory(obj.optJSONArray("history")),
        liveAttachments = parseAttachments(obj.optJSONArray("live_attachments")),
        liveAttachmentsDir = if (obj.isNull("live_attachments_dir")) null else obj.optString("live_attachments_dir"),
        lastError = if (obj.isNull("last_error")) null else obj.optString("last_error"),
    )

    private fun parseStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return List(arr.length()) { arr.getString(it) }
    }

    private fun parseVoices(arr: JSONArray?): List<VoiceProfileInfo> {
        if (arr == null) return emptyList()
        return List(arr.length()) {
            val o = arr.getJSONObject(it)
            VoiceProfileInfo(
                name = o.getString("name"),
                samplesCount = o.optInt("samples_count", 1),
                prototypesCount = o.optInt("prototypes_count", 1),
            )
        }
    }

    private fun parseCatalog(arr: JSONArray?): List<CatalogEntry> {
        if (arr == null) return emptyList()
        return List(arr.length()) {
            val o = arr.getJSONObject(it)
            CatalogEntry(
                code = o.getString("code"),
                name = o.getString("name"),
                nativeName = o.optString("native", ""),
                pack = o.getString("pack"),
                downloaded = o.optBoolean("downloaded", false),
                active = o.optBoolean("active", false),
                url = if (o.isNull("url")) null else o.optString("url").takeIf { s -> s.isNotEmpty() },
                sha256 = if (o.isNull("sha256")) null else o.optString("sha256").takeIf { s -> s.isNotEmpty() },
            )
        }
    }

    private fun parseModelSpecs(arr: JSONArray?): List<ModelFileSpec> {
        if (arr == null) return emptyList()
        return List(arr.length()) {
            val o = arr.getJSONObject(it)
            ModelFileSpec(
                filename = o.getString("filename"),
                url = o.getString("url"),
                gzipped = o.optBoolean("gzipped", false),
                downloaded = o.optBoolean("downloaded", false),
                kind = o.optString("kind", ""),
                sha256 = if (o.isNull("sha256")) null else o.optString("sha256").takeIf { s -> s.isNotEmpty() },
            )
        }
    }

    private fun parseHistory(arr: JSONArray?): List<HistoryEntry> {
        if (arr == null) return emptyList()
        return List(arr.length()) { parseHistoryEntry(arr.getJSONObject(it)) }
    }

    private fun parseHistoryEntry(o: JSONObject): HistoryEntry {
        val learnableFromArr = o.optJSONArray("learnable_speakers")?.let { arr ->
            buildSet {
                for (i in 0 until arr.length()) add(arr.getString(i))
            }
        }
        val learnable = if (!learnableFromArr.isNullOrEmpty()) {
            learnableFromArr
        } else {
            o.optJSONObject("speaker_embeddings")?.let { mapObj ->
                buildSet {
                    val keys = mapObj.keys()
                    while (keys.hasNext()) add(keys.next())
                }
            } ?: emptySet()
        }
        return HistoryEntry(
            id = o.getLong("id"),
            timestampMs = o.optLong("timestamp_ms", 0L),
            lang = o.optString("lang", ""),
            confidence = if (o.isNull("confidence")) null else o.optDouble("confidence", 0.0).toFloat(),
            text = o.optString("text", ""),
            durationSecs = o.optDouble("duration_secs", 0.0).toFloat(),
            decodeMs = o.optLong("decode_ms", 0L),
            starred = o.optBoolean("starred", false),
            archiveFile = if (o.isNull("archive_file")) null else o.optString("archive_file"),
            learnableSpeakers = learnable,
            attachmentsDir = if (o.isNull("attachments_dir")) null else o.optString("attachments_dir"),
            attachments = parseAttachments(o.optJSONArray("attachments")),
        )
    }

    private fun parseAttachments(arr: JSONArray?): List<AttachmentInfo> {
        if (arr == null) return emptyList()
        return List(arr.length()) { parseAttachment(arr.getJSONObject(it)) }
    }

    private fun parseAttachment(o: JSONObject): AttachmentInfo = AttachmentInfo(
        id = o.optString("id", ""),
        timestampSecs = o.optDouble("timestamp_secs", 0.0).toFloat(),
        filename = o.optString("filename", ""),
        relativePath = o.optString("relative_path", ""),
        title = o.optString("title", ""),
        comment = o.optString("comment", ""),
        includeInAi = o.optBoolean("include_in_ai", true),
    )

    private external fun nativeNew(dataDir: ByteArray, modelsDir: ByteArray): Long
    private external fun nativeFree(handle: Long)
    private external fun nativeGetSnapshot(handle: Long): ByteArray?
    private external fun nativeGetLiveState(handle: Long): ByteArray?
    private external fun nativeReloadModels(handle: Long): ByteArray?
    private external fun nativeStartMeeting(handle: Long, langOverride: ByteArray?): ByteArray?
    private external fun nativePushPcm(handle: Long, pcm: ShortArray, length: Int)
    private external fun nativeAddBookmark(handle: Long, note: ByteArray): ByteArray?
    private external fun nativeStopMeeting(handle: Long): ByteArray?
    private external fun nativeCancelMeeting(handle: Long): ByteArray?
    private external fun nativeSetLanguageMode(handle: Long, mode: ByteArray): ByteArray?
    private external fun nativeSetActiveLanguages(handle: Long, langsJson: ByteArray): ByteArray?
    private external fun nativeSetDiarization(handle: Long, enabled: Boolean, threshold: Float): ByteArray?
    private external fun nativeSetVocabulary(handle: Long, phrasesJson: ByteArray): ByteArray?
    private external fun nativeSetAiPrompt(handle: Long, templateStr: ByteArray): ByteArray?
    private external fun nativeEnrollVoiceScoped(
        handle: Long,
        name: ByteArray,
        pcm: ShortArray,
        length: Int,
        temporary: Boolean,
    ): ByteArray?
    private external fun nativeClearTempVoices(handle: Long): ByteArray?
    private external fun nativeImportVoicesJson(handle: Long, rawJson: ByteArray): ByteArray?
    private external fun nativeDeleteVoice(handle: Long, name: ByteArray): ByteArray?
    private external fun nativeRenameSpeaker(
        handle: Long,
        id: Long,
        from: ByteArray,
        to: ByteArray,
        learnVoice: Boolean,
    ): ByteArray?
    private external fun nativeBuildAiPrompt(handle: Long, id: Long): ByteArray?
    private external fun nativeDeleteMeeting(handle: Long, id: Long, deleteFile: Boolean): ByteArray?
    private external fun nativeAttachImage(
        handle: Long,
        entryId: Long,
        sourcePath: ByteArray,
        title: ByteArray?,
        comment: ByteArray?,
        timestampSecs: Float,
    ): ByteArray?
    private external fun nativeRemoveAttachment(
        handle: Long,
        entryId: Long,
        attachmentId: ByteArray,
    ): ByteArray?

    companion object {
        init {
            System.loadLibrary("tiny_dictate_android")
            System.loadLibrary("td_jni")
        }
    }
}
