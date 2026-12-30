//! TinyAsr recognition adapter. This initial slice owns only the explicit
//! missing-pack refusal; streaming recognition runs through `tinyasr::Session`
//! once installed packs are supported.

use super::recognition_client::RecognitionClientError;
use crate::clients::transport::provider_events::ProviderEventSender;
use crate::core::audio::pending_pcm::PendingPcmGate;
use crate::core::models::SourceLanguage;
use crate::core::protocols::realtime::live_translate::LiveTranslateServerEvent;
use crate::tinyasr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Inner {
    source: SourceLanguage,
    sender: Mutex<Option<ProviderEventSender>>,
    failure: Mutex<Option<&'static str>>,
}

#[derive(Clone)]
pub struct TinyAsrClient {
    inner: Arc<Inner>,
}

impl TinyAsrClient {
    pub fn new(source: SourceLanguage) -> Self {
        Self {
            inner: Arc::new(Inner {
                source,
                sender: Mutex::new(None),
                failure: Mutex::new(None),
            }),
        }
    }

    pub fn set_event_sender(&self, sender: ProviderEventSender) {
        *self.inner.sender.lock().unwrap() = Some(sender);
    }

    pub async fn connect(&self) -> Result<(), RecognitionClientError> {
        // Starting never downloads a pack and never substitutes another provider.
        let result: Result<(), String> = tinyasr::require_installed_source(self.inner.source)
            .and_then(|language| {
                if tinyasr::pack(&language.pack_id)
                    .is_some_and(|pack| pack.covers(&language.model_language))
                {
                    // Streaming recognition is not part of this slice; an installed
                    // pack still fails explicitly instead of falling back.
                    Err("tinyasr_recognition_unavailable".to_string())
                } else {
                    Err("tinyasr_language_unsupported".to_string())
                }
            });
        if let Err(label) = result {
            let label: &'static str = match label.as_str() {
                "tinyasr_pack_not_installed" => "tinyasr_pack_not_installed",
                "tinyasr_pack_downloading" => "tinyasr_pack_downloading",
                "tinyasr_language_unsupported" => "tinyasr_language_unsupported",
                _ => "tinyasr_recognition_unavailable",
            };
            *self.inner.failure.lock().unwrap() = Some(label);
            if let Some(sender) = &*self.inner.sender.lock().unwrap() {
                let _ = sender.send(LiveTranslateServerEvent::Error {
                    code: label.to_owned(),
                    message: label.to_owned(),
                });
            }
            return Err(RecognitionClientError::TinyAsr(label.to_owned()));
        }
        Ok(())
    }

    pub async fn connect_for_probe(&self) -> Result<(), RecognitionClientError> {
        self.connect().await
    }

    fn failure_error(&self) -> RecognitionClientError {
        let label = self
            .inner
            .failure
            .lock()
            .unwrap()
            .unwrap_or("tinyasr_not_connected");
        RecognitionClientError::TinyAsr(label.to_owned())
    }

    pub async fn send_audio(&self, _pcm: &[u8]) -> Result<(), RecognitionClientError> {
        Err(self.failure_error())
    }

    pub async fn ping(&self, _timeout: Duration) -> Result<(), RecognitionClientError> {
        Err(self.failure_error())
    }

    pub async fn finish(&self, _timeout: Duration) {}

    pub async fn disconnect(&self) {}

    pub fn set_network(
        &mut self,
        _network: crate::clients::transport::provider_network::ProviderNetwork,
    ) -> Result<(), crate::clients::transport::provider_network::ProviderNetworkError> {
        Ok(())
    }

    pub fn set_audio_pending_gate(&self, _gate: PendingPcmGate) {}

    pub fn clear_content(&self) -> u64 {
        self.inner
            .sender
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, ProviderEventSender::advance_content_revision)
    }

    pub fn content_revision(&self) -> u64 {
        self.inner
            .sender
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, ProviderEventSender::content_revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_pack_is_refused_without_download_or_fallback() {
        let client = TinyAsrClient::new(SourceLanguage::English);
        let error = client.connect().await.unwrap_err();
        assert!(matches!(
            &error,
            RecognitionClientError::TinyAsr(label) if label == "tinyasr_pack_not_installed"
        ));
        assert!(error.is_invalid_configuration());
        assert!(!error.is_missing_credentials());
        assert!(matches!(
            client.send_audio(&[0, 0]).await,
            Err(RecognitionClientError::TinyAsr(label)) if label == "tinyasr_pack_not_installed"
        ));
    }

    #[tokio::test]
    async fn standalone_factory_refuses_missing_pack_without_fallback() {
        use crate::clients::recognition::recognition_client::RecognitionClient;
        use crate::core::models::TargetLanguage;
        use crate::core::services::configuration::LiveTranslationConfiguration;
        use crate::core::services::credentials::ProviderCredentials;
        use crate::core::services::provider::ProviderKind;
        let configuration = LiveTranslationConfiguration::with_credentials(
            ProviderKind::TinyAsr,
            ProviderCredentials::TinyAsr,
            SourceLanguage::English,
            TargetLanguage::Original,
            crate::core::models::TranslationMode::Turbo,
        )
        .validated()
        .unwrap();
        assert_eq!(configuration.provider, ProviderKind::TinyAsr);
        let client = RecognitionClient::standalone(&configuration).unwrap();
        assert!(matches!(client, RecognitionClient::TinyAsr(_)));
        assert!(matches!(
            client.connect("task").await,
            Err(RecognitionClientError::TinyAsr(label)) if label == "tinyasr_pack_not_installed"
        ));
    }

    #[tokio::test]
    async fn unmapped_source_is_refused_as_unsupported() {
        let client = TinyAsrClient::new(SourceLanguage::Filipino);
        assert!(matches!(
            client.connect().await,
            Err(RecognitionClientError::TinyAsr(label)) if label == "tinyasr_language_unsupported"
        ));
    }

    #[tokio::test]
    async fn connect_failure_publishes_a_content_free_error_event() {
        let client = TinyAsrClient::new(SourceLanguage::English);
        let (sender, mut receiver) =
            crate::clients::transport::provider_events::provider_event_channel();
        client.set_event_sender(sender);
        assert!(client.connect().await.is_err());
        let event = receiver.try_recv().unwrap();
        assert!(matches!(
            event,
            LiveTranslateServerEvent::Error { code, message }
                if code == "tinyasr_pack_not_installed" && message == "tinyasr_pack_not_installed"
        ));
    }
}
