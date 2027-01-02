package app.yuxino.mimi.android.provider

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.Executor

class TinyAsrPacksTest {
    private class QueuedExecutor : Executor {
        lateinit var task: Runnable
        override fun execute(command: Runnable) { task = command }
    }

    private fun language(
        source: String,
        packId: String,
        status: String,
        size: Long = 32_201_841 + 1_936_861,
        downloaded: Long = 0,
        total: Long = 0,
        host: String? = null,
        error: String? = null,
    ) = JSONObject().put("sourceLanguage", source).put("packId", packId)
        .put("modelLanguage", source).put("packSizeBytes", size).put("status", status)
        .put("installed", status == "installed").put("downloading", status == "downloading")
        .put("downloadedBytes", downloaded).put("totalBytes", total)
        .apply {
            if (host != null) put("host", host)
            if (error != null) put("error", error)
        }

    private fun support(vararg languages: JSONObject) = JSONObject()
        .put("available", true).put("revision", 3).put("languages", JSONArray(languages.toList()))

    private fun event(
        packId: String = "en-es-it-pt",
        status: String,
        downloaded: Long,
        total: Long,
        host: String? = null,
        error: String? = null,
    ) = JSONObject().put("packId", packId).put("status", status)
        .put("downloadedBytes", downloaded).put("totalBytes", total).put("revision", 3)
        .apply {
            if (host != null) put("host", host)
            if (error != null) put("error", error)
        }

    @Test fun parsesSupportStatusProgressHostAndErrors() {
        val parsed = parseTinyAsrSupport(support(
            language("en", "en-es-it-pt", "installed", host = "huggingface.co"),
            language("zh", "zh", "downloading", downloaded = 15_728_640, total = 35_000_000, host = "hf-mirror.com"),
            language("ja", "ja", "not_installed", error = "tinyasr_pack_checksum_mismatch"),
        ))
        assertTrue(parsed.available)
        assertEquals(3, parsed.revision)
        val english = parsed.forSource("en")!!
        assertTrue(english.installed)
        assertFalse(english.downloading)
        assertEquals("huggingface.co", english.host)
        assertNull(english.error)
        assertEquals("en-es-it-pt", parsed.forPack("en-es-it-pt")!!.packId)
        assertTrue(parsed.forSource("ko") == null)

        val chinese = parsed.forSource("zh")!!
        assertTrue(chinese.downloading)
        assertEquals(44, chinese.progressPercent)
        assertEquals("hf-mirror.com", chinese.host)
        val japanese = parsed.forSource("ja")!!
        assertTrue(japanese.notInstalled)
        assertEquals("tinyasr_pack_checksum_mismatch", japanese.error)
        assertEquals(100, TinyAsrPack("", "", "", 10, TinyAsrPackStatus.DOWNLOADING, 11, 10, null, null).progressPercent)
        assertEquals(0, TinyAsrPack("", "", "", 0, TinyAsrPackStatus.DOWNLOADING, 0, 0, null, null).progressPercent)
        assertEquals("32.2 MB", formatTinyAsrBytes(33_800_000))

        val polled = parseTinyAsrPackEvent(event("en-es-it-pt", "downloading", 1_048_576, 2_097_152, "hf-mirror.com"))
        assertEquals(50, polled.progressPercent)
        assertTrue(polled.downloading)
        assertNull(polled.error)

        assertEquals(TinyAsrPackStatus.INSTALLED, english.status)
        assertEquals(TinyAsrPackStatus.DOWNLOADING, chinese.status)
        assertEquals(TinyAsrPackStatus.NOT_INSTALLED, japanese.status)
        assertEquals(TinyAsrPackStatus.NOT_INSTALLED, TinyAsrPackStatus.parse("unknown"))
        val view = TinyAsrPackView.from(polled, 4_000_000)
        assertEquals(TinyAsrPackStatus.DOWNLOADING, view.status)
        assertEquals("en-es-it-pt", view.packId)
        assertEquals(50, view.progressPercent)
        assertEquals("hf-mirror.com", view.host)
        assertEquals(tinyAsrStatusResource(TinyAsrPackStatus.INSTALLED), app.yuxino.mimi.android.R.string.speech_tinyasr_pack_installed)
        assertEquals(tinyAsrStatusResource(TinyAsrPackStatus.DOWNLOADING), app.yuxino.mimi.android.R.string.speech_tinyasr_pack_downloading)
        assertEquals(tinyAsrStatusResource(TinyAsrPackStatus.NOT_INSTALLED), app.yuxino.mimi.android.R.string.speech_tinyasr_pack_not_installed)
        val installedView = TinyAsrPackView.from(english)
        assertTrue(installedView.installed)
        assertFalse(installedView.downloading)
        assertFalse(installedView.notInstalled)
    }

    @Test fun languagePickerMarksMissingPacksAndDirectsToModelsWithoutAutomaticDownload() {
        val missing = parseTinyAsrSupport(support(language("en", "en-es-it-pt", "not_installed")))
            .forSource("en")!!
        assertEquals(TinyAsrLanguageAction.OPEN_MODELS, tinyAsrLanguageAction(missing))
        val downloading = parseTinyAsrSupport(support(language("en", "en-es-it-pt", "downloading")))
            .forSource("en")!!
        assertEquals(TinyAsrLanguageAction.OPEN_MODELS, tinyAsrLanguageAction(downloading))
        val installed = parseTinyAsrSupport(support(language("en", "en-es-it-pt", "installed")))
            .forSource("en")!!
        assertEquals(TinyAsrLanguageAction.SELECT, tinyAsrLanguageAction(installed))
        assertEquals(TinyAsrLanguageAction.SELECT, tinyAsrLanguageAction(null))
    }

    @Test fun packsGroupByPackIdAndSearchMatchesLanguages() {
        val chinese = parseTinyAsrSupport(support(language("zh", "zh", "not_installed"))).languages.first()
        val english = parseTinyAsrSupport(support(language("en", "en-es-it-pt", "downloading"))).languages.first()
        val british = english.copy(sourceLanguage = "en-GB", modelLanguage = "en")
        val spanish = english.copy(sourceLanguage = "es", modelLanguage = "es")
        val groups = groupTinyAsrPacks(listOf(chinese, english, british, spanish))
        assertEquals(listOf("zh", "en-es-it-pt"), groups.map { it.packId })
        val multi = groups[1]
        assertEquals(listOf("en", "es"), tinyAsrPackDisplayCodes(multi))
        assertTrue(tinyAsrPackMatchesQuery(multi, "", { it }))
        assertTrue(tinyAsrPackMatchesQuery(multi, "spanish", { if (it == "es") "Spanish" else "English" }))
        assertTrue(tinyAsrPackMatchesQuery(multi, "en-es-it-pt", { it }))
        assertFalse(tinyAsrPackMatchesQuery(multi, "japanese", { it }))
    }

    @Test fun detachingTheSettingsViewNeverCancelsTheNativeDownload() {
        var cancelled = false
        val handle = TinyAsrDownloadHandle()
        handle.attach(TinyAsrDownloadCall { cancelled = true })
        assertTrue(handle.attached)
        handle.detachView()
        assertFalse(handle.attached)
        assertFalse(cancelled)
        assertFalse(handle.cancel())
        assertFalse(cancelled)
        handle.attach(TinyAsrDownloadCall { cancelled = true })
        assertTrue(handle.cancel())
        assertTrue(cancelled)
    }

    @Test fun errorCodesMapToStableUserFacingKinds() {
        assertEquals("tinyasr_pack_download_failed", tinyAsrErrorCode(IllegalArgumentException("secret path /data/user")))
        assertEquals("tinyasr_pack_download_busy", tinyAsrErrorCode(IllegalArgumentException("tinyasr_pack_download_busy")))
        assertEquals(TinyAsrErrorKind.CHECKSUM, tinyAsrErrorKind("tinyasr_pack_checksum_mismatch"))
        assertEquals(TinyAsrErrorKind.CHECKSUM, tinyAsrErrorKind("tinyasr_pack_invalid_gzip"))
        assertEquals(TinyAsrErrorKind.BUSY, tinyAsrErrorKind("tinyasr_pack_download_busy"))
        assertEquals(TinyAsrErrorKind.BUSY, tinyAsrErrorKind("tinyasr_pack_downloading"))
        assertEquals(TinyAsrErrorKind.UNSUPPORTED, tinyAsrErrorKind("tinyasr_language_unsupported"))
        assertEquals(TinyAsrErrorKind.GENERIC, tinyAsrErrorKind("tinyasr_pack_install_failed"))
        assertEquals(TinyAsrErrorKind.GENERIC, tinyAsrErrorKind(null))
    }

    @Test fun supportDeleteAndCancelSendTheAndroidStorageRoot() {
        val requests = mutableListOf<JSONObject>()
        val controller = TinyAsrPackController("/data/user/0/app/files/models/tinyasr", exchange = { request ->
            requests += JSONObject(request.toString())
            when (request.getString("operation")) {
                "tinyasr_support" -> support(language("en", "en-es-it-pt", "installed", host = "huggingface.co"))
                "tinyasr_delete", "tinyasr_cancel" ->
                    support(language("en", "en-es-it-pt", "not_installed"))
                else -> error("unexpected operation")
            }
        }, networkSnapshot = { error("no network read") }, executor = Executor { it.run() })
        val loaded = controller.support()
        assertTrue(loaded.forSource("en")!!.installed)
        val deleted = controller.delete("en-es-it-pt")
        assertTrue(deleted.forSource("en")!!.notInstalled)
        val cancelled = controller.cancel("en-es-it-pt")
        assertTrue(cancelled.forSource("en")!!.notInstalled)
        assertEquals(listOf("tinyasr_support", "tinyasr_delete", "tinyasr_cancel"), requests.map { it.getString("operation") })
        for (request in requests) assertEquals("/data/user/0/app/files/models/tinyasr", request.getString("storageRoot"))
        assertEquals("en-es-it-pt", requests[1].getString("packId"))
        assertEquals("en-es-it-pt", requests[2].getString("packId"))
    }

    @Test fun supportAsyncRunsOnTheControlExecutorAndReportsFailure() {
        val control = QueuedExecutor()
        var fail = false
        val controller = TinyAsrPackController("/data/files/models/tinyasr", exchange = { request ->
            assertEquals("tinyasr_support", request.getString("operation"))
            if (fail) throw IllegalArgumentException("native_offline")
            support(language("en", "en-es-it-pt", "installed"))
        }, networkSnapshot = { error("no network read") },
            executor = Executor { error("download lane must stay idle") },
            controlExecutor = control)
        var result: Result<TinyAsrSupportSnapshot>? = null
        controller.supportAsync { result = it }
        assertNull(result)
        control.task.run()
        assertTrue(result!!.getOrThrow().forSource("en")!!.installed)

        fail = true
        result = null
        controller.supportAsync { result = it }
        control.task.run()
        assertTrue(result!!.isFailure)
    }

    @Test fun downloadPollDeliversProgressHostAndFinishedWithoutCancellingConsumedHandle() {
        val requests = mutableListOf<JSONObject>()
        var networkRead = 0
        var polls = 0
        val network = JSONObject().put("proxy", JSONObject().put("mode", "direct"))
        val controller = TinyAsrPackController("/data/files/models/tinyasr", exchange = { request ->
            requests += JSONObject(request.toString())
            when (request.getString("operation")) {
                "tinyasr_prepare" -> JSONObject().put("handle", 7L)
                "tinyasr_poll" -> {
                    assertEquals(7L, request.getLong("handle"))
                    polls += 1
                    if (polls < 3) {
                        JSONObject().put("finished", false).put("event",
                            event(status = "downloading", downloaded = 1_000_000L * polls, total = 4_000_000, host = "hf-mirror.com"))
                    } else {
                        JSONObject().put("finished", true).put("event",
                            event(status = "installed", downloaded = 4_000_000, total = 4_000_000, host = "huggingface.co"))
                    }
                }
                else -> error("unexpected operation ${request.getString("operation")}")
            }
        }, networkSnapshot = { networkRead += 1; network }, executor = Executor { it.run() }, sleep = {})
        val progress = mutableListOf<TinyAsrPackEvent>()
        var finished: TinyAsrPackEvent? = null
        var errorCode: String? = "unset"
        controller.download("en", progress::add) { pack, error -> finished = pack; errorCode = error }
        assertEquals(1, networkRead)
        assertEquals(listOf("tinyasr_prepare", "tinyasr_poll", "tinyasr_poll", "tinyasr_poll"), requests.map { it.getString("operation") })
        val prepare = requests.first()
        assertEquals("en", prepare.getString("sourceLanguage"))
        assertEquals(network.toString(), prepare.getJSONObject("network").toString())
        assertEquals("/data/files/models/tinyasr", prepare.getString("storageRoot"))
        assertEquals(listOf(25, 50), progress.map { it.progressPercent })
        assertEquals("hf-mirror.com", progress.last().host)
        assertTrue(finished!!.installed)
        assertEquals("huggingface.co", finished!!.host)
        assertNull(errorCode)
    }

    @Test fun finishedFailureDeliversTheNativeErrorCode() {
        val controller = TinyAsrPackController("/data/files/models/tinyasr", exchange = { request ->
            when (request.getString("operation")) {
                "tinyasr_prepare" -> JSONObject().put("handle", 8L)
                "tinyasr_poll" -> JSONObject().put("finished", true).put("event",
                    event(status = "not_installed", downloaded = 100, total = 100, error = "tinyasr_pack_checksum_mismatch"))
                else -> error("unexpected operation")
            }
        }, networkSnapshot = { JSONObject() }, executor = Executor { it.run() }, sleep = {})
        var finished: TinyAsrPackEvent? = null
        var errorCode: String? = null
        controller.download("en", { fail("no progress expected") }) { pack, error -> finished = pack; errorCode = error }
        assertTrue(finished!!.notInstalled)
        assertEquals("tinyasr_pack_checksum_mismatch", errorCode)
    }

    @Test fun cancelledQueuedDownloadNeverReadsNetworkOrCrossesJni() {
        val executor = QueuedExecutor()
        val controller = TinyAsrPackController("/data/files/models/tinyasr",
            exchange = { error("cancelled download crossed JNI") },
            networkSnapshot = { error("cancelled download read trust") }, executor = executor)
        val call = controller.download("en", { fail("cancelled progress delivered") }) { _, _ -> fail("cancelled finish delivered") }
        call.cancel()
        executor.task.run()
    }

    @Test fun cancellationDuringPrepareCreationReleasesTheHandleWithoutPolling() {
        val executor = QueuedExecutor()
        val operations = mutableListOf<String>()
        lateinit var call: TinyAsrDownloadCall
        val controller = TinyAsrPackController("/data/files/models/tinyasr", exchange = { request ->
            val operation = request.getString("operation")
            operations += operation
            when (operation) {
                "tinyasr_prepare" -> { call.cancel(); JSONObject().put("handle", 43L) }
                "tinyasr_cancel" -> { assertEquals(43L, request.getLong("handle")); JSONObject() }
                else -> error("cancelled creation was polled")
            }
        }, networkSnapshot = { JSONObject() }, executor = executor, sleep = {})
        call = controller.download("en", { fail("cancelled progress delivered") }) { _, _ -> fail("cancelled finish delivered") }
        executor.task.run()
        assertEquals(listOf("tinyasr_prepare", "tinyasr_cancel"), operations)
    }

    @Test fun cancellationDuringPollSuppressesLateDeliveryAndCancelsOnce() {
        val executor = QueuedExecutor()
        val operations = mutableListOf<String>()
        lateinit var call: TinyAsrDownloadCall
        val controller = TinyAsrPackController("/data/files/models/tinyasr", exchange = { request ->
            val operation = request.getString("operation")
            operations += operation
            when (operation) {
                "tinyasr_prepare" -> JSONObject().put("handle", 44L)
                "tinyasr_poll" -> {
                    call.cancel()
                    JSONObject().put("finished", true).put("event",
                        event(status = "installed", downloaded = 1, total = 1))
                }
                "tinyasr_cancel" -> { assertEquals(44L, request.getLong("handle")); JSONObject() }
                else -> error("unexpected operation")
            }
        }, networkSnapshot = { JSONObject() }, executor = executor, sleep = {},
            controlExecutor = Executor { it.run() })
        call = controller.download("en", { fail("cancelled progress delivered") }) { _, _ -> fail("cancelled finish delivered") }
        executor.task.run()
        assertEquals(listOf("tinyasr_prepare", "tinyasr_poll", "tinyasr_cancel"), operations)
    }

    @Test fun cancellationBetweenPollsCancelsTheHandleAndSuppressesLateResult() {
        val executor = QueuedExecutor()
        val operations = mutableListOf<String>()
        lateinit var call: TinyAsrDownloadCall
        val progress = mutableListOf<TinyAsrPackEvent>()
        val controller = TinyAsrPackController("/data/files/models/tinyasr", exchange = { request ->
            val operation = request.getString("operation")
            operations += operation
            when (operation) {
                "tinyasr_prepare" -> JSONObject().put("handle", 45L)
                "tinyasr_poll" -> JSONObject().put("finished", false).put("event",
                    event(status = "downloading", downloaded = 1, total = 10))
                "tinyasr_cancel" -> { assertEquals(45L, request.getLong("handle")); JSONObject() }
                else -> error("unexpected operation")
            }
        }, networkSnapshot = { JSONObject() }, executor = executor, sleep = { call.cancel() },
            controlExecutor = Executor { it.run() })
        call = controller.download("en", progress::add) { _, _ -> fail("cancelled finish delivered") }
        executor.task.run()
        assertEquals(listOf("tinyasr_prepare", "tinyasr_poll", "tinyasr_cancel"), operations)
        assertEquals(1, progress.size)
    }

    @Test fun cancelRunsNativeCancelOnTheControlExecutorInsteadOfTheCaller() {
        val control = QueuedExecutor()
        val executor = QueuedExecutor()
        val operations = mutableListOf<String>()
        lateinit var call: TinyAsrDownloadCall
        val controller = TinyAsrPackController("/data/files/models/tinyasr", exchange = { request ->
            val operation = request.getString("operation")
            operations += operation
            when (operation) {
                "tinyasr_prepare" -> JSONObject().put("handle", 46L)
                "tinyasr_poll" -> {
                    call.cancel()
                    JSONObject().put("finished", true).put("event",
                        event(status = "installed", downloaded = 1, total = 1))
                }
                "tinyasr_cancel" -> { assertEquals(46L, request.getLong("handle")); JSONObject() }
                else -> error("unexpected operation")
            }
        }, networkSnapshot = { JSONObject() }, executor = executor, sleep = {},
            controlExecutor = control)
        call = controller.download("en", { fail("cancelled progress delivered") }) { _, _ -> fail("cancelled finish delivered") }
        executor.task.run()
        assertEquals(listOf("tinyasr_prepare", "tinyasr_poll"), operations)
        control.task.run()
        assertEquals(listOf("tinyasr_prepare", "tinyasr_poll", "tinyasr_cancel"), operations)
    }

    @Test fun secondDownloadReportsBusyWithoutBlockingBehindTheActiveOne() {
        val firstExecutor = QueuedExecutor()
        val first = TinyAsrPackController("/data/files/models/tinyasr",
            exchange = { error("queued download crossed JNI") },
            networkSnapshot = { JSONObject() }, executor = firstExecutor)
        val firstCall = first.download("en", { fail("cancelled progress delivered") }) { _, _ -> fail("cancelled finish delivered") }
        firstCall.cancel()
        var busyError: String? = null
        val second = TinyAsrPackController("/data/files/models/tinyasr",
            exchange = { error("busy download crossed JNI") },
            networkSnapshot = { error("busy download read network") },
            executor = Executor { error("busy download was queued") })
        second.download("zh", { fail("busy download delivered progress") }) { pack, error ->
            assertNull(pack)
            busyError = error
        }
        assertEquals("tinyasr_pack_download_busy", busyError)
        firstExecutor.task.run()
    }

    @Test fun nativeCreationErrorIsReportedWithoutLeakingRawMessages() {
        val controller = TinyAsrPackController("/data/files/models/tinyasr", exchange = { request ->
            when (request.getString("operation")) {
                "tinyasr_prepare" -> throw IllegalArgumentException("tinyasr_pack_download_busy")
                else -> error("unexpected operation")
            }
        }, networkSnapshot = { JSONObject() }, executor = Executor { it.run() }, sleep = {})
        var finished: TinyAsrPackEvent? = null
        var errorCode: String? = null
        controller.download("en", { fail("no progress expected") }) { pack, error -> finished = pack; errorCode = error }
        assertNull(finished)
        assertEquals("tinyasr_pack_download_busy", errorCode)
    }
}
