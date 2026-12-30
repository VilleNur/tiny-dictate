package com.tinydictate.meeting

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.BufferedInputStream
import java.io.File
import java.io.FileOutputStream
import java.io.FilterInputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.zip.GZIPInputStream

/**
 * Downloads TinyASR `.tzf.gz` / `silero_vad.onnx.gz` / `tinylid.bin.gz` and WeSpeaker `.onnx`
 * models using Android's built-in `HttpURLConnection` + `GZIPInputStream`.
 *
 * Both the pinned download URLs (pointing to a fixed upstream commit revision) and the pinned
 * wire SHA-256 digests come from the single shared Rust model catalog (`tiny-dictate-core`).
 * Files without a valid URL or SHA-256 pin are rejected.
 */
object ModelDownloader {
    private fun requireValidPin(filename: String, expectedSha256: String?): String {
        val pin = expectedSha256?.trim()
        if (pin.isNullOrEmpty() || pin.length != 64 || !pin.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) {
            throw IllegalStateException(
                "Refusing to download unpinned model file $filename: missing SHA-256 pin"
            )
        }
        return pin
    }

    suspend fun downloadFile(
        modelsDir: File,
        filename: String,
        url: String,
        gzipped: Boolean,
        expectedSha256: String?,
        onProgress: (label: String, percent: Int) -> Unit,
    ): Result<File> = withContext(Dispatchers.IO) {
        runCatching {
            val expectedPin = requireValidPin(filename, expectedSha256)
            modelsDir.mkdirs()
            val dest = File(modelsDir, filename)
            if (dest.exists() && dest.length() > 0) {
                onProgress(filename, 100)
                return@runCatching dest
            }

            val tmp = File(modelsDir, "$filename.${System.nanoTime()}.tmp")
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                connectTimeout = 20_000
                readTimeout = 60_000
                instanceFollowRedirects = true
                setRequestProperty("User-Agent", "tiny-dictate-android/0.2")
            }

            try {
                val code = conn.responseCode
                if (code !in 200..299) {
                    throw IllegalStateException("HTTP $code downloading $filename")
                }
                val totalBytes = conn.contentLengthLong
                var downloadedBytes = 0L
                var lastPct = -1

                val digest = MessageDigest.getInstance("SHA-256")
                val wireStream = object : InputStream() {
                    private val inner = BufferedInputStream(conn.inputStream, 32 * 1024)
                    override fun read(): Int {
                        val b = inner.read()
                        if (b >= 0) {
                            digest.update(b.toByte())
                            report(1)
                        }
                        return b
                    }

                    override fun read(b: ByteArray, off: Int, len: Int): Int {
                        val n = inner.read(b, off, len)
                        if (n > 0) {
                            digest.update(b, off, n)
                            report(n.toLong())
                        }
                        return n
                    }

                    private fun report(delta: Long) {
                        downloadedBytes += delta
                        if (totalBytes > 0) {
                            val pct = ((downloadedBytes * 99L) / totalBytes).toInt().coerceIn(0, 99)
                            if (pct != lastPct) {
                                lastPct = pct
                                onProgress(filename, pct)
                            }
                        }
                    }

                    override fun close() = inner.close()
                }

                wireStream.use { wire ->
                    val src: InputStream = if (gzipped) {
                        val nonClosingWire = object : FilterInputStream(wire) {
                            override fun close() {}
                        }
                        GZIPInputStream(nonClosingWire, 32 * 1024)
                    } else {
                        wire
                    }
                    FileOutputStream(tmp).use { output ->
                        val buf = ByteArray(32 * 1024)
                        while (true) {
                            val n = src.read(buf)
                            if (n <= 0) break
                            output.write(buf, 0, n)
                        }
                        output.fd.sync()
                    }
                    if (gzipped) {
                        src.close()
                        val drain = ByteArray(8 * 1024)
                        while (wire.read(drain) > 0) {}
                    }
                }

                val actual = digest.digest().joinToString("") { "%02x".format(it) }
                if (!actual.equals(expectedPin, ignoreCase = true)) {
                    throw IllegalStateException(
                        "SHA-256 mismatch for $filename (expected $expectedPin, got $actual)"
                    )
                }

                if (!tmp.renameTo(dest)) {
                    throw IllegalStateException("Failed to finalize ${dest.name}")
                }
                onProgress(filename, 100)
                dest
            } catch (e: Throwable) {
                tmp.delete()
                throw e
            } finally {
                conn.disconnect()
            }
        }
    }

    suspend fun downloadLanguagePack(
        modelsDir: File,
        packFilename: String,
        url: String?,
        expectedSha256: String?,
        onProgress: (label: String, percent: Int) -> Unit,
    ): Result<File> {
        val resolvedUrl = url?.trim()?.takeIf { it.isNotEmpty() }
            ?: return Result.failure(
                IllegalStateException("Missing download URL for model pack $packFilename")
            )
        return downloadFile(
            modelsDir = modelsDir,
            filename = packFilename,
            url = resolvedUrl,
            gzipped = true,
            expectedSha256 = expectedSha256,
            onProgress = onProgress,
        )
    }
}
