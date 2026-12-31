package app.yuxino.mimi.android.capture

import app.yuxino.mimi.android.R
import app.yuxino.mimi.android.provider.CREDENTIAL_AUTHENTICATION_FAILED
import org.junit.Assert.*
import org.junit.Test

class ProviderErrorFeedbackTest {
    @Test fun sharedFailuresKeepRemediesDistinctAndRejectUnrecognizedDetail() {
        for ((code, message) in mapOf(
            "provider_permission_denied" to R.string.provider_permission_denied,
            "provider_region_unsupported" to R.string.provider_region_unsupported,
            "provider_model_unavailable" to R.string.provider_model_unavailable,
            "provider_timeout" to R.string.provider_timeout,
            "provider_unreachable" to R.string.provider_unreachable,
            "translation_quota_exhausted" to R.string.speech_quota_exhausted,
            "translation_rate_limited" to R.string.speech_rate_limited,
        )) {
            assertEquals(message, providerErrorMessageResource(code))
            assertEquals(R.string.capture_failed, providerErrorMessageResource("$code: detail"))
        }
    }

    @Test fun scribeFailuresKeepAccountPolicySeparateFromAuthentication() {
        for ((code, message) in mapOf(
            "openrouter_scribe_permission_denied" to R.string.openrouter_scribe_permission_denied,
            "openrouter_scribe_quota_exhausted" to R.string.openrouter_scribe_quota_exhausted,
            "openrouter_scribe_rate_limited" to R.string.openrouter_scribe_rate_limited,
            "openrouter_scribe_retry_later" to R.string.openrouter_scribe_rate_limited,
        )) {
            assertEquals(message, providerErrorMessageResource(code))
            assertEquals(R.string.capture_failed, providerErrorMessageResource("$code: private"))
        }
    }

    @Test fun tencentFailuresExplainTheRequiredAccountOrConfigurationAction() {
        for ((code, message) in mapOf(
            "tencent_configuration_rejected" to R.string.tencent_configuration_rejected,
            "tencent_service_activation_required" to R.string.tencent_service_activation_required,
            "tencent_quota_exhausted" to R.string.tencent_quota_exhausted,
            "tencent_capacity_exceeded" to R.string.tencent_capacity_exceeded,
            "tencent_provider_rejected" to R.string.tencent_provider_rejected,
        )) assertEquals(message, providerErrorMessageResource(code))
    }

    @Test fun nativeAuthenticationFailureGivesAnActionableCredentialMessage() {
        assertEquals(R.string.service_authentication_failed, providerErrorMessageResource(CREDENTIAL_AUTHENTICATION_FAILED))
    }

    @Test fun tinyAsrFailuresKeepPackAndRecognitionRemedies() {
        for ((code, message) in mapOf(
            "tinyasr_pack_not_installed" to R.string.speech_tinyasr_assets_missing,
            "tinyasr_pack_downloading" to R.string.speech_tinyasr_pack_downloading,
            "tinyasr_language_unsupported" to R.string.speech_tinyasr_language_unsupported,
            "tinyasr_translation_language_unsupported" to R.string.speech_tinyasr_translation_language_unsupported,
            "tinyasr_recognition_unavailable" to R.string.speech_tinyasr_recognition_failed,
        )) {
            assertEquals(message, providerErrorMessageResource(code))
            assertEquals(R.string.capture_failed, providerErrorMessageResource("$code: private"))
        }
        for (code in listOf("tinyasr_pack_not_installed", "tinyasr_pack_downloading", "tinyasr_recognition_unavailable")) {
            assertTrue(tinyAsrErrorOpensSettings(code))
        }
        for (code in listOf("tinyasr_language_unsupported", "provider_timeout", "tinyasr_pack_not_installed: detail")) {
            assertFalse(tinyAsrErrorOpensSettings(code))
        }
    }

    @Test fun networkFailuresAndUnrecognizedProviderLabelsStaySanitized() {
        for (code in listOf("", "transport_error", "provider_error", "private-provider-message", "credential_authentication_failed: private-token")) {
            assertEquals(R.string.capture_failed, providerErrorMessageResource(code))
        }
    }
}
