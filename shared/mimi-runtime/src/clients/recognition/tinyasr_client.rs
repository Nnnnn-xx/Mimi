//! Native TinyAsr streaming recognition adapter. Each Audio Source lane owns
//! one `tinyasr::Session` on a dedicated OS thread; loaded read-only models are
//! shared per Language Pack through reference counting. Only bounded sentence
//! identities and content-free error labels leave this module; recognized text
//! travels exclusively through the shared preview/final event lanes.

use super::recognition_client::RecognitionClientError;
use crate::clients::transport::provider_events::ProviderEventSender;
use crate::core::audio::pending_pcm::PendingPcmGate;
use crate::core::models::SourceLanguage;
use crate::core::protocols::realtime::live_translate::LiveTranslateServerEvent;
use crate::tinyasr as tinyasr_catalog;
use crate::tinyasr::InstalledPack;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;
use tinyasr::{Event, Models, Options, Session, Word};

struct Inner {
    source: SourceLanguage,
    sender: Mutex<Option<ProviderEventSender>>,
    failure: Mutex<Option<&'static str>>,
    lifecycle: tokio::sync::Mutex<Lifecycle>,
    generation: AtomicU64,
    content_generation: AtomicU64,
    connected: AtomicBool,
    finishing: AtomicBool,
    runtime: Arc<ScribeRuntime>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(worker) = self.lifecycle.get_mut().worker.take() {
            let _ = worker.commands.send(Command::Stop);
        }
    }
}

#[derive(Clone)]
pub struct TinyAsrClient {
    inner: Arc<Inner>,
}

impl TinyAsrClient {
    pub fn new(source: SourceLanguage) -> Self {
        Self::with_runtime(source, system_runtime())
    }

    fn with_runtime(source: SourceLanguage, runtime: Arc<ScribeRuntime>) -> Self {
        Self {
            inner: Arc::new(Inner {
                source,
                sender: Mutex::new(None),
                failure: Mutex::new(None),
                lifecycle: tokio::sync::Mutex::new(Lifecycle::default()),
                generation: AtomicU64::new(0),
                content_generation: AtomicU64::new(0),
                connected: AtomicBool::new(false),
                finishing: AtomicBool::new(false),
                runtime,
            }),
        }
    }

    #[cfg(test)]
    fn with_runtime_for_test(source: SourceLanguage, runtime: Arc<ScribeRuntime>) -> Self {
        Self::with_runtime(source, runtime)
    }

    pub fn set_event_sender(&self, sender: ProviderEventSender) {
        *self.inner.sender.lock().unwrap() = Some(sender);
    }

    pub async fn connect(&self) -> Result<(), RecognitionClientError> {
        self.disconnect().await;
        let generation = self.inner.generation.load(Ordering::SeqCst);
        match self.start(generation).await {
            Ok(()) => Ok(()),
            Err(label) => {
                *self.inner.failure.lock().unwrap() = Some(label);
                if let Some(sender) = self.inner.sender.lock().unwrap().clone() {
                    let _ = sender.send(error_event(label));
                }
                Err(RecognitionClientError::TinyAsr(label.to_owned()))
            }
        }
    }

    async fn start(&self, generation: u64) -> Result<(), &'static str> {
        let source = self.inner.source;
        let mapping = tinyasr_catalog::mapping(source).ok_or("tinyasr_language_unsupported")?;
        let pack = self
            .inner
            .runtime
            .backend
            .resolve_pack(source)
            .map_err(|label| label_from_str(&label))?;
        let models = self
            .inner
            .runtime
            .shared_models(mapping.pack_id, &pack)
            .await
            .map_err(|label| label_from_str(&label))?;
        if !model_has_language(&models.langs(), mapping.model_language) {
            return Err("tinyasr_language_unsupported");
        }
        if self.inner.generation.load(Ordering::SeqCst) != generation {
            return Err(NOT_CONNECTED);
        }

        let (commands_tx, commands_rx) = std::sync::mpsc::channel();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let weak = Arc::downgrade(&self.inner);
        let lang = mapping.model_language.to_owned();
        let join = std::thread::Builder::new()
            .name("mimi-tinyasr".to_string())
            .spawn(move || {
                worker_main(
                    weak,
                    models,
                    lang,
                    commands_rx,
                    generation,
                    ready_tx,
                    done_tx,
                )
            })
            .map_err(|_| RECOGNITION_UNAVAILABLE)?;

        let ready = ready_rx.await.map_err(|_| RECOGNITION_UNAVAILABLE)?;
        if let Err(label) = ready {
            let _ = join.join();
            return Err(label);
        }

        let mut lifecycle = self.inner.lifecycle.lock().await;
        if self.inner.generation.load(Ordering::SeqCst) != generation {
            let _ = commands_tx.send(Command::Stop);
            return Err(NOT_CONNECTED);
        }
        self.inner.content_generation.store(0, Ordering::SeqCst);
        self.inner.finishing.store(false, Ordering::SeqCst);
        self.inner.connected.store(true, Ordering::SeqCst);
        *self.inner.failure.lock().unwrap() = None;
        lifecycle.worker = Some(Worker {
            commands: commands_tx,
            done: done_rx,
            join: Some(join),
        });
        drop(lifecycle);

        let sender = self.inner.sender.lock().unwrap().clone();
        if let Some(sender) = sender {
            let revision = sender.content_revision();
            let sent = sender.send_if(LiveTranslateServerEvent::SessionCreated, || {
                self.inner.generation.load(Ordering::SeqCst) == generation
                    && sender.content_revision() == revision
            });
            if sent.is_err() {
                self.disconnect().await;
                return Err(RECOGNITION_UNAVAILABLE);
            }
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

    pub async fn send_audio(&self, pcm: &[u8]) -> Result<(), RecognitionClientError> {
        if self.inner.finishing.load(Ordering::SeqCst)
            || !self.inner.connected.load(Ordering::SeqCst)
        {
            return Err(self.failure_error());
        }
        let samples = pcm16le_to_f32(pcm);
        let content_generation = self.inner.content_generation.load(Ordering::SeqCst);
        let lifecycle = self.inner.lifecycle.lock().await;
        let Some(worker) = lifecycle.worker.as_ref() else {
            return Err(self.failure_error());
        };
        if self.inner.finishing.load(Ordering::SeqCst)
            || !self.inner.connected.load(Ordering::SeqCst)
        {
            return Err(self.failure_error());
        }
        worker
            .commands
            .send(Command::Audio {
                samples,
                content_generation,
            })
            .map_err(|_| {
                self.inner.connected.store(false, Ordering::SeqCst);
                let label = *self
                    .inner
                    .failure
                    .lock()
                    .unwrap()
                    .get_or_insert(RECOGNITION_UNAVAILABLE);
                RecognitionClientError::TinyAsr(label.to_owned())
            })
    }

    pub async fn ping(&self, _timeout: Duration) -> Result<(), RecognitionClientError> {
        if self.inner.connected.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(self.failure_error())
        }
    }

    pub async fn finish(&self, _timeout: Duration) {}

    pub async fn disconnect(&self) {
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        self.inner.connected.store(false, Ordering::SeqCst);
        let worker = self.inner.lifecycle.lock().await.worker.take();
        if let Some(worker) = worker {
            let _ = worker.commands.send(Command::Stop);
            if let Some(join) = worker.join {
                let _ = tokio::time::timeout(
                    DISCONNECT_TIMEOUT,
                    tokio::task::spawn_blocking(move || {
                        let _ = join.join();
                    }),
                )
                .await;
            }
        }
    }

    pub fn set_network(
        &mut self,
        _network: crate::clients::transport::provider_network::ProviderNetwork,
    ) -> Result<(), crate::clients::transport::provider_network::ProviderNetworkError> {
        Ok(())
    }

    pub fn set_audio_pending_gate(&self, _gate: PendingPcmGate) {}

    pub fn clear_content(&self) -> u64 {
        self.inner.content_generation.fetch_add(1, Ordering::SeqCst);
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

enum PublishOutcome {
    Sent,
    Skipped,
    Stop,
}

fn publish_event(
    weak: &Weak<Inner>,
    event: LiveTranslateServerEvent,
    content_generation: u64,
    generation: u64,
) -> PublishOutcome {
    let Some(inner) = weak.upgrade() else {
        return PublishOutcome::Stop;
    };
    if inner.generation.load(Ordering::SeqCst) != generation {
        return PublishOutcome::Stop;
    }
    if inner.content_generation.load(Ordering::SeqCst) != content_generation {
        return PublishOutcome::Skipped;
    }
    let Some(sender) = inner.sender.lock().unwrap().clone() else {
        return PublishOutcome::Sent;
    };
    let revision = sender.content_revision();
    match sender.send_if(event, || {
        inner.generation.load(Ordering::SeqCst) == generation
            && inner.content_generation.load(Ordering::SeqCst) == content_generation
            && sender.content_revision() == revision
    }) {
        Ok(()) => PublishOutcome::Sent,
        Err(_) => PublishOutcome::Stop,
    }
}

fn next_utterance_id(current: u64) -> u64 {
    let next = current.wrapping_add(1);
    if next == 0 {
        1
    } else {
        next
    }
}

fn publish_events(
    weak: &Weak<Inner>,
    source_language: &str,
    current_id: &mut u64,
    pending_draft: &mut Option<String>,
    events: Vec<Event>,
    content_generation: u64,
    generation: u64,
) -> bool {
    for event in events {
        let Some(mapped) = map_event(&event) else {
            continue;
        };
        match mapped {
            MappedEvent::Draft(text) => {
                if text.is_empty() {
                    continue;
                }
                let event = LiveTranslateServerEvent::SourceUtteranceDraft {
                    utterance_id: *current_id,
                    text: text.clone(),
                    language: Some(source_language.to_owned()),
                };
                match publish_event(weak, event, content_generation, generation) {
                    PublishOutcome::Sent => *pending_draft = Some(text),
                    PublishOutcome::Skipped => {}
                    PublishOutcome::Stop => return false,
                }
            }
            MappedEvent::Final(text) => {
                if text.is_empty() {
                    continue;
                }
                let utterance_id = *current_id;
                *current_id = next_utterance_id(*current_id);
                let event = LiveTranslateServerEvent::SourceUtteranceFinal {
                    utterance_id,
                    text,
                    language: Some(source_language.to_owned()),
                };
                match publish_event(weak, event, content_generation, generation) {
                    PublishOutcome::Sent => *pending_draft = None,
                    PublishOutcome::Skipped => {}
                    PublishOutcome::Stop => return false,
                }
            }
        }
    }
    true
}

fn generation_is_current(weak: &Weak<Inner>, generation: u64) -> bool {
    weak.upgrade()
        .is_some_and(|inner| inner.generation.load(Ordering::SeqCst) == generation)
}

fn current_content_generation(weak: &Weak<Inner>) -> Option<u64> {
    weak.upgrade()
        .map(|inner| inner.content_generation.load(Ordering::SeqCst))
}

#[allow(clippy::too_many_arguments)]
fn worker_main(
    weak: Weak<Inner>,
    models: Arc<dyn ScribeModels>,
    lang: String,
    commands: std::sync::mpsc::Receiver<Command>,
    generation: u64,
    ready_tx: tokio::sync::oneshot::Sender<Result<(), &'static str>>,
    done_tx: tokio::sync::oneshot::Sender<()>,
) {
    let Some(source_language) = weak
        .upgrade()
        .map(|inner| inner.source.raw_value().to_owned())
    else {
        let _ = ready_tx.send(Err(RECOGNITION_UNAVAILABLE));
        return;
    };
    let mut session = match models.open_session(&lang) {
        Ok(session) => {
            let _ = ready_tx.send(Ok(()));
            session
        }
        Err(_) => {
            let _ = ready_tx.send(Err(RECOGNITION_UNAVAILABLE));
            return;
        }
    };
    let mut current_id = 1u64;
    let mut pending_draft: Option<String> = None;
    let mut last_content_generation = current_content_generation(&weak).unwrap_or(0);
    loop {
        if !generation_is_current(&weak, generation) {
            break;
        }
        let Ok(command) = commands.recv() else {
            break;
        };
        if !generation_is_current(&weak, generation) {
            break;
        }
        match command {
            Command::Stop => break,
            Command::Audio {
                samples,
                content_generation,
            } => {
                let Some(current) = current_content_generation(&weak) else {
                    break;
                };
                if content_generation != current {
                    continue;
                }
                if content_generation != last_content_generation {
                    pending_draft = None;
                    last_content_generation = content_generation;
                }
                let events = session.push(&samples);
                if !publish_events(
                    &weak,
                    &source_language,
                    &mut current_id,
                    &mut pending_draft,
                    events,
                    content_generation,
                    generation,
                ) {
                    break;
                }
            }
            Command::Finish { content_generation } => {
                let Some(current) = current_content_generation(&weak) else {
                    break;
                };
                if content_generation != current || content_generation != last_content_generation {
                    pending_draft = None;
                }
                let events = session.finish();
                let published = publish_events(
                    &weak,
                    &source_language,
                    &mut current_id,
                    &mut pending_draft,
                    events,
                    content_generation,
                    generation,
                );
                if published {
                    if let Some(text) = pending_draft.take() {
                        if !text.is_empty() {
                            let utterance_id = current_id;
                            let _ = publish_event(
                                &weak,
                                LiveTranslateServerEvent::SourceUtteranceFinal {
                                    utterance_id,
                                    text,
                                    language: Some(source_language.clone()),
                                },
                                content_generation,
                                generation,
                            );
                        }
                    }
                    let _ = publish_event(
                        &weak,
                        LiveTranslateServerEvent::SessionFinished,
                        content_generation,
                        generation,
                    );
                }
                break;
            }
        }
    }
    drop(session);
    let _ = done_tx.send(());
}

fn error_event(label: &str) -> LiveTranslateServerEvent {
    LiveTranslateServerEvent::Error {
        code: label.to_owned(),
        message: label.to_owned(),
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
        let (sender, mut receiver) = provider_event_channel();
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
