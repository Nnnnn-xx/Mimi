package app.yuxino.mimi.android.provider

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files

class TinyAsrJniTest {
    private fun exchange(request: JSONObject) = NativeRuntimeConfiguration.exchange(request)

    @Test fun endpointAndStorageValidationCrossActualJni() {
        assertEquals("https://huggingface.co",
            exchange(JSONObject().put("operation", "tinyasr_endpoint")).getString("endpoint"))
        for (badRoot in listOf("relative/path", "")) {
            assertEquals("tinyasr_invalid_request", assertThrows(IllegalArgumentException::class.java) {
                exchange(JSONObject().put("operation", "tinyasr_support").put("storageRoot", badRoot))
            }.message)
        }
        assertEquals("tinyasr_invalid_request", assertThrows(IllegalArgumentException::class.java) {
            exchange(JSONObject().put("operation", "tinyasr_poll").put("handle", Long.MAX_VALUE))
        }.message)
    }

    @Test fun storageRootInitializesTheSharedManagerAndExposesPackOperationsAcrossJni() {
        val root = Files.createTempDirectory("mimi-tinyasr-android-jni").resolve("models/tinyasr").toString()
        try {
            val support = exchange(JSONObject().put("operation", "tinyasr_support").put("storageRoot", root))
            assertEquals(true, support.getBoolean("available"))
            val languages = support.getJSONArray("languages")
            assertEquals(85, languages.length())
            val parsed = (0 until languages.length()).map { languages.getJSONObject(it) }
            val automatic = parsed.single { it.getString("sourceLanguage") == "auto" }
            assertEquals("tinylid", automatic.getString("packId"))
            assertEquals("not_installed", automatic.getString("status"))
            val english = parsed.single { it.getString("sourceLanguage") == "en" }
            assertEquals("en-es-it-pt", english.getString("packId"))
            assertEquals("not_installed", english.getString("status"))
            assertFalse(english.getBoolean("installed"))

            assertEquals("tinyasr_pack_unknown", assertThrows(IllegalArgumentException::class.java) {
                exchange(JSONObject().put("operation", "tinyasr_delete")
                    .put("packId", "missing").put("storageRoot", root))
            }.message)
            assertEquals("native_network_invalid", assertThrows(IllegalArgumentException::class.java) {
                exchange(JSONObject().put("operation", "tinyasr_prepare")
                    .put("sourceLanguage", "en")
                    .put("network", JSONObject().put("proxy", JSONObject().put("mode", "direct"))
                        .put("trustRoots", JSONArray()))
                    .put("storageRoot", root))
            }.message)
        } finally {
            runCatching { java.io.File(root).parentFile?.parentFile?.deleteRecursively() }
        }
    }
}
