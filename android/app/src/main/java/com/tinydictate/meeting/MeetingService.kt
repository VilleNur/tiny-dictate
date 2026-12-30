package com.tinydictate.meeting

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import androidx.core.app.NotificationCompat
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Foreground Service (`microphone`) that owns the singleton `NativeEngine` and streams 16 kHz
 * mono PCM directly from `AudioRecord` into Rust so multi-hour live meetings survive screen lock
 * and backgrounding without Android killing the microphone capture.
 *
 * Lifecycle guarantees:
 * - Never blocks or joins the capture thread on the main thread.
 * - First stop/cancel decision is final (atomic latch); `onDestroy` cannot overwrite a cancel.
 * - Foreground notification and partial wake lock stay active until `stopMeeting()` finishes saving.
 * - Wake lock is renewed periodically so recordings longer than 4 hours stay awake.
 * - Negative `AudioRecord.read()` errors stop, save captured speech, and surface the error.
 */
class MeetingService : Service() {
    private val wakeLockLock = Any()
    private var wakeLock: PowerManager.WakeLock? = null

    override fun onCreate() {
        super.onCreate()
        ensureEngine(applicationContext)
        createNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START -> {
                val lang = intent.getStringExtra(EXTRA_LANG)
                clearServiceError()
                startForegroundWithNotification("Recording live meeting…", showStopAction = true)
                startCaptureLoop(lang)
            }
            ACTION_STOP -> {
                requestFinish(cancel = false)
            }
            ACTION_CANCEL -> {
                requestFinish(cancel = true)
            }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        // If Android destroys the service while recording, trigger a non-blocking save (unless
        // a cancel was already latched).
        if (sessionActive.get()) {
            stopDecision.compareAndSet(DECISION_NONE, DECISION_SAVE)
            recording.set(false)
        } else {
            releaseWakeLock()
        }
        super.onDestroy()
    }

    private fun acquireOrRenewWakeLock() {
        synchronized(wakeLockLock) {
            val pm = getSystemService(PowerManager::class.java)
            val wl = wakeLock ?: pm.newWakeLock(
                PowerManager.PARTIAL_WAKE_LOCK,
                "TinyDictate::LiveMeeting",
            ).apply {
                setReferenceCounted(false)
                wakeLock = this
            }
            wl.acquire(WAKE_LOCK_WINDOW_MS)
        }
    }

    private fun releaseWakeLock() {
        synchronized(wakeLockLock) {
            try {
                wakeLock?.let { if (it.isHeld) it.release() }
            } catch (_: Exception) {
            }
            wakeLock = null
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun buildNotification(subtitle: String, showStopAction: Boolean): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pi = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        val builder = NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("Tiny Dictate Meeting")
            .setContentText(subtitle)
            .setSmallIcon(android.R.drawable.ic_btn_speak_now)
            .setOngoing(true)
            .setContentIntent(pi)

        if (showStopAction) {
            val stopIntent = Intent(this, MeetingService::class.java).apply { action = ACTION_STOP }
            val stopPi = PendingIntent.getService(
                this,
                1,
                stopIntent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            builder.addAction(android.R.drawable.ic_media_pause, "Stop & Save", stopPi)
        }
        return builder.build()
    }

    private fun startForegroundWithNotification(subtitle: String, showStopAction: Boolean) {
        val notification = buildNotification(subtitle, showStopAction)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun updateNotification(subtitle: String, showStopAction: Boolean) {
        val nm = getSystemService(NotificationManager::class.java)
        nm.notify(NOTIFICATION_ID, buildNotification(subtitle, showStopAction))
    }

    private fun requestFinish(cancel: Boolean) {
        if (!sessionActive.get()) {
            // No active session: clean up immediately.
            releaseWakeLock()
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return
        }
        // Latch the first decision atomically so subsequent calls (or onDestroy) cannot flip it.
        val desired = if (cancel) DECISION_CANCEL else DECISION_SAVE
        val actual = if (stopDecision.compareAndSet(DECISION_NONE, desired)) desired else stopDecision.get()
        recording.set(false)
        updateNotification(
            subtitle = if (actual == DECISION_CANCEL) "Discarding meeting…" else "Saving meeting…",
            showStopAction = false,
        )
    }

    @SuppressLint("MissingPermission")
    private fun startCaptureLoop(langOverride: String?) {
        if (!sessionActive.compareAndSet(false, true)) return
        stopDecision.set(DECISION_NONE)
        recording.set(true)
        acquireOrRenewWakeLock()
        val eng = ensureEngine(applicationContext)

        captureThread = Thread({
            var startedEngine = false
            try {
                val startRes = eng.startMeeting(langOverride)
                if (startRes.isFailure) {
                    lastServiceError = startRes.exceptionOrNull()?.message ?: "Failed to start meeting"
                    return@Thread
                }
                startedEngine = true

                val sampleRate = 16_000
                val minBuf = AudioRecord.getMinBufferSize(
                    sampleRate,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                ).coerceAtLeast(3200)

                val recorder = AudioRecord(
                    MediaRecorder.AudioSource.VOICE_RECOGNITION,
                    sampleRate,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    minBuf * 2,
                )

                if (recorder.state != AudioRecord.STATE_INITIALIZED) {
                    recorder.release()
                    lastServiceError = "Failed to initialize Android AudioRecord (microphone busy or denied)"
                    // Nothing recorded yet — cancel cleanly so no empty file lingers.
                    stopDecision.compareAndSet(DECISION_NONE, DECISION_CANCEL)
                    return@Thread
                }

                val chunk = ShortArray(1600) // 100 ms chunks at 16 kHz
                var lastWakeRenew = SystemClock.elapsedRealtime()
                try {
                    recorder.startRecording()
                    while (recording.get()) {
                        val read = recorder.read(chunk, 0, chunk.size)
                        if (read > 0) {
                            eng.pushPcm(chunk, read)
                        } else if (read < 0) {
                            // Never spin forever on AudioRecord error; stop and preserve recorded content!
                            lastServiceError = "Microphone capture interrupted (AudioRecord error $read); saving captured audio."
                            stopDecision.compareAndSet(DECISION_NONE, DECISION_SAVE)
                            recording.set(false)
                            break
                        }

                        val now = SystemClock.elapsedRealtime()
                        if (now - lastWakeRenew >= WAKE_LOCK_RENEW_INTERVAL_MS) {
                            acquireOrRenewWakeLock()
                            lastWakeRenew = now
                        }
                    }
                } catch (e: Throwable) {
                    lastServiceError = "Audio capture error: ${e.message ?: e.javaClass.simpleName}"
                    stopDecision.compareAndSet(DECISION_NONE, DECISION_SAVE)
                } finally {
                    try {
                        recorder.stop()
                    } catch (_: Exception) {
                    }
                    recorder.release()
                }
            } finally {
                // Keep foreground service and wake lock held until finalization finishes!
                try {
                    if (startedEngine) {
                        val decision = stopDecision.get()
                        if (decision == DECISION_CANCEL) {
                            val res = eng.cancelMeeting()
                            if (res.isFailure && lastServiceError == null) {
                                lastServiceError = res.exceptionOrNull()?.message
                            }
                        } else {
                            updateNotification("Saving meeting…", showStopAction = false)
                            val res = eng.stopMeeting()
                            if (res.isFailure) {
                                lastServiceError = "Failed to save meeting: ${res.exceptionOrNull()?.message}"
                            }
                        }
                    }
                } catch (e: Throwable) {
                    lastServiceError = "Finalize error: ${e.message ?: e.javaClass.simpleName}"
                } finally {
                    recording.set(false)
                    sessionActive.set(false)
                    captureThread = null
                    releaseWakeLock()
                    stopForeground(STOP_FOREGROUND_REMOVE)
                    stopSelf()
                }
            }
        }, "td-audio-capture").apply { start() }
    }

    private fun createNotificationChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        val ch = NotificationChannel(
            CHANNEL_ID,
            "Live Meeting Recording",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Keeps live meeting transcription active while screen is locked"
        }
        nm.createNotificationChannel(ch)
    }

    companion object {
        const val ACTION_START = "com.tinydictate.meeting.START"
        const val ACTION_STOP = "com.tinydictate.meeting.STOP"
        const val ACTION_CANCEL = "com.tinydictate.meeting.CANCEL"
        const val EXTRA_LANG = "lang_override"

        private const val CHANNEL_ID = "tiny_dictate_meeting"
        private const val NOTIFICATION_ID = 4715
        private const val WAKE_LOCK_WINDOW_MS = 2L * 60L * 60L * 1000L // 2 hours
        private const val WAKE_LOCK_RENEW_INTERVAL_MS = 30L * 60L * 1000L // renew every 30 min

        private const val DECISION_NONE = 0
        private const val DECISION_SAVE = 1
        private const val DECISION_CANCEL = 2

        private val sessionActive = AtomicBoolean(false)
        private val recording = AtomicBoolean(false)
        private val stopDecision = AtomicInteger(DECISION_NONE)
        @Volatile
        private var captureThread: Thread? = null
        @Volatile
        var lastServiceError: String? = null
            private set

        fun clearServiceError() {
            lastServiceError = null
        }

        @Volatile
        private var engineInstance: NativeEngine? = null

        fun ensureEngine(context: Context): NativeEngine {
            return engineInstance ?: synchronized(this) {
                engineInstance ?: NativeEngine(
                    dataDir = File(context.filesDir, "data"),
                    modelsDir = File(context.filesDir, "models"),
                ).also { engineInstance = it }
            }
        }

        /**
         * Captures ~5 seconds of 16 kHz mono PCM from the microphone for Named Voiceprint
         * enrollment and calls `onProgress(secs)` as it records.
         */
        @SuppressLint("MissingPermission")
        fun recordVoiceSample5s(onProgress: (Float) -> Unit): Result<ShortArray> = runCatching {
            val sampleRate = 16_000
            val targetSamples = sampleRate * 5
            val minBuf = AudioRecord.getMinBufferSize(
                sampleRate,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            ).coerceAtLeast(3200)

            val recorder = AudioRecord(
                MediaRecorder.AudioSource.VOICE_RECOGNITION,
                sampleRate,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                minBuf * 2,
            )
            if (recorder.state != AudioRecord.STATE_INITIALIZED) {
                recorder.release()
                throw IllegalStateException("Microphone unavailable for voice enrollment")
            }

            val out = ShortArray(targetSamples)
            var offset = 0
            try {
                recorder.startRecording()
                while (offset < targetSamples) {
                    val toRead = minOf(1600, targetSamples - offset)
                    val n = recorder.read(out, offset, toRead)
                    if (n < 0) {
                        throw IllegalStateException("Microphone read failed (error $n)")
                    }
                    if (n == 0) break
                    offset += n
                    onProgress(offset.toFloat() / sampleRate.toFloat())
                }
            } finally {
                try {
                    recorder.stop()
                } catch (_: Exception) {
                }
                recorder.release()
            }
            if (offset < sampleRate) {
                throw IllegalStateException("Captured less than 1 second of audio")
            }
            if (offset == targetSamples) out else out.copyOf(offset)
        }
    }
}
