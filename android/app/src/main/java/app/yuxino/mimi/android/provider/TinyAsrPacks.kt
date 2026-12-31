package app.yuxino.mimi.android.provider

import org.json.JSONObject
import java.io.File
import java.util.Locale
import java.util.concurrent.Executor
import java.util.concurrent.Executors

internal const val TINY_ASR_NOT_INSTALLED = "not_installed"
internal const val TINY_ASR_DOWNLOADING = "downloading"
internal const val TINY_ASR_INSTALLED = "installed"

/** Android Language Packs live under the app's files directory, shared with native Rust. */
internal fun tinyAsrStorageRoot(filesDir: File): String =
    File(filesDir, "models/tinyasr").absolutePath

internal data class TinyAsrPack(
    val sourceLanguage: String,
    val packId: String,
    val modelLanguage: String,
    val packSizeBytes: Long,
    val status: String,
    val downloadedBytes: Long,
    val totalBytes: Long,
    val host: String?,
    val error: String?,
) {
    val installed: Boolean get() = status == TINY_ASR_INSTALLED
    val downloading: Boolean get() = status == TINY_ASR_DOWNLOADING
    val notInstalled: Boolean get() = !installed && !downloading
    val totalBytesForDisplay: Long get() = if (totalBytes > 0) totalBytes else packSizeBytes
    val progressPercent: Int
        get() = tinyAsrProgressPercent(downloadedBytes, totalBytesForDisplay)
}

internal data class TinyAsrSupportSnapshot(
    val available: Boolean,
    val revision: Long,
    val languages: List<TinyAsrPack>,
) {
    fun forSource(sourceLanguage: String): TinyAsrPack? =
        languages.firstOrNull { it.sourceLanguage == sourceLanguage }

    fun forPack(packId: String): TinyAsrPack? =
        languages.firstOrNull { it.packId == packId }
}

internal data class TinyAsrPackEvent(
    val packId: String,
    val status: String,
    val downloadedBytes: Long,
    val totalBytes: Long,
    val host: String?,
    val error: String?,
    val revision: Long,
) {
    val installed: Boolean get() = status == TINY_ASR_INSTALLED
    val downloading: Boolean get() = status == TINY_ASR_DOWNLOADING
    val notInstalled: Boolean get() = !installed && !downloading
    val progressPercent: Int get() = tinyAsrProgressPercent(downloadedBytes, totalBytes)
}

internal fun tinyAsrProgressPercent(downloadedBytes: Long, totalBytes: Long): Int {
    if (totalBytes <= 0) return 0
    return ((downloadedBytes.coerceAtLeast(0).toDouble() * 100) / totalBytes)
        .toInt()
        .coerceIn(0, 100)
}

internal fun formatTinyAsrBytes(bytes: Long): String =
    String.format(Locale.US, "%.1f MB", bytes.coerceAtLeast(0) / 1048576.0)

private fun JSONObject.optionalString(key: String): String? =
    if (isNull(key)) null else optString(key).takeIf { it.isNotEmpty() }

internal fun parseTinyAsrSupport(json: JSONObject): TinyAsrSupportSnapshot {
    val languages = json.optJSONArray("languages")
    val packs = if (languages == null) emptyList() else (0 until languages.length()).map { index ->
        val language = languages.getJSONObject(index)
        TinyAsrPack(
            sourceLanguage = language.optString("sourceLanguage"),
            packId = language.optString("packId"),
            modelLanguage = language.optString("modelLanguage"),
            packSizeBytes = language.optLong("packSizeBytes"),
            status = language.optString("status", TINY_ASR_NOT_INSTALLED),
            downloadedBytes = language.optLong("downloadedBytes"),
            totalBytes = language.optLong("totalBytes"),
            host = language.optionalString("host"),
            error = language.optionalString("error"),
        )
    }
    return TinyAsrSupportSnapshot(
        available = json.optBoolean("available", true),
        revision = json.optLong("revision"),
        languages = packs,
    )
}

internal fun parseTinyAsrPackEvent(json: JSONObject): TinyAsrPackEvent = TinyAsrPackEvent(
    packId = json.optString("packId"),
    status = json.optString("status", TINY_ASR_NOT_INSTALLED),
    downloadedBytes = json.optLong("downloadedBytes"),
    totalBytes = json.optLong("totalBytes"),
    host = json.optionalString("host"),
    error = json.optionalString("error"),
    revision = json.optLong("revision"),
)

internal enum class TinyAsrLanguageAction { SELECT, OPEN_SETTINGS }

/** A missing Language Pack is never downloaded from the language picker. */
internal fun tinyAsrLanguageAction(pack: TinyAsrPack?): TinyAsrLanguageAction =
    if (pack?.notInstalled == true) TinyAsrLanguageAction.OPEN_SETTINGS
    else TinyAsrLanguageAction.SELECT

internal enum class TinyAsrErrorKind { CHECKSUM, BUSY, UNSUPPORTED, GENERIC }

internal fun tinyAsrErrorCode(error: Throwable): String {
    val message = error.message.orEmpty()
    return when {
        message.startsWith("tinyasr_") || message.startsWith("native_") -> message
        else -> "tinyasr_pack_download_failed"
    }
}

internal fun tinyAsrErrorKind(code: String?): TinyAsrErrorKind = when (code) {
    "tinyasr_pack_checksum_mismatch", "tinyasr_pack_invalid_gzip" -> TinyAsrErrorKind.CHECKSUM
    "tinyasr_pack_download_busy", "tinyasr_pack_downloading" -> TinyAsrErrorKind.BUSY
    "tinyasr_language_unsupported" -> TinyAsrErrorKind.UNSUPPORTED
    else -> TinyAsrErrorKind.GENERIC
}

internal fun interface TinyAsrDownloadCall {
    fun cancel()
}

/** Native pack operations only; all download policy lives in shared Rust. */
internal class TinyAsrPackController(
    private val storageRoot: String,
    private val exchange: (JSONObject) -> JSONObject = NativeRuntimeConfiguration::exchange,
    private val networkSnapshot: () -> JSONObject = NativeRuntimeNetwork::tinyAsrSnapshot,
    private val executor: Executor = worker,
    private val sleep: (Long) -> Unit = { Thread.sleep(it) },
) {
    fun support(): TinyAsrSupportSnapshot = parseTinyAsrSupport(exchange(
        JSONObject().put("operation", "tinyasr_support").put("storageRoot", storageRoot),
    ))

    fun delete(packId: String): TinyAsrSupportSnapshot = parseTinyAsrSupport(exchange(
        JSONObject().put("operation", "tinyasr_delete")
            .put("packId", packId).put("storageRoot", storageRoot),
    ))

    fun cancel(packId: String): TinyAsrSupportSnapshot = parseTinyAsrSupport(exchange(
        JSONObject().put("operation", "tinyasr_cancel")
            .put("packId", packId).put("storageRoot", storageRoot),
    ))

    fun download(
        sourceLanguage: String,
        onProgress: (TinyAsrPackEvent) -> Unit,
        onFinished: (TinyAsrPackEvent?, String?) -> Unit,
    ): TinyAsrDownloadCall {
        val lock = Any()
        var cancelled = false
        var handle: Long? = null
        var cancelSentFor: Long? = null
        fun cancelHandle(value: Long) {
            runCatching {
                exchange(JSONObject().put("operation", "tinyasr_cancel")
                    .put("handle", value).put("storageRoot", storageRoot))
            }
        }
        fun deliverProgress(event: TinyAsrPackEvent) = synchronized(lock) {
            if (!cancelled) onProgress(event)
        }
        fun deliverFinished(event: TinyAsrPackEvent?, error: String?) = synchronized(lock) {
            if (!cancelled) onFinished(event, error)
        }
        executor.execute {
            var ownedHandle: Long? = null
            var settled = false
            try {
                if (synchronized(lock) { cancelled }) return@execute
                val network = networkSnapshot()
                if (synchronized(lock) { cancelled }) return@execute
                val created = exchange(JSONObject().put("operation", "tinyasr_prepare")
                    .put("sourceLanguage", sourceLanguage)
                    .put("network", network)
                    .put("storageRoot", storageRoot)).getLong("handle")
                ownedHandle = created
                synchronized(lock) { handle = created }
                while (!synchronized(lock) { cancelled }) {
                    val state = exchange(JSONObject().put("operation", "tinyasr_poll").put("handle", created))
                    val event = parseTinyAsrPackEvent(state.getJSONObject("event"))
                    if (state.getBoolean("finished")) {
                        settled = true
                        deliverFinished(event, event.error)
                        break
                    }
                    deliverProgress(event)
                    sleep(100)
                }
            } catch (error: Exception) {
                deliverFinished(null, tinyAsrErrorCode(error))
            } finally {
                synchronized(lock) { handle = null }
                if (ownedHandle != null && !settled && cancelSentFor != ownedHandle) {
                    cancelHandle(ownedHandle)
                }
            }
        }
        return TinyAsrDownloadCall {
            val current = synchronized(lock) { cancelled = true; handle }
            current?.let {
                synchronized(lock) { cancelSentFor = it }
                cancelHandle(it)
            }
        }
    }

    private companion object {
        val worker: Executor = Executors.newSingleThreadExecutor { action ->
            Thread(action, "mimi-tinyasr-pack").apply { isDaemon = true }
        }
    }
}
