package com.tinydictate.meeting

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileOutputStream
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

data class DownloadState(
    val active: Boolean = false,
    val label: String = "",
    val percent: Int = 0,
)

data class EnrollState(
    val active: Boolean = false,
    val name: String = "",
    val progressSecs: Float = 0f,
)

data class RollCallSpeaker(
    val name: String,
    val savePermanently: Boolean = false,
)

data class RollCallState(
    val active: Boolean = false,
    val currentIndex: Int = 0,
    val total: Int = 0,
    val currentName: String = "",
    val progressSecs: Float = 0f,
)

class MeetingViewModel(application: Application) : AndroidViewModel(application) {
    private val engine: NativeEngine = MeetingService.ensureEngine(application)

    private val _snapshot = MutableStateFlow(engine.getSnapshot())
    val snapshot: StateFlow<MeetingSnapshot> = _snapshot.asStateFlow()

    private val _download = MutableStateFlow(DownloadState())
    val download: StateFlow<DownloadState> = _download.asStateFlow()

    private val _enroll = MutableStateFlow(EnrollState())
    val enroll: StateFlow<EnrollState> = _enroll.asStateFlow()

    private val _rollCall = MutableStateFlow(RollCallState())
    val rollCall: StateFlow<RollCallState> = _rollCall.asStateFlow()

    private val _statusBanner = MutableStateFlow<String?>(null)
    val statusBanner: StateFlow<String?> = _statusBanner.asStateFlow()

    private val _errorBanner = MutableStateFlow<String?>(null)
    val errorBanner: StateFlow<String?> = _errorBanner.asStateFlow()

    private val uiVisible = MutableStateFlow(true)
    @Volatile
    private var lastDismissedEngineError: String? = null
    private var rollCallJob: Job? = null

    init {
        // Poll ONLY while the UI is foregrounded; while listening/finalizing use the compact
        // `getLiveState()` payload instead of serializing full history/catalog/voices.
        viewModelScope.launch {
            var lastState = _snapshot.value.state
            while (isActive) {
                if (!uiVisible.value) {
                    uiVisible.first { it }
                    val refreshed = withContext(Dispatchers.Default) { engine.getSnapshot() }
                    _snapshot.value = refreshed
                    lastState = refreshed.state
                    surfaceErrors(refreshed.lastError)
                }

                val live = withContext(Dispatchers.Default) { engine.getLiveState() }
                val cur = _snapshot.value
                val transitionedToIdle = lastState != "idle" && live.state == "idle"
                val modelsChanged = live.modelsReady != cur.modelsReady || live.modelsLoading != cur.modelsLoading
                lastState = live.state

                if (transitionedToIdle || modelsChanged) {
                    val full = withContext(Dispatchers.Default) { engine.getSnapshot() }
                    _snapshot.value = full
                    surfaceErrors(full.lastError)
                } else {
                    _snapshot.value = cur.copy(
                        state = live.state,
                        modelsReady = live.modelsReady,
                        modelsLoading = live.modelsLoading,
                        detectedLang = live.detectedLang,
                        detectedConfidence = live.detectedConfidence,
                        audioLevel = live.audioLevel,
                        elapsedSecs = live.elapsedSecs,
                        committedText = live.committedText,
                        provisionalText = live.provisionalText,
                        lastBookmark = live.lastBookmark,
                        lastError = live.lastError,
                    )
                    surfaceErrors(live.lastError)
                }

                delay(
                    when {
                        live.state == "listening" || live.state == "finalizing" -> 150L
                        live.modelsLoading -> 250L
                        else -> 1000L
                    }
                )
            }
        }
    }

    private fun surfaceErrors(engineErr: String?) {
        val svcErr = MeetingService.lastServiceError
        if (svcErr != null && _errorBanner.value != svcErr) {
            _errorBanner.value = svcErr
        } else if (engineErr != null && engineErr != lastDismissedEngineError && _errorBanner.value == null) {
            _errorBanner.value = engineErr
        }
    }

    fun setUiVisible(visible: Boolean) {
        uiVisible.value = visible
    }

    fun clearBanners() {
        _statusBanner.value = null
        _errorBanner.value = null
        lastDismissedEngineError = _snapshot.value.lastError
        MeetingService.clearServiceError()
    }

    fun showHint(message: String) {
        _statusBanner.value = message
    }

    fun startMeeting() {
        val ctx = getApplication<Application>()
        val intent = Intent(ctx, MeetingService::class.java).apply {
            action = MeetingService.ACTION_START
        }
        ContextCompat.startForegroundService(ctx, intent)
    }

    fun stopMeeting() {
        val ctx = getApplication<Application>()
        ctx.startService(Intent(ctx, MeetingService::class.java).apply {
            action = MeetingService.ACTION_STOP
        })
    }

    fun cancelMeeting() {
        val ctx = getApplication<Application>()
        ctx.startService(Intent(ctx, MeetingService::class.java).apply {
            action = MeetingService.ACTION_CANCEL
        })
    }

    fun addBookmark(note: String) {
        viewModelScope.launch(Dispatchers.IO) {
            engine.addBookmark(note).fold(
                onSuccess = { _statusBanner.value = it },
                onFailure = { _errorBanner.value = it.message },
            )
            val live = engine.getLiveState()
            _snapshot.value = _snapshot.value.copy(
                committedText = live.committedText,
                provisionalText = live.provisionalText,
                lastBookmark = live.lastBookmark,
                lastError = live.lastError,
            )
        }
    }

    fun setLanguageMode(mode: String) {
        viewModelScope.launch(Dispatchers.IO) {
            engine.setLanguageMode(mode).onFailure { _errorBanner.value = it.message }
            _snapshot.value = engine.getSnapshot()
        }
    }

    fun setDiarization(enabled: Boolean, threshold: Float = -1f) {
        viewModelScope.launch(Dispatchers.IO) {
            if (enabled && !ensureSpeakerModelDownloaded()) {
                return@launch
            }
            engine.setDiarization(enabled, threshold).onFailure { _errorBanner.value = it.message }
            _snapshot.value = engine.getSnapshot()
        }
    }

    private data class PendingDownload(
        val filename: String,
        val url: String,
        val gzipped: Boolean,
        val sha256: String?,
    )

    private suspend fun ensureSpeakerModelDownloaded(): Boolean {
        val snap = engine.getSnapshot()
        if (snap.speakerModelDownloaded) return true
        val spec = snap.coreFiles.firstOrNull { it.kind == "speaker" } ?: return false
        _download.value = DownloadState(true, spec.filename, 0)
        val dlRes = ModelDownloader.downloadFile(
            modelsDir = engine.modelsDir,
            filename = spec.filename,
            url = spec.url,
            gzipped = spec.gzipped,
            expectedSha256 = spec.sha256,
        ) { label, pct ->
            _download.value = DownloadState(true, label, pct)
        }
        _download.value = DownloadState()
        if (dlRes.isFailure) {
            _errorBanner.value = dlRes.exceptionOrNull()?.message
            return false
        }
        return true
    }

    fun downloadStarterModels() {
        if (_download.value.active) return
        viewModelScope.launch(Dispatchers.IO) {
            val snap = engine.getSnapshot()
            val filesToGet = mutableListOf<PendingDownload>()
            for (core in snap.coreFiles) {
                if ((core.kind == "vad" || core.kind == "lid") && !core.downloaded) {
                    filesToGet.add(PendingDownload(core.filename, core.url, core.gzipped, core.sha256))
                }
            }
            val seenPacks = HashSet<String>()
            for (entry in snap.catalog) {
                if (entry.active && !entry.downloaded && seenPacks.add(entry.pack)) {
                    val packUrl = entry.url?.trim()?.takeIf { it.isNotEmpty() }
                    if (packUrl == null) {
                        _download.value = DownloadState()
                        _errorBanner.value = "Missing download URL for ${entry.pack}"
                        return@launch
                    }
                    filesToGet.add(
                        PendingDownload(
                            filename = entry.pack,
                            url = packUrl,
                            gzipped = true,
                            sha256 = entry.sha256,
                        )
                    )
                }
            }
            for (item in filesToGet) {
                _download.value = DownloadState(true, item.filename, 0)
                val res = ModelDownloader.downloadFile(
                    modelsDir = engine.modelsDir,
                    filename = item.filename,
                    url = item.url,
                    gzipped = item.gzipped,
                    expectedSha256 = item.sha256,
                ) { lbl, pct ->
                    _download.value = DownloadState(true, lbl, pct)
                }
                if (res.isFailure) {
                    _download.value = DownloadState()
                    _errorBanner.value = res.exceptionOrNull()?.message
                    return@launch
                }
            }
            _download.value = DownloadState()
            engine.reloadModels().fold(
                onSuccess = { _statusBanner.value = "Models ready for offline meetings!" },
                onFailure = { _errorBanner.value = it.message },
            )
            _snapshot.value = engine.getSnapshot()
        }
    }

    fun toggleLanguageActive(entry: CatalogEntry) {
        if (_download.value.active) return
        viewModelScope.launch(Dispatchers.IO) {
            val current = engine.getSnapshot().activeLanguages.toMutableList()
            if (entry.active) {
                if (current.size <= 1) return@launch
                current.removeAll { it.equals(entry.code, ignoreCase = true) }
            } else {
                if (!entry.downloaded) {
                    _download.value = DownloadState(true, entry.pack, 0)
                    val dl = ModelDownloader.downloadLanguagePack(
                        modelsDir = engine.modelsDir,
                        packFilename = entry.pack,
                        url = entry.url,
                        expectedSha256 = entry.sha256,
                    ) { l, p ->
                        _download.value = DownloadState(true, l, p)
                    }
                    _download.value = DownloadState()
                    if (dl.isFailure) {
                        _errorBanner.value = dl.exceptionOrNull()?.message
                        return@launch
                    }
                }
                current.add(entry.code)
            }
            engine.setActiveLanguages(current).onFailure { _errorBanner.value = it.message }
            _snapshot.value = engine.getSnapshot()
        }
    }

    fun enrollVoice5s(name: String) {
        val trimmed = name.trim()
        if (trimmed.isEmpty() || _enroll.value.active || _rollCall.value.active) return
        viewModelScope.launch(Dispatchers.IO) {
            if (!ensureSpeakerModelDownloaded()) return@launch
            _enroll.value = EnrollState(true, trimmed, 0f)
            val pcmRes = MeetingService.recordVoiceSample5s { secs ->
                _enroll.value = EnrollState(true, trimmed, secs)
            }
            _enroll.value = EnrollState()
            pcmRes.fold(
                onSuccess = { pcm ->
                    engine.enrollVoiceScoped(trimmed, pcm, temporary = false).fold(
                        onSuccess = { _statusBanner.value = "Saved voiceprint for $trimmed" },
                        onFailure = { _errorBanner.value = it.message },
                    )
                },
                onFailure = { _errorBanner.value = it.message },
            )
            _snapshot.value = engine.getSnapshot()
        }
    }

    /**
     * Guided Pre-Meeting Roll Call: records a 5-second intro for each listed speaker in order
     * (either permanent or meeting-only temporary voiceprint), enables speaker diarization,
     * and automatically starts the Live Meeting once all speakers finish.
     */
    fun runRollCallAndStartMeeting(speakers: List<RollCallSpeaker>) {
        val cleaned = speakers.mapNotNull { spk ->
            val n = spk.name.trim()
            if (n.isEmpty()) null else spk.copy(name = n)
        }
        if (cleaned.isEmpty() || _rollCall.value.active || _enroll.value.active) return

        rollCallJob?.cancel()
        rollCallJob = viewModelScope.launch(Dispatchers.IO) {
            try {
                if (!ensureSpeakerModelDownloaded()) return@launch
                if (!engine.getSnapshot().diarizationEnabled) {
                    val enRes = engine.setDiarization(true, -1f)
                    if (enRes.isFailure) {
                        _errorBanner.value = enRes.exceptionOrNull()?.message
                        return@launch
                    }
                }
                engine.clearTempVoices()

                for ((idx, spk) in cleaned.withIndex()) {
                    if (!isActive) return@launch
                    _rollCall.value = RollCallState(
                        active = true,
                        currentIndex = idx,
                        total = cleaned.size,
                        currentName = spk.name,
                        progressSecs = 0f,
                    )
                    val pcmRes = MeetingService.recordVoiceSample5s { secs ->
                        _rollCall.value = RollCallState(
                            active = true,
                            currentIndex = idx,
                            total = cleaned.size,
                            currentName = spk.name,
                            progressSecs = secs,
                        )
                    }
                    if (!isActive) return@launch
                    val pcm = pcmRes.getOrElse { err ->
                        _errorBanner.value = "Roll call failed for ${spk.name}: ${err.message}"
                        engine.clearTempVoices()
                        return@launch
                    }
                    val res = engine.enrollVoiceScoped(spk.name, pcm, temporary = !spk.savePermanently)
                    if (res.isFailure) {
                        _errorBanner.value = "Voiceprint failed for ${spk.name}: ${res.exceptionOrNull()?.message}"
                        engine.clearTempVoices()
                        return@launch
                    }
                }

                _snapshot.value = engine.getSnapshot()
                _statusBanner.value = "Roll call complete (${cleaned.size} speakers) — recording started!"
                withContext(Dispatchers.Main) {
                    startMeeting()
                }
            } finally {
                _rollCall.value = RollCallState()
            }
        }
    }

    fun cancelRollCall() {
        rollCallJob?.cancel()
        rollCallJob = null
        _rollCall.value = RollCallState()
        viewModelScope.launch(Dispatchers.IO) {
            engine.clearTempVoices()
        }
    }

    fun deleteVoice(name: String) {
        viewModelScope.launch(Dispatchers.IO) {
            engine.deleteVoice(name).onFailure { _errorBanner.value = it.message }
            _snapshot.value = engine.getSnapshot()
        }
    }

    fun renameSpeaker(meetingId: Long, from: String, to: String, learnVoice: Boolean) {
        viewModelScope.launch(Dispatchers.IO) {
            engine.renameSpeaker(meetingId, from, to, learnVoice).fold(
                onSuccess = {
                    _statusBanner.value = if (learnVoice) {
                        "Renamed $from → $to & updated voiceprint"
                    } else {
                        "Renamed $from → $to"
                    }
                },
                onFailure = { _errorBanner.value = it.message },
            )
            _snapshot.value = engine.getSnapshot()
        }
    }

    fun copyAiPrompt(meetingId: Long) {
        viewModelScope.launch(Dispatchers.IO) {
            engine.buildAiPrompt(meetingId).fold(
                onSuccess = { prompt ->
                    withContext(Dispatchers.Main) {
                        copyTextToClipboard("AI Cleanup Prompt", prompt)
                    }
                    _statusBanner.value = "AI cleanup prompt copied to clipboard"
                },
                onFailure = { _errorBanner.value = it.message },
            )
        }
    }

    fun copyRawTranscript(text: String) {
        copyTextToClipboard("Meeting Transcript", text)
        _statusBanner.value = "Transcript copied"
    }

    fun shareMeetingMarkdown(entry: HistoryEntry) {
        val ctx = getApplication<Application>()
        val file = entry.archiveFile?.let { File(it) }?.takeIf { it.exists() }
        val shareIntent = if (file != null) {
            val uri = FileProvider.getUriForFile(ctx, "${ctx.packageName}.fileprovider", file)
            Intent(Intent.ACTION_SEND).apply {
                type = "text/markdown"
                putExtra(Intent.EXTRA_STREAM, uri)
                putExtra(Intent.EXTRA_SUBJECT, file.nameWithoutExtension)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
        } else {
            Intent(Intent.ACTION_SEND).apply {
                type = "text/plain"
                putExtra(Intent.EXTRA_TEXT, entry.text)
            }
        }
        val chooser = Intent.createChooser(shareIntent, "Share Meeting Notes").apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        ctx.startActivity(chooser)
    }

    fun setVocabulary(phrases: List<String>) {
        viewModelScope.launch(Dispatchers.IO) {
            engine.setVocabulary(phrases).onFailure { _errorBanner.value = it.message }
            _snapshot.value = engine.getSnapshot()
        }
    }

    fun setAiPrompt(template: String) {
        viewModelScope.launch(Dispatchers.IO) {
            engine.setAiPrompt(template).fold(
                onSuccess = { _statusBanner.value = "Saved AI prompt template" },
                onFailure = { _errorBanner.value = it.message },
            )
            _snapshot.value = engine.getSnapshot()
        }
    }

    fun deleteMeeting(id: Long) {
        viewModelScope.launch(Dispatchers.IO) {
            engine.deleteMeeting(id, deleteFile = true).onFailure { _errorBanner.value = it.message }
            _snapshot.value = engine.getSnapshot()
        }
    }

    /** Creates a private temp image file in `cacheDir/camera_captures/` for `TakePicture`. */
    fun createTempCameraFile(): Pair<File, Uri> {
        val ctx = getApplication<Application>()
        val dir = File(ctx.cacheDir, "camera_captures").apply { mkdirs() }
        val file = File(dir, "capture_${System.currentTimeMillis()}.jpg")
        val uri = FileProvider.getUriForFile(ctx, "${ctx.packageName}.fileprovider", file)
        return file to uri
    }

    /** Attaches a freshly captured camera photo (immediately deletes the temporary capture file). */
    fun attachCameraFile(entryId: Long?, tempFile: File, timestampSecs: Float) {
        viewModelScope.launch(Dispatchers.IO) {
            try {
                if (!tempFile.exists() || tempFile.length() == 0L) return@launch
                engine.attachImage(
                    entryId = entryId,
                    sourcePath = tempFile.absolutePath,
                    title = "Photo [${formatMmSsCompact(timestampSecs)}]",
                    comment = null,
                    timestampSecs = timestampSecs,
                ).fold(
                    onSuccess = { _statusBanner.value = "Attached photo (${it.title})" },
                    onFailure = { _errorBanner.value = "Attach photo failed: ${it.message}" },
                )
            } finally {
                tempFile.delete()
            }
            _snapshot.value = engine.getSnapshot()
        }
    }

    /** Attaches one or more images picked from the Android gallery without mutating originals. */
    fun attachGalleryUris(entryId: Long?, uris: List<Uri>, timestampSecs: Float) {
        if (uris.isEmpty()) return
        viewModelScope.launch(Dispatchers.IO) {
            val ctx = getApplication<Application>()
            val tmpDir = File(ctx.cacheDir, "camera_captures").apply { mkdirs() }
            var added = 0
            for ((idx, uri) in uris.withIndex()) {
                val tmp = File(tmpDir, "gallery_${System.currentTimeMillis()}_$idx.bin")
                try {
                    ctx.contentResolver.openInputStream(uri)?.use { input ->
                        FileOutputStream(tmp).use { output -> input.copyTo(output) }
                    } ?: continue
                    val res = engine.attachImage(
                        entryId = entryId,
                        sourcePath = tmp.absolutePath,
                        title = null,
                        comment = null,
                        timestampSecs = timestampSecs,
                    )
                    if (res.isSuccess) {
                        added += 1
                    } else {
                        _errorBanner.value = res.exceptionOrNull()?.message
                    }
                } finally {
                    tmp.delete()
                }
            }
            if (added > 0) {
                _statusBanner.value = "Attached $added image(s) to meeting"
            }
            _snapshot.value = engine.getSnapshot()
        }
    }

    fun removeAttachment(entryId: Long?, attachmentId: String) {
        viewModelScope.launch(Dispatchers.IO) {
            engine.removeAttachment(entryId, attachmentId).fold(
                onSuccess = { _statusBanner.value = "Removed archived attachment" },
                onFailure = { _errorBanner.value = it.message },
            )
            _snapshot.value = engine.getSnapshot()
        }
    }

    /**
     * Packages a meeting's Markdown transcript plus its `<stem>_attachments/` folder into a
     * portable `.zip` bundle and shares it via Android's Share sheet so the user can transfer
     * it securely to their desktop (`tiny-dictate import-bundle <file.zip>`) for local Qwen3-VL
     * and LLM summary generation without exposing any network server or API keys.
     */
    fun exportMeetingBundle(entry: HistoryEntry) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val ctx = getApplication<Application>()
                val mdFile = entry.archiveFile?.let { File(it) }?.takeIf { it.exists() }
                    ?: throw IllegalStateException("Meeting archive file not found on device")
                val outDir = File(ctx.cacheDir, "bundle_exports").apply { mkdirs() }
                // Clean stale export bundles so cache stays small.
                outDir.listFiles()?.forEach { old ->
                    if (System.currentTimeMillis() - old.lastModified() > 3600_000L) old.delete()
                }
                val zipFile = File(outDir, "${mdFile.nameWithoutExtension}_bundle.zip")
                ZipOutputStream(FileOutputStream(zipFile)).use { zos ->
                    zos.putNextEntry(ZipEntry(mdFile.name))
                    mdFile.inputStream().use { it.copyTo(zos) }
                    zos.closeEntry()

                    val attDir = entry.attachmentsDir?.let { File(it) }
                        ?: File(mdFile.parentFile, "${mdFile.nameWithoutExtension}_attachments")
                    if (attDir.isDirectory) {
                        val dirName = attDir.name
                        attDir.listFiles()?.sortedBy { it.name }?.forEach { f ->
                            if (f.isFile && !f.name.startsWith(".")) {
                                zos.putNextEntry(ZipEntry("$dirName/${f.name}"))
                                f.inputStream().use { it.copyTo(zos) }
                                zos.closeEntry()
                            }
                        }
                    }
                }
                zipFile
            }.fold(
                onSuccess = { zipFile ->
                    withContext(Dispatchers.Main) {
                        val ctx = getApplication<Application>()
                        val uri = FileProvider.getUriForFile(ctx, "${ctx.packageName}.fileprovider", zipFile)
                        val shareIntent = Intent(Intent.ACTION_SEND).apply {
                            type = "application/zip"
                            putExtra(Intent.EXTRA_STREAM, uri)
                            putExtra(Intent.EXTRA_SUBJECT, zipFile.nameWithoutExtension)
                            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                        }
                        val chooser = Intent.createChooser(shareIntent, "Export Meeting Bundle (.zip)").apply {
                            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        }
                        ctx.startActivity(chooser)
                    }
                    _statusBanner.value = "Exported portable bundle (${zipFile.name})"
                },
                onFailure = { _errorBanner.value = "Bundle export failed: ${it.message}" },
            )
        }
    }

    private fun formatMmSsCompact(secs: Float): String {
        val total = secs.toInt().coerceAtLeast(0)
        return "%02d:%02d".format(total / 60, total % 60)
    }

    fun exportVoicesToUri(uri: Uri) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val ctx = getApplication<Application>()
                val voicesFile = File(ctx.filesDir, "data/voices.json")
                if (!voicesFile.exists()) {
                    throw IllegalStateException("No enrolled voiceprints to export yet")
                }
                ctx.contentResolver.openOutputStream(uri)?.use { out ->
                    voicesFile.inputStream().use { input -> input.copyTo(out) }
                } ?: throw IllegalStateException("Cannot open export destination")
            }.fold(
                onSuccess = { _statusBanner.value = "Exported voiceprints (voices.json)" },
                onFailure = { _errorBanner.value = it.message },
            )
        }
    }

    fun importVoicesFromUri(uri: Uri) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val ctx = getApplication<Application>()
                val raw = ctx.contentResolver.openInputStream(uri)?.use { it.readBytes() }
                    ?: throw IllegalStateException("Cannot read selected file")
                val text = raw.toString(Charsets.UTF_8)
                // Validate and atomically save in Rust so schemas (`embeddings` & legacy `embedding`) never drift.
                engine.importVoicesJson(text).getOrThrow()
            }.fold(
                onSuccess = { list ->
                    _statusBanner.value = "Imported ${list.size} voiceprint(s) from voices.json!"
                },
                onFailure = { _errorBanner.value = "Import failed: ${it.message}" },
            )
            _snapshot.value = engine.getSnapshot()
        }
    }

    private fun copyTextToClipboard(label: String, text: String) {
        val cm = getApplication<Application>().getSystemService(ClipboardManager::class.java)
        cm.setPrimaryClip(ClipData.newPlainText(label, text))
    }
}
