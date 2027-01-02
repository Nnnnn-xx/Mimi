package app.yuxino.mimi.android.provider

import app.yuxino.mimi.android.R
import org.json.JSONObject
import java.io.File
import java.util.Locale
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

internal enum class TinyAsrPackStatus {
    NOT_INSTALLED,
    DOWNLOADING,
    INSTALLED;

    companion object {
        fun parse(value: String?): TinyAsrPackStatus = when (value) {
            "installed" -> INSTALLED
            "downloading" -> DOWNLOADING
            else -> NOT_INSTALLED
        }
    }
}

internal fun tinyAsrStatusResource(status: TinyAsrPackStatus): Int = when (status) {
    TinyAsrPackStatus.INSTALLED -> R.string.speech_tinyasr_pack_installed
    TinyAsrPackStatus.DOWNLOADING -> R.string.speech_tinyasr_pack_downloading
    TinyAsrPackStatus.NOT_INSTALLED -> R.string.speech_tinyasr_pack_not_installed
}

/** Android Language Packs live under the app's files directory, shared with native Rust. */
internal fun tinyAsrStorageRoot(filesDir: File): String =
    File(filesDir, "models/tinyasr").absolutePath

internal data class TinyAsrPack(
    val sourceLanguage: String,
    val packId: String,
    val modelLanguage: String,
    val packSizeBytes: Long,
    val status: TinyAsrPackStatus,
    val downloadedBytes: Long,
    val totalBytes: Long,
    val host: String?,
    val error: String?,
) {
    val installed: Boolean get() = status == TinyAsrPackStatus.INSTALLED
    val downloading: Boolean get() = status == TinyAsrPackStatus.DOWNLOADING
    val notInstalled: Boolean get() = status == TinyAsrPackStatus.NOT_INSTALLED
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
    val status: TinyAsrPackStatus,
    val downloadedBytes: Long,
    val totalBytes: Long,
    val host: String?,
    val error: String?,
    val revision: Long,
) {
    val installed: Boolean get() = status == TinyAsrPackStatus.INSTALLED
    val downloading: Boolean get() = status == TinyAsrPackStatus.DOWNLOADING
    val notInstalled: Boolean get() = status == TinyAsrPackStatus.NOT_INSTALLED
    val progressPercent: Int get() = tinyAsrProgressPercent(downloadedBytes, totalBytes)
}

/** One renderable pack state, built from either a support snapshot or a poll event. */
internal data class TinyAsrPackView(
    val packId: String,
    val status: TinyAsrPackStatus,
    val downloadedBytes: Long,
    val totalBytes: Long,
    val packSizeBytes: Long,
    val host: String?,
    val error: String?,
) {
    val installed: Boolean get() = status == TinyAsrPackStatus.INSTALLED
    val downloading: Boolean get() = status == TinyAsrPackStatus.DOWNLOADING
    val notInstalled: Boolean get() = status == TinyAsrPackStatus.NOT_INSTALLED
    val totalBytesForDisplay: Long get() = if (totalBytes > 0) totalBytes else packSizeBytes
    val progressPercent: Int get() = tinyAsrProgressPercent(downloadedBytes, totalBytesForDisplay)

    companion object {
        fun from(pack: TinyAsrPack) = TinyAsrPackView(
            packId = pack.packId,
            status = pack.status,
            downloadedBytes = pack.downloadedBytes,
            totalBytes = pack.totalBytes,
            packSizeBytes = pack.packSizeBytes,
            host = pack.host,
            error = pack.error,
        )

        fun from(event: TinyAsrPackEvent, packSizeBytes: Long) = TinyAsrPackView(
            packId = event.packId,
            status = event.status,
            downloadedBytes = event.downloadedBytes,
            totalBytes = event.totalBytes,
            packSizeBytes = packSizeBytes,
            host = event.host,
            error = event.error,
        )
    }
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
            status = TinyAsrPackStatus.parse(language.optString("status")),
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
    status = TinyAsrPackStatus.parse(json.optString("status")),
    downloadedBytes = json.optLong("downloadedBytes"),
    totalBytes = json.optLong("totalBytes"),
    host = json.optionalString("host"),
    error = json.optionalString("error"),
    revision = json.optLong("revision"),
)

internal data class TinyAsrPackGroup(
    val packId: String,
    val languages: List<TinyAsrPack>,
) {
    val first: TinyAsrPack get() = languages.first()
    val packSizeBytes: Long get() = first.packSizeBytes
    val status: TinyAsrPackStatus get() = first.status
    val downloadedBytes: Long get() = first.downloadedBytes
    val totalBytes: Long get() = first.totalBytes
    val host: String? get() = first.host
    val error: String? get() = first.error
    val installed: Boolean get() = status == TinyAsrPackStatus.INSTALLED
    val downloading: Boolean get() = status == TinyAsrPackStatus.DOWNLOADING
    val notInstalled: Boolean get() = status == TinyAsrPackStatus.NOT_INSTALLED
    val totalBytesForDisplay: Long get() = if (totalBytes > 0) totalBytes else packSizeBytes
    val progressPercent: Int get() = tinyAsrProgressPercent(downloadedBytes, totalBytesForDisplay)
}

internal fun groupTinyAsrPacks(languages: List<TinyAsrPack>): List<TinyAsrPackGroup> {
    val grouped = LinkedHashMap<String, MutableList<TinyAsrPack>>()
    for (language in languages) {
        grouped.getOrPut(language.packId) { mutableListOf() }.add(language)
    }
    return grouped.map { (packId, packs) -> TinyAsrPackGroup(packId, packs) }
}

/** One Source Language per distinct model language in a pack, for display and search. */
internal fun tinyAsrPackDisplayCodes(group: TinyAsrPackGroup): List<String> {
    val seen = mutableSetOf<String>()
    return group.languages.mapNotNull { language ->
        if (seen.add(language.modelLanguage)) language.sourceLanguage else null
    }
}

internal fun tinyAsrPackMatchesQuery(group: TinyAsrPackGroup, query: String, displayName: (String) -> String): Boolean {
    val terms = query.trim().lowercase().split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (terms.isEmpty()) return true
    val haystack = buildString {
        append(group.packId)
        for (language in group.languages) {
            append(' ').append(language.sourceLanguage)
            append(' ').append(language.modelLanguage)
            append(' ').append(displayName(language.sourceLanguage))
        }
    }.lowercase()
    return terms.all { haystack.contains(it) }
}

internal enum class TinyAsrLanguageAction { SELECT, OPEN_MODELS }

/** A missing or downloading Language Pack is managed in the model manager dialog. */
internal fun tinyAsrLanguageAction(pack: TinyAsrPack?): TinyAsrLanguageAction =
    if (pack != null && !pack.installed) TinyAsrLanguageAction.OPEN_MODELS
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

/** The settings screen holds only a view handle; leaving must not cancel native download work. */
internal class TinyAsrDownloadHandle {
    private var call: TinyAsrDownloadCall? = null
    val attached: Boolean get() = call != null

    fun attach(download: TinyAsrDownloadCall) { call = download }
    fun detachView() { call = null }

    fun cancel(): Boolean {
        val current = call ?: return false
        call = null
        current.cancel()
        return true
    }
}

/** Native pack operations only; all download policy lives in shared Rust. */
internal class TinyAsrPackController(
    private val storageRoot: String,
    private val exchange: (JSONObject) -> JSONObject = NativeRuntimeConfiguration::exchange,
    private val networkSnapshot: () -> JSONObject = NativeRuntimeNetwork::tinyAsrSnapshot,
    private val executor: Executor = worker,
    private val sleep: (Long) -> Unit = { Thread.sleep(it) },
    private val controlExecutor: Executor = controlWorker,
) {
    fun support(): TinyAsrSupportSnapshot = parseTinyAsrSupport(exchange(
        JSONObject().put("operation", "tinyasr_support").put("storageRoot", storageRoot),
    ))

    /** Snapshots run on a control lane so an active download poll never blocks status refresh. */
    fun supportAsync(onResult: (Result<TinyAsrSupportSnapshot>) -> Unit) {
        controlExecutor.execute {
            onResult(runCatching { support() })
        }
    }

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
        if (!active.compareAndSet(false, true)) {
            onFinished(null, "tinyasr_pack_download_busy")
            return TinyAsrDownloadCall {}
        }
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
            try {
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
            } finally {
                active.set(false)
            }
        }
        return TinyAsrDownloadCall {
            val current = synchronized(lock) { cancelled = true; handle }
            current?.let {
                synchronized(lock) { cancelSentFor = it }
                controlExecutor.execute { cancelHandle(it) }
            }
        }
    }

    private companion object {
        val active = AtomicBoolean(false)
        val worker: Executor = Executors.newSingleThreadExecutor { action ->
            Thread(action, "mimi-tinyasr-pack").apply { isDaemon = true }
        }
        val controlWorker: Executor = Executors.newSingleThreadExecutor { action ->
            Thread(action, "mimi-tinyasr-control").apply { isDaemon = true }
        }
    }
}
