package com.tinydictate.meeting

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.BookmarkAdd
import androidx.compose.material.icons.filled.CameraAlt
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.FolderZip
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.RecordVoiceOver
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Share
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.InputChip
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.roundToInt

class MainActivity : ComponentActivity() {
    private val meetingViewModel: MeetingViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            val isDark = androidx.compose.foundation.isSystemInDarkTheme()
            val colorScheme = when {
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
                    if (isDark) dynamicDarkColorScheme(this) else dynamicLightColorScheme(this)
                }
                isDark -> darkColorScheme()
                else -> lightColorScheme()
            }
            MaterialTheme(colorScheme = colorScheme) {
                Surface(modifier = Modifier.fillMaxSize()) {
                    TinyDictateMeetingApp(meetingViewModel)
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TinyDictateMeetingApp(vm: MeetingViewModel) {
    val snap by vm.snapshot.collectAsState()
    val dl by vm.download.collectAsState()
    val enroll by vm.enroll.collectAsState()
    val rollCall by vm.rollCall.collectAsState()
    val statusBanner by vm.statusBanner.collectAsState()
    val errorBanner by vm.errorBanner.collectAsState()
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current

    // Pause UI polling while backgrounded so we consume 0% extra CPU/JNI work when screen is off.
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_START -> vm.setUiVisible(true)
                Lifecycle.Event.ON_STOP -> vm.setUiVisible(false)
                else -> {}
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    var selectedTab by rememberSaveable { mutableIntStateOf(0) }
    var micPermissionDenied by remember { mutableStateOf(false) }
    var pendingAction by remember { mutableStateOf<(() -> Unit)?>(null) }

    // Camera & Gallery launchers recording meeting-relative timestamp BEFORE leaving the app.
    var pendingAttachTarget by remember { mutableStateOf<Triple<Long?, Float, java.io.File?>?>(null) }
    val cameraLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.TakePicture()
    ) { ok ->
        val target = pendingAttachTarget
        pendingAttachTarget = null
        val file = target?.third
        if (ok && file != null) {
            vm.attachCameraFile(target.first, file, target.second)
        } else {
            file?.delete()
        }
    }
    val galleryLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.GetMultipleContents()
    ) { uris ->
        val target = pendingAttachTarget
        pendingAttachTarget = null
        if (uris.isNotEmpty() && target != null) {
            vm.attachGalleryUris(target.first, uris, target.second)
        }
    }

    fun launchCameraAttach(entryId: Long?, timestampSecs: Float) {
        runCatching {
            val (file, uri) = vm.createTempCameraFile()
            pendingAttachTarget = Triple(entryId, timestampSecs, file)
            cameraLauncher.launch(uri)
        }.onFailure { err ->
            pendingAttachTarget = null
            vm.showHint("Camera unavailable: ${err.message}")
        }
    }

    fun launchGalleryAttach(entryId: Long?, timestampSecs: Float) {
        pendingAttachTarget = Triple(entryId, timestampSecs, null)
        galleryLauncher.launch("image/*")
    }

    val permLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { results ->
        val micOk = results[Manifest.permission.RECORD_AUDIO] == true ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
        if (micOk) {
            micPermissionDenied = false
            pendingAction?.invoke()
        } else {
            micPermissionDenied = true
        }
        pendingAction = null
    }

    fun requireMicPermission(onGranted: () -> Unit) {
        val hasMic = ContextCompat.checkSelfPermission(
            context, Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
        if (hasMic) {
            micPermissionDenied = false
            onGranted()
        } else {
            pendingAction = onGranted
            val perms = buildList {
                add(Manifest.permission.RECORD_AUDIO)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    add(Manifest.permission.POST_NOTIFICATIONS)
                }
            }.toTypedArray()
            permLauncher.launch(perms)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Box(
                            modifier = Modifier
                                .size(10.dp)
                                .clip(CircleShape)
                                .background(
                                    when (snap.state) {
                                        "listening" -> MaterialTheme.colorScheme.error
                                        "finalizing" -> MaterialTheme.colorScheme.tertiary
                                        else -> if (snap.modelsReady) MaterialTheme.colorScheme.primary
                                        else MaterialTheme.colorScheme.outline
                                    }
                                )
                        )
                        Spacer(Modifier.width(10.dp))
                        Text(
                            text = when (selectedTab) {
                                0 -> "Live Meeting"
                                1 -> "Meetings"
                                else -> "Settings & Voices"
                            },
                            fontWeight = FontWeight.SemiBold,
                        )
                    }
                },
                actions = {
                    if (snap.detectedLang.isNotEmpty()) {
                        val badge = if (snap.detectedConfidence > 0f) {
                            "${snap.detectedLang.uppercase()} ${(snap.detectedConfidence * 100).roundToInt()}%"
                        } else {
                            snap.detectedLang.uppercase()
                        }
                        Surface(
                            color = MaterialTheme.colorScheme.primaryContainer,
                            shape = RoundedCornerShape(8.dp),
                            modifier = Modifier.padding(end = 12.dp),
                        ) {
                            Text(
                                text = badge,
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onPrimaryContainer,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                            )
                        }
                    }
                },
            )
        },
        bottomBar = {
            NavigationBar {
                NavigationBarItem(
                    selected = selectedTab == 0,
                    onClick = { selectedTab = 0 },
                    icon = { Icon(Icons.Default.Mic, contentDescription = null) },
                    label = { Text("Live") },
                )
                NavigationBarItem(
                    selected = selectedTab == 1,
                    onClick = { selectedTab = 1 },
                    icon = { Icon(Icons.Default.History, contentDescription = null) },
                    label = { Text("Meetings (${snap.history.size})") },
                )
                NavigationBarItem(
                    selected = selectedTab == 2,
                    onClick = { selectedTab = 2 },
                    icon = { Icon(Icons.Default.Settings, contentDescription = null) },
                    label = { Text("Settings") },
                )
            }
        },
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .padding(horizontal = 16.dp),
        ) {
            // Download progress bar
            if (dl.active) {
                Card(
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.secondaryContainer),
                    modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                ) {
                    Column(Modifier.padding(12.dp)) {
                        Text(
                            text = "Downloading ${dl.label}… ${dl.percent}%",
                            style = MaterialTheme.typography.labelMedium,
                        )
                        Spacer(Modifier.height(6.dp))
                        LinearProgressIndicator(
                            progress = { dl.percent / 100f },
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }

            // Microphone permission denial helper with direct link to Android App Settings
            if (micPermissionDenied) {
                Card(
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer),
                    modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                ) {
                    Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            text = "Microphone permission is required to record meetings or enroll voiceprints.",
                            color = MaterialTheme.colorScheme.onErrorContainer,
                            style = MaterialTheme.typography.bodySmall,
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            OutlinedButton(
                                onClick = {
                                    val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                                        data = Uri.fromParts("package", context.packageName, null)
                                    }
                                    context.startActivity(intent)
                                },
                            ) { Text("Open App Settings") }
                            TextButton(onClick = { micPermissionDenied = false }) {
                                Text("Dismiss")
                            }
                        }
                    }
                }
            }

            // Status / Error banners
            errorBanner?.let { err ->
                Card(
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer),
                    modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = err,
                            color = MaterialTheme.colorScheme.onErrorContainer,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(onClick = { vm.clearBanners() }) {
                            Icon(Icons.Default.Close, contentDescription = "Dismiss")
                        }
                    }
                }
            }

            statusBanner?.let { msg ->
                Card(
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer),
                    modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = msg,
                            color = MaterialTheme.colorScheme.onPrimaryContainer,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(onClick = { vm.clearBanners() }) {
                            Icon(Icons.Default.Close, contentDescription = "Dismiss")
                        }
                    }
                }
            }

            when (selectedTab) {
                0 -> LiveMeetingTab(
                    snap = snap,
                    dlActive = dl.active,
                    rollCall = rollCall,
                    onDownloadStarter = { vm.downloadStarterModels() },
                    onStart = { requireMicPermission { vm.startMeeting() } },
                    onStop = { vm.stopMeeting() },
                    onCancel = { vm.cancelMeeting() },
                    onAddBookmark = { vm.addBookmark(it) },
                    onCapturePhoto = { launchCameraAttach(null, snap.elapsedSecs) },
                    onAttachGallery = { launchGalleryAttach(null, snap.elapsedSecs) },
                    onRemoveLiveAttachment = { vm.removeAttachment(null, it) },
                    onSetLangMode = { vm.setLanguageMode(it) },
                    onToggleDiarization = { enable -> vm.setDiarization(enable, snap.speakerThreshold) },
                    onStartRollCall = { speakers ->
                        requireMicPermission { vm.runRollCallAndStartMeeting(speakers) }
                    },
                    onCancelRollCall = { vm.cancelRollCall() },
                    onHint = { vm.showHint(it) },
                )
                1 -> MeetingsHistoryTab(
                    history = snap.history,
                    onRenameSpeaker = { id, from, to, learn -> vm.renameSpeaker(id, from, to, learn) },
                    onCopyAiPrompt = { vm.copyAiPrompt(it) },
                    onCopyText = { vm.copyRawTranscript(it) },
                    onShare = { vm.shareMeetingMarkdown(it) },
                    onExportBundle = { vm.exportMeetingBundle(it) },
                    onCapturePhoto = { entry -> launchCameraAttach(entry.id, entry.durationSecs) },
                    onAttachGallery = { entry -> launchGalleryAttach(entry.id, entry.durationSecs) },
                    onRemoveAttachment = { entryId, attId -> vm.removeAttachment(entryId, attId) },
                    onDelete = { vm.deleteMeeting(it) },
                )
                else -> SettingsTab(
                    snap = snap,
                    enroll = enroll,
                    dlActive = dl.active,
                    onSetDiarization = { en, th -> vm.setDiarization(en, th) },
                    onEnrollVoice = { name -> requireMicPermission { vm.enrollVoice5s(name) } },
                    onDeleteVoice = { vm.deleteVoice(it) },
                    onExportVoices = { vm.exportVoicesToUri(it) },
                    onImportVoices = { vm.importVoicesFromUri(it) },
                    onToggleLanguage = { vm.toggleLanguageActive(it) },
                    onSetVocabulary = { vm.setVocabulary(it) },
                    onSetAiPrompt = { vm.setAiPrompt(it) },
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LiveMeetingTab(
    snap: MeetingSnapshot,
    dlActive: Boolean,
    rollCall: RollCallState,
    onDownloadStarter: () -> Unit,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onCancel: () -> Unit,
    onAddBookmark: (String) -> Unit,
    onCapturePhoto: () -> Unit,
    onAttachGallery: () -> Unit,
    onRemoveLiveAttachment: (String) -> Unit,
    onSetLangMode: (String) -> Unit,
    onToggleDiarization: (Boolean) -> Unit,
    onStartRollCall: (List<RollCallSpeaker>) -> Unit,
    onCancelRollCall: () -> Unit,
    onHint: (String) -> Unit,
) {
    val isListening = snap.state == "listening"
    val isFinalizing = snap.state == "finalizing"
    var bookmarkNote by rememberSaveable { mutableStateOf("") }
    var showRollCallDialog by remember { mutableStateOf(false) }

    // Split committed transcript into paragraphs for smooth multi-hour LazyColumn scrolling.
    val paragraphs = remember(snap.committedText) {
        if (snap.committedText.isEmpty()) emptyList()
        else snap.committedText.split("\n\n").filter { it.isNotEmpty() }
    }
    val listState = rememberLazyListState()
    val totalItems = paragraphs.size + (if (snap.provisionalText.isNotEmpty()) 1 else 0)

    // Auto-scroll ONLY when already at/near the bottom so users can read earlier lines undisturbed.
    LaunchedEffect(totalItems, snap.provisionalText) {
        if (totalItems > 0) {
            val lastVisible = listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
            val nearBottom = totalItems <= 2 || lastVisible >= totalItems - 2
            if (nearBottom) {
                listState.animateScrollToItem(totalItems - 1)
            }
        }
    }

    if (showRollCallDialog) {
        RollCallSetupDialog(
            enrolledVoices = snap.voices.map { it.name },
            onDismiss = { showRollCallDialog = false },
            onStart = { speakers ->
                showRollCallDialog = false
                onStartRollCall(speakers)
            },
        )
    }

    Column(modifier = Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (!snap.modelsReady && snap.modelsLoading) {
            Card(
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        "Loading offline speech models…",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                    )
                    LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                }
            }
        } else if (!snap.modelsReady) {
            Card(
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        "Offline Speech Models Needed",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(
                        "Download TinyASR (${snap.activeLanguages.joinToString(" + ") { it.uppercase() }}, Silero VAD, and tinylid — ~82 MiB total) to run 100% offline on your phone.",
                        style = MaterialTheme.typography.bodySmall,
                    )
                    Button(
                        onClick = onDownloadStarter,
                        enabled = !dlActive,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Default.Download, contentDescription = null)
                        Spacer(Modifier.width(8.dp))
                        Text("Download Starter Models")
                    }
                }
            }
        }

        // Language chips + clear Speaker Diarization status chip
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (snap.activeLanguages.size > 1 && snap.lidEnabled) {
                FilterChip(
                    selected = snap.languageMode.equals("auto", ignoreCase = true),
                    enabled = !isListening && !isFinalizing && !rollCall.active,
                    onClick = { onSetLangMode("auto") },
                    label = { Text("Auto (${snap.activeLanguages.joinToString("+") { it.uppercase() }})") },
                )
            }
            for (lang in snap.activeLanguages) {
                FilterChip(
                    selected = snap.languageMode.equals(lang, ignoreCase = true),
                    enabled = !isListening && !isFinalizing && !rollCall.active,
                    onClick = { onSetLangMode(lang) },
                    label = { Text(lang.uppercase()) },
                )
            }

            // Visible live Speaker Diarization status chip (ON / OFF / Model missing)
            val diarLabel = when {
                snap.diarizationEnabled && snap.speakerModelLoaded -> "Speakers (Diarization): ON"
                !snap.speakerModelDownloaded -> "Speakers (Diarization): Model missing"
                snap.diarizationEnabled -> "Speakers (Diarization): ON (loading)"
                else -> "Speakers (Diarization): OFF"
            }
            FilterChip(
                selected = snap.diarizationEnabled && snap.speakerModelLoaded,
                enabled = !dlActive && !rollCall.active,
                onClick = {
                    if (isListening || isFinalizing) {
                        onHint("Stop recording before toggling speaker diarization.")
                    } else if (!snap.speakerModelDownloaded) {
                        // If model is missing (even if diarization was previously enabled), trigger download + load.
                        onToggleDiarization(true)
                    } else {
                        onToggleDiarization(!snap.diarizationEnabled)
                    }
                },
                leadingIcon = {
                    Icon(
                        Icons.Default.Groups,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                    )
                },
                label = { Text(diarLabel) },
            )
        }

        // Guided Pre-Meeting Roll Call progress card
        if (rollCall.active) {
            Card(
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.tertiaryContainer),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            text = "Roll Call ${rollCall.currentIndex + 1}/${rollCall.total}: ${rollCall.currentName}",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.weight(1f),
                        )
                        TextButton(onClick = onCancelRollCall) { Text("Cancel") }
                    }
                    Text(
                        text = "Have ${rollCall.currentName} speak naturally (${String.format(Locale.US, "%.1f", rollCall.progressSecs)}s / 5.0s)…",
                        style = MaterialTheme.typography.bodySmall,
                    )
                    LinearProgressIndicator(
                        progress = { (rollCall.progressSecs / 5f).coerceIn(0f, 1f) },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }

        // Primary Start / Stop control + optional Roll Call (idle) or Press-and-Hold Discard (recording)
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Button(
                onClick = { if (isListening) onStop() else onStart() },
                enabled = snap.modelsReady && !isFinalizing && !dlActive && !rollCall.active,
                colors = if (isListening) {
                    ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error)
                } else {
                    ButtonDefaults.buttonColors()
                },
                modifier = Modifier.weight(1f).height(54.dp),
            ) {
                Icon(
                    imageVector = if (isListening) Icons.Default.Stop else Icons.Default.Mic,
                    contentDescription = null,
                )
                Spacer(Modifier.width(8.dp))
                Text(
                    text = when {
                        isListening -> "Stop & Save (${formatMmSs(snap.elapsedSecs)})"
                        isFinalizing -> "Saving…"
                        else -> "Start Live Meeting"
                    },
                    fontWeight = FontWeight.SemiBold,
                )
            }
            if (!isListening && !isFinalizing && snap.modelsReady) {
                OutlinedButton(
                    enabled = !dlActive && !rollCall.active,
                    onClick = { showRollCallDialog = true },
                    modifier = Modifier.height(54.dp),
                ) {
                    Icon(Icons.Default.RecordVoiceOver, contentDescription = "Pre-meeting roll call")
                    Spacer(Modifier.width(6.dp))
                    Text("Roll Call")
                }
            }
            if (isListening) {
                HoldToCancelButton(
                    onConfirmedCancel = onCancel,
                    onShortTapHint = { onHint("Hold × for 1.2s to discard this recording.") },
                )
            }
        }

        if (isListening) {
            // Audio level bar
            val scaledLevel = (snap.audioLevel * 5.5f).coerceIn(0f, 1f)
            LinearProgressIndicator(
                progress = { scaledLevel },
                modifier = Modifier.fillMaxWidth().height(6.dp).clip(RoundedCornerShape(3.dp)),
                color = MaterialTheme.colorScheme.error,
            )

            // Live Bookmark bar
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedTextField(
                    value = bookmarkNote,
                    onValueChange = { bookmarkNote = it },
                    placeholder = { Text("Bookmark note (optional)…") },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
                Button(
                    onClick = {
                        onAddBookmark(bookmarkNote)
                        bookmarkNote = ""
                    }
                ) {
                    Icon(Icons.Default.BookmarkAdd, contentDescription = null)
                    Spacer(Modifier.width(4.dp))
                    Text("Mark")
                }
            }

            // Live Attachment bar: Camera photo + Gallery multi-select (timestamp recorded immediately!)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                OutlinedButton(onClick = onCapturePhoto) {
                    Icon(Icons.Default.CameraAlt, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Photo")
                }
                OutlinedButton(onClick = onAttachGallery) {
                    Icon(Icons.Default.PhotoLibrary, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Gallery")
                }
                if (snap.liveAttachments.isNotEmpty()) {
                    AssistChip(
                        onClick = {},
                        leadingIcon = { Icon(Icons.Default.AttachFile, contentDescription = null, modifier = Modifier.size(16.dp)) },
                        label = { Text("${snap.liveAttachments.size} attached") },
                    )
                }
            }

            if (snap.liveAttachments.isNotEmpty()) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    for (att in snap.liveAttachments) {
                        AssistChip(
                            onClick = { onRemoveLiveAttachment(att.id) },
                            label = { Text("[${formatMmSs(att.timestampSecs)}] ${att.title}") },
                            trailingIcon = {
                                Icon(Icons.Default.Close, contentDescription = "Remove attachment", modifier = Modifier.size(14.dp))
                            },
                        )
                    }
                }
            }
        }

        // Live scrolling transcript pane (LazyColumn for multi-hour performance + smart auto-scroll)
        Card(
            modifier = Modifier.fillMaxWidth().weight(1f),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        ) {
            if (paragraphs.isEmpty() && snap.provisionalText.isEmpty()) {
                Box(modifier = Modifier.fillMaxSize().padding(14.dp)) {
                    Text(
                        text = if (isListening) {
                            "Listening… committed turns flush continuously to disk."
                        } else {
                            "Tap Start Live Meeting to record (or Roll Call to introduce speakers first).\n\n" +
                                "• Survives screen lock via Foreground Service\n" +
                                "• Optional WeSpeaker speaker diarization + named voiceprints\n" +
                                "• Drop ★ bookmarks live, then rename speakers or copy AI prompt"
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            } else {
                SelectionContainer {
                    LazyColumn(
                        state = listState,
                        modifier = Modifier.fillMaxSize().padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        itemsIndexed(paragraphs, key = { idx, _ -> "p-$idx" }) { _, para ->
                            Text(
                                text = para,
                                style = MaterialTheme.typography.bodyLarge,
                            )
                        }
                        if (snap.provisionalText.isNotEmpty()) {
                            item(key = "provisional") {
                                Text(
                                    text = snap.provisionalText,
                                    style = MaterialTheme.typography.bodyLarge,
                                    fontStyle = FontStyle.Italic,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

/**
 * Press-and-hold (1.2 seconds) Discard button with live progress fill so accidental taps
 * can never throw away an active meeting recording.
 */
@Composable
private fun HoldToCancelButton(
    onConfirmedCancel: () -> Unit,
    onShortTapHint: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var holdProgress by remember { mutableFloatStateOf(0f) }
    var showAccessibleConfirm by remember { mutableStateOf(false) }

    if (showAccessibleConfirm) {
        AlertDialog(
            onDismissRequest = { showAccessibleConfirm = false },
            title = { Text("Discard active recording?") },
            text = { Text("This discards the current meeting and deletes its live transcript file.") },
            confirmButton = {
                Button(
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                    onClick = {
                        showAccessibleConfirm = false
                        onConfirmedCancel()
                    },
                ) { Text("Discard") }
            },
            dismissButton = {
                TextButton(onClick = { showAccessibleConfirm = false }) { Text("Keep Recording") }
            },
        )
    }

    Surface(
        shape = RoundedCornerShape(24.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.7f)),
        color = MaterialTheme.colorScheme.surface,
        modifier = Modifier
            .height(54.dp)
            .width(86.dp)
            .clip(RoundedCornerShape(24.dp))
            .semantics {
                contentDescription = "Discard active recording (press and hold, or activate to confirm)"
                onClick(label = "Discard active recording") {
                    showAccessibleConfirm = true
                    true
                }
            }
            .pointerInput(Unit) {
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false)
                    var completed = false
                    val job = scope.launch {
                        val totalMs = 1200L
                        val stepMs = 30L
                        var elapsed = 0L
                        while (elapsed < totalMs) {
                            delay(stepMs)
                            elapsed += stepMs
                            holdProgress = (elapsed.toFloat() / totalMs.toFloat()).coerceIn(0f, 1f)
                        }
                        completed = true
                        onConfirmedCancel()
                    }
                    waitForUpOrCancellation()
                    job.cancel()
                    if (!completed) {
                        if (holdProgress < 0.35f) {
                            onShortTapHint()
                        }
                        holdProgress = 0f
                    }
                }
            },
    ) {
        Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            if (holdProgress > 0f) {
                Box(
                    modifier = Modifier
                        .align(Alignment.CenterStart)
                        .fillMaxHeight()
                        .fillMaxWidth(holdProgress)
                        .background(MaterialTheme.colorScheme.errorContainer)
                )
            }
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Icon(
                    Icons.Default.Close,
                    contentDescription = "Hold to discard recording",
                    tint = MaterialTheme.colorScheme.error,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = if (holdProgress > 0f) "Hold…" else "Hold ×",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
        }
    }
}

@Composable
private fun RollCallSetupDialog(
    enrolledVoices: List<String>,
    onDismiss: () -> Unit,
    onStart: (List<RollCallSpeaker>) -> Unit,
) {
    var nameDraft by remember { mutableStateOf("") }
    var savePermDraft by remember { mutableStateOf(false) }
    val queued = remember { mutableStateListOf<RollCallSpeaker>() }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Pre-Meeting Roll Call") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = "Add speakers who will each speak for 5 seconds in order before the meeting starts. Already enrolled permanent voices (${if (enrolledVoices.isEmpty()) "none" else enrolledVoices.joinToString(", ")}) are automatically recognized too.",
                    style = MaterialTheme.typography.bodySmall,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    OutlinedTextField(
                        value = nameDraft,
                        onValueChange = { nameDraft = it },
                        placeholder = { Text("Speaker name…") },
                        singleLine = true,
                        modifier = Modifier.weight(1f),
                    )
                    Button(
                        enabled = nameDraft.trim().isNotEmpty(),
                        onClick = {
                            queued.add(RollCallSpeaker(nameDraft.trim(), savePermDraft))
                            nameDraft = ""
                        },
                    ) { Text("Add") }
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.clickable { savePermDraft = !savePermDraft },
                ) {
                    Checkbox(
                        checked = savePermDraft,
                        onCheckedChange = { savePermDraft = it },
                    )
                    Text(
                        text = "Save permanently to voices.json (unchecked = this meeting only)",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                if (queued.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        queued.forEachIndexed { idx, spk ->
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text(
                                    text = "${idx + 1}. ${spk.name} (${if (spk.savePermanently) "Permanent" else "Meeting only"})",
                                    style = MaterialTheme.typography.bodyMedium,
                                    modifier = Modifier.weight(1f),
                                )
                                IconButton(
                                    onClick = { queued.removeAt(idx) },
                                    modifier = Modifier.size(28.dp),
                                ) {
                                    Icon(Icons.Default.Close, contentDescription = "Remove", modifier = Modifier.size(16.dp))
                                }
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            Button(
                enabled = queued.isNotEmpty() || nameDraft.trim().isNotEmpty(),
                onClick = {
                    val list = queued.toMutableList()
                    if (nameDraft.trim().isNotEmpty()) {
                        list.add(RollCallSpeaker(nameDraft.trim(), savePermDraft))
                    }
                    onStart(list)
                },
            ) { Text("Start Roll Call") }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MeetingsHistoryTab(
    history: List<HistoryEntry>,
    onRenameSpeaker: (Long, String, String, Boolean) -> Unit,
    onCopyAiPrompt: (Long) -> Unit,
    onCopyText: (String) -> Unit,
    onShare: (HistoryEntry) -> Unit,
    onExportBundle: (HistoryEntry) -> Unit,
    onCapturePhoto: (HistoryEntry) -> Unit,
    onAttachGallery: (HistoryEntry) -> Unit,
    onRemoveAttachment: (Long, String) -> Unit,
    onDelete: (Long) -> Unit,
) {
    var expandedId by remember { mutableStateOf<Long?>(null) }
    var renameTarget by remember { mutableStateOf<Triple<Long, String, Boolean>?>(null) }
    var renameDraft by remember { mutableStateOf("") }
    var renameLearnVoice by remember { mutableStateOf(true) }
    var deleteConfirmEntry by remember { mutableStateOf<HistoryEntry?>(null) }

    renameTarget?.let { (meetingId, oldName, canLearn) ->
        AlertDialog(
            onDismissRequest = { renameTarget = null },
            title = { Text("Rename \"$oldName\"") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = renameDraft,
                        onValueChange = { renameDraft = it },
                        label = { Text("New speaker name") },
                        singleLine = true,
                    )
                    if (canLearn) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.clickable { renameLearnVoice = !renameLearnVoice },
                        ) {
                            Checkbox(
                                checked = renameLearnVoice,
                                onCheckedChange = { renameLearnVoice = it },
                            )
                            Text(
                                text = "Also update voiceprint (adapts to this room/mic)",
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                    }
                }
            },
            confirmButton = {
                Button(
                    enabled = renameDraft.trim().isNotEmpty() && renameDraft.trim() != oldName,
                    onClick = {
                        onRenameSpeaker(meetingId, oldName, renameDraft.trim(), canLearn && renameLearnVoice)
                        renameTarget = null
                    },
                ) { Text("Rename") }
            },
            dismissButton = {
                TextButton(onClick = { renameTarget = null }) { Text("Cancel") }
            },
        )
    }

    deleteConfirmEntry?.let { entry ->
        AlertDialog(
            onDismissRequest = { deleteConfirmEntry = null },
            title = { Text("Delete saved meeting?") },
            text = {
                Text("This permanently removes this transcript from history and deletes its Markdown file on device.")
            },
            confirmButton = {
                Button(
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                    onClick = {
                        onDelete(entry.id)
                        if (expandedId == entry.id) expandedId = null
                        deleteConfirmEntry = null
                    },
                ) { Text("Delete") }
            },
            dismissButton = {
                TextButton(onClick = { deleteConfirmEntry = null }) { Text("Cancel") }
            },
        )
    }

    if (history.isEmpty()) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Text(
                "No meetings saved yet.",
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        return
    }

    val dateFmt = remember { SimpleDateFormat("MMM d, HH:mm", Locale.getDefault()) }

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        items(history, key = { it.id }) { entry ->
            val isExpanded = expandedId == entry.id
            val speakers = remember(entry.text) { extractSpeakers(entry.text) }

            Card(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { expandedId = if (isExpanded) null else entry.id },
                colors = CardDefaults.cardColors(
                    containerColor = if (isExpanded) {
                        MaterialTheme.colorScheme.surfaceContainerHigh
                    } else {
                        MaterialTheme.colorScheme.surfaceContainerLow
                    }
                ),
            ) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Surface(
                            color = MaterialTheme.colorScheme.primaryContainer,
                            shape = RoundedCornerShape(6.dp),
                        ) {
                            Text(
                                text = entry.lang.uppercase(),
                                style = MaterialTheme.typography.labelSmall,
                                fontWeight = FontWeight.Bold,
                                color = MaterialTheme.colorScheme.onPrimaryContainer,
                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                            )
                        }
                        Spacer(Modifier.width(8.dp))
                        Text(
                            text = "${dateFmt.format(Date(entry.timestampMs))} · ${formatMmSs(entry.durationSecs)}",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(onClick = { onCopyAiPrompt(entry.id) }) {
                            Icon(Icons.Default.AutoAwesome, contentDescription = "Copy AI Prompt")
                        }
                        IconButton(onClick = { onShare(entry) }) {
                            Icon(Icons.Default.Share, contentDescription = "Share Markdown")
                        }
                    }

                    if (isExpanded && speakers.isNotEmpty()) {
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            for (spk in speakers) {
                                AssistChip(
                                    onClick = {
                                        val canLearn = spk in entry.learnableSpeakers
                                        renameDraft = spk
                                        renameLearnVoice = canLearn
                                        renameTarget = Triple(entry.id, spk, canLearn)
                                    },
                                    label = { Text(spk) },
                                    leadingIcon = {
                                        Icon(
                                            Icons.Default.Edit,
                                            contentDescription = null,
                                            modifier = Modifier.size(16.dp),
                                        )
                                    },
                                )
                            }
                        }
                    }

                    if (isExpanded) {
                        // Attachments list & post-meeting Photo / Gallery attach controls
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            OutlinedButton(onClick = { onCapturePhoto(entry) }) {
                                Icon(Icons.Default.CameraAlt, contentDescription = null, modifier = Modifier.size(16.dp))
                                Spacer(Modifier.width(4.dp))
                                Text("Photo")
                            }
                            OutlinedButton(onClick = { onAttachGallery(entry) }) {
                                Icon(Icons.Default.PhotoLibrary, contentDescription = null, modifier = Modifier.size(16.dp))
                                Spacer(Modifier.width(4.dp))
                                Text("Gallery")
                            }
                            if (entry.attachments.isNotEmpty()) {
                                OutlinedButton(onClick = { onExportBundle(entry) }) {
                                    Icon(Icons.Default.FolderZip, contentDescription = null, modifier = Modifier.size(16.dp))
                                    Spacer(Modifier.width(4.dp))
                                    Text("Export Bundle (.zip)")
                                }
                            }
                        }

                        if (entry.attachments.isNotEmpty()) {
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                for (att in entry.attachments) {
                                    AssistChip(
                                        onClick = { onRemoveAttachment(entry.id, att.id) },
                                        leadingIcon = {
                                            Icon(Icons.Default.AttachFile, contentDescription = null, modifier = Modifier.size(14.dp))
                                        },
                                        label = { Text("[${formatMmSs(att.timestampSecs)}] ${att.title}") },
                                        trailingIcon = {
                                            Icon(Icons.Default.Close, contentDescription = "Remove attachment", modifier = Modifier.size(14.dp))
                                        },
                                    )
                                }
                            }
                        }

                        SelectionContainer {
                            Text(entry.text, style = MaterialTheme.typography.bodyMedium)
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            OutlinedButton(onClick = { onCopyText(entry.text) }) {
                                Icon(Icons.Default.ContentCopy, contentDescription = null, modifier = Modifier.size(16.dp))
                                Spacer(Modifier.width(6.dp))
                                Text("Copy")
                            }
                            OutlinedButton(onClick = { onCopyAiPrompt(entry.id) }) {
                                Icon(Icons.Default.AutoAwesome, contentDescription = null, modifier = Modifier.size(16.dp))
                                Spacer(Modifier.width(6.dp))
                                Text("AI Prompt")
                            }
                            Spacer(Modifier.weight(1f))
                            IconButton(onClick = { deleteConfirmEntry = entry }) {
                                Icon(
                                    Icons.Default.Delete,
                                    contentDescription = "Delete meeting",
                                    tint = MaterialTheme.colorScheme.error,
                                )
                            }
                        }
                    } else {
                        if (entry.attachments.isNotEmpty()) {
                            Text(
                                text = "📎 ${entry.attachments.size} attachment(s)",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.primary,
                            )
                        }
                        Text(
                            text = entry.text,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class, ExperimentalMaterial3Api::class)
@Composable
private fun SettingsTab(
    snap: MeetingSnapshot,
    enroll: EnrollState,
    dlActive: Boolean,
    onSetDiarization: (Boolean, Float) -> Unit,
    onEnrollVoice: (String) -> Unit,
    onDeleteVoice: (String) -> Unit,
    onExportVoices: (Uri) -> Unit,
    onImportVoices: (Uri) -> Unit,
    onToggleLanguage: (CatalogEntry) -> Unit,
    onSetVocabulary: (List<String>) -> Unit,
    onSetAiPrompt: (String) -> Unit,
) {
    var voiceName by rememberSaveable { mutableStateOf("") }
    var vocabInput by rememberSaveable { mutableStateOf("") }
    var langQuery by rememberSaveable { mutableStateOf("") }
    var promptDraft by remember(snap.aiPromptTemplate) { mutableStateOf(snap.aiPromptTemplate) }
    var voiceToDelete by remember { mutableStateOf<String?>(null) }
    var showLicences by rememberSaveable { mutableStateOf(false) }
    val isIdle = snap.state == "idle"
    val exportVoicesLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.CreateDocument("application/json")
    ) { uri -> if (uri != null) onExportVoices(uri) }
    val importVoicesLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri -> if (uri != null) onImportVoices(uri) }

    if (showLicences) {
        LicencesDialog(onDismiss = { showLicences = false })
    }

    voiceToDelete?.let { name ->
        AlertDialog(
            onDismissRequest = { voiceToDelete = null },
            title = { Text("Delete voiceprint \"$name\"?") },
            text = { Text("Remove this saved voiceprint from voices.json?") },
            confirmButton = {
                Button(
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                    onClick = {
                        onDeleteVoice(name)
                        voiceToDelete = null
                    },
                ) { Text("Delete") }
            },
            dismissButton = {
                TextButton(onClick = { voiceToDelete = null }) { Text("Cancel") }
            },
        )
    }

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // Speaker Diarization & Named Voiceprints
        item {
            Card(Modifier.fillMaxWidth()) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        "Speakers & Named Voiceprints",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text("Identify Speakers (Diarization)")
                            Text(
                                text = when {
                                    snap.diarizationEnabled && snap.speakerModelLoaded ->
                                        "ON — WeSpeaker ResNet34-LM loaded"
                                    !snap.speakerModelDownloaded ->
                                        "Model missing — downloads WeSpeaker (~25 MiB) when enabled"
                                    snap.diarizationEnabled ->
                                        "ON — loading WeSpeaker model…"
                                    else ->
                                        "OFF — model ready on disk (0 MB RAM while off)"
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Switch(
                            checked = snap.diarizationEnabled,
                            enabled = isIdle && !dlActive,
                            onCheckedChange = { onSetDiarization(it, snap.speakerThreshold) },
                        )
                    }

                    if (snap.diarizationEnabled) {
                        val sliderState = remember(snap.speakerThreshold) {
                            SliderState(
                                snap.speakerThreshold.coerceIn(0.32f, 0.68f),
                                0,
                                0.32f..0.68f,
                            )
                        }
                        Text(
                            "Split sensitivity: ${String.format(Locale.US, "%.2f", sliderState.value)}",
                            style = MaterialTheme.typography.labelMedium,
                        )
                        Slider(
                            state = sliderState,
                            onValueChange = { sliderState.value = it },
                            onValueChangeFinished = { onSetDiarization(true, sliderState.value) },
                            enabled = isIdle,
                        )
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        OutlinedTextField(
                            value = voiceName,
                            onValueChange = { voiceName = it },
                            placeholder = { Text("Name (e.g. Alice)…") },
                            singleLine = true,
                            enabled = isIdle && !enroll.active,
                            modifier = Modifier.weight(1f),
                        )
                        Button(
                            enabled = isIdle && !enroll.active && !dlActive && voiceName.trim().isNotEmpty(),
                            onClick = {
                                onEnrollVoice(voiceName.trim())
                                voiceName = ""
                            },
                        ) {
                            Icon(Icons.Default.RecordVoiceOver, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Enroll 5s")
                        }
                    }

                    if (enroll.active) {
                        Text(
                            "Speak normally for \"${enroll.name}\" (${String.format(Locale.US, "%.1f", enroll.progressSecs)}s / 5.0s)…",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary,
                        )
                        LinearProgressIndicator(
                            progress = { (enroll.progressSecs / 5f).coerceIn(0f, 1f) },
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }

                    if (snap.voices.isNotEmpty()) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            for (v in snap.voices) {
                                InputChip(
                                    selected = true,
                                    onClick = { voiceToDelete = v.name },
                                    label = {
                                        val suffix = when {
                                            v.prototypesCount > 1 -> " (${v.prototypesCount}p/${v.samplesCount}×)"
                                            v.samplesCount > 1 -> " (${v.samplesCount}×)"
                                            else -> ""
                                        }
                                        Text("${v.name}$suffix")
                                    },
                                    trailingIcon = {
                                        Icon(Icons.Default.Close, contentDescription = "Delete", modifier = Modifier.size(16.dp))
                                    },
                                )
                            }
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        OutlinedButton(
                            enabled = isIdle && snap.voices.isNotEmpty(),
                            onClick = { exportVoicesLauncher.launch("voices.json") },
                            modifier = Modifier.weight(1f),
                        ) { Text("Export voices.json") }
                        OutlinedButton(
                            enabled = isIdle,
                            onClick = { importVoicesLauncher.launch(arrayOf("application/json", "*/*")) },
                            modifier = Modifier.weight(1f),
                        ) { Text("Import voices.json") }
                    }
                }
            }
        }

        // Boosted Vocabulary
        item {
            Card(Modifier.fillMaxWidth()) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        "Boosted Vocabulary",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        OutlinedTextField(
                            value = vocabInput,
                            onValueChange = { vocabInput = it },
                            placeholder = { Text("Names, projects, jargon…") },
                            singleLine = true,
                            modifier = Modifier.weight(1f),
                        )
                        Button(
                            enabled = isIdle && vocabInput.trim().isNotEmpty(),
                            onClick = {
                                val next = (snap.contextPhrases + vocabInput.trim()).distinct()
                                onSetVocabulary(next)
                                vocabInput = ""
                            },
                        ) {
                            Icon(Icons.Default.Add, contentDescription = "Add")
                        }
                    }
                    if (snap.contextPhrases.isNotEmpty()) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            for (phrase in snap.contextPhrases) {
                                InputChip(
                                    selected = false,
                                    onClick = { onSetVocabulary(snap.contextPhrases - phrase) },
                                    label = { Text(phrase) },
                                    trailingIcon = {
                                        Icon(Icons.Default.Close, contentDescription = "Remove", modifier = Modifier.size(16.dp))
                                    },
                                )
                            }
                        }
                    }
                }
            }
        }

        // AI Cleanup Prompt Template
        item {
            Card(Modifier.fillMaxWidth()) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        "AI Cleanup Prompt Template",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    OutlinedTextField(
                        value = promptDraft,
                        onValueChange = { promptDraft = it },
                        minLines = 3,
                        maxLines = 6,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        Button(
                            enabled = isIdle && promptDraft != snap.aiPromptTemplate,
                            onClick = { onSetAiPrompt(promptDraft) },
                        ) { Text("Save Prompt") }
                    }
                }
            }
        }

        // Languages & Offline Packs (39 TinyASR languages)
        item {
            Card(Modifier.fillMaxWidth()) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        "Languages & Offline Packs",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    OutlinedTextField(
                        value = langQuery,
                        onValueChange = { langQuery = it },
                        placeholder = { Text("Search 39 languages (e.g. Swedish, de, ja)…") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    val filtered = remember(snap.catalog, langQuery) {
                        val q = langQuery.trim().lowercase()
                        if (q.isEmpty()) snap.catalog.take(10)
                        else snap.catalog.filter {
                            it.code.lowercase().contains(q) ||
                                it.name.lowercase().contains(q) ||
                                it.nativeName.lowercase().contains(q)
                        }
                    }
                    for (lang in filtered) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f)) {
                                Text(
                                    "${lang.name} (${lang.code.uppercase()})",
                                    fontWeight = if (lang.active) FontWeight.SemiBold else FontWeight.Normal,
                                )
                                Text(
                                    "${lang.nativeName} · ${if (lang.downloaded) "On device" else "~32 MiB"}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            if (lang.active) {
                                OutlinedButton(
                                    enabled = isIdle && !dlActive && snap.activeLanguages.size > 1,
                                    onClick = { onToggleLanguage(lang) },
                                ) { Text("Remove") }
                            } else {
                                Button(
                                    enabled = isIdle && !dlActive,
                                    onClick = { onToggleLanguage(lang) },
                                ) { Text(if (lang.downloaded) "Enable" else "Get") }
                            }
                        }
                    }
                }
            }
        }

        // Open-Source Licences & Model Attributions
        item {
            Card(Modifier.fillMaxWidth()) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            "Licences",
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            "Rust crates, TinyASR, AndroidX/Compose, Kotlin, and model attributions",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    OutlinedButton(onClick = { showLicences = true }) {
                        Icon(Icons.Default.Description, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("View")
                    }
                }
            }
        }
    }
}

@Composable
private fun LicencesDialog(onDismiss: () -> Unit) {
    val context = LocalContext.current
    var sections by remember { mutableStateOf<List<String>?>(null) }
    var loadError by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(Unit) {
        val loaded = withContext(Dispatchers.IO) {
            runCatching {
                context.assets.open("licences.txt").bufferedReader(Charsets.UTF_8).use { it.readText() }
            }
        }
        loaded.fold(
            onSuccess = { text ->
                sections = text.split("\n\n").filter { it.isNotBlank() }
            },
            onFailure = { err ->
                loadError = err.message ?: "Failed to load licences.txt"
            },
        )
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Licences") },
        text = {
            Box(modifier = Modifier.fillMaxWidth().height(460.dp)) {
                when {
                    loadError != null -> Text(
                        text = loadError ?: "Unable to read licences.",
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                    )
                    sections == null -> Text(
                        text = "Loading licences…",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    else -> SelectionContainer {
                        LazyColumn(
                            modifier = Modifier.fillMaxSize(),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            items(sections!!) { block ->
                                Text(
                                    text = block,
                                    style = MaterialTheme.typography.bodySmall.copy(
                                        fontFamily = FontFamily.Monospace,
                                    ),
                                )
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text("Close") }
        },
    )
}

private fun formatMmSs(secs: Float): String {
    val total = secs.coerceAtLeast(0f).toInt()
    val m = total / 60
    val s = total % 60
    return String.format(Locale.US, "%02d:%02d", m, s)
}

private fun extractSpeakers(text: String): List<String> {
    val regex = Regex("""\*\*([^*\n:]{1,40}):\*\*""")
    val seen = LinkedHashSet<String>()
    for (m in regex.findAll(text)) {
        val name = m.groupValues[1].trim()
        if (name.isNotEmpty()) seen.add(name)
    }
    return seen.toList()
}
