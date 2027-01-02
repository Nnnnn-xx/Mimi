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
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;
use tinyasr::{Event, Models, Options, Session, Word, DEFAULT_CONTEXT_SCORE};

fn model_threads() -> usize {
    std::thread::available_parallelism()
        .map(|threads| threads.get())
        .unwrap_or(1)
        .min(4)
}

const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const CLEAR_TIMEOUT: Duration = Duration::from_secs(6);
/// Bounded audio buffered between `send_audio` and the worker thread. A
/// sentence re-decode can block the CPU worker for over half a second; a
/// count-based chunk queue stalled the shared audio ingress and reconnected.
const AUDIO_BUFFER_SECONDS: usize = 6;
const MAX_BUFFERED_AUDIO_SAMPLES: usize =
    tinyasr_catalog::SAMPLE_RATE as usize * AUDIO_BUFFER_SECONDS;
const AUDIO_QUEUE_CAPACITY: usize = MAX_BUFFERED_AUDIO_SAMPLES;
/// Initial speech buffered before the first Automatic language detection.
const AUTO_DETECT_INITIAL_SAMPLES: usize = tinyasr_catalog::SAMPLE_RATE as usize * 2;
/// Further audio required between detection retries when no speech was found.
const AUTO_DETECT_RETRY_SAMPLES: usize = tinyasr_catalog::SAMPLE_RATE as usize;
/// Sliding detection window; older audio is dropped when it fills.
const AUTO_DETECT_MAX_SAMPLES: usize = tinyasr_catalog::SAMPLE_RATE as usize * 8;
/// Audio replayed into the recognizer after detection; older buffered context
/// is dropped so the synchronous replay stays inside the bounded audio budget.
const AUTO_DETECT_PUSH_SAMPLES: usize = tinyasr_catalog::SAMPLE_RATE as usize * 2;
/// Rolling audio heard by the live switch detector.
const AUTO_SWITCH_WINDOW_SAMPLES: usize = tinyasr_catalog::SAMPLE_RATE as usize * 3;
/// New audio between live switch-detection attempts.
const AUTO_SWITCH_DETECT_SAMPLES: usize = tinyasr_catalog::SAMPLE_RATE as usize * 6 / 5;
/// New audio ignored by the live switch detector after a switch, preventing
/// model-load churn and reconnect spikes on mixed or noisy speech.
const AUTO_SWITCH_COOLDOWN_SAMPLES: usize = tinyasr_catalog::SAMPLE_RATE as usize * 2;
/// Confidence that switches immediately without a second agreeing attempt.
const AUTO_SWITCH_CONFIDENCE: f32 = 0.8;
/// Local CPU finish decode covers queued audio plus the full-context open
/// sentence, so it needs more than the 1 s remote-provider default while
/// staying inside the shared 6 s provider stop bound.
pub const FINISH_TIMEOUT_MS: u64 = 6_000;
const NOT_CONNECTED: &str = "tinyasr_not_connected";
const RECOGNITION_UNAVAILABLE: &str = "tinyasr_recognition_unavailable";

/// One live streaming recognizer. Created and used only on its worker thread.
trait ScribeSession {
    fn set_context_phrases(&mut self, phrases: &[&str], score: f32);
    fn push(&mut self, samples: &[f32]) -> Vec<Event>;
    fn finish(&mut self) -> Vec<Event>;
}

/// Read-only loaded models that can open several independent sessions.
trait ScribeModels: Send + Sync {
    fn langs(&self) -> Vec<String>;
    fn open_session(&self, lang: &str) -> Result<Box<dyn ScribeSession + '_>, String>;
}

/// Loaded language-identification model for Automatic source sessions.
trait LanguageDetector: Send + Sync {
    fn detect(&self, audio: &[f32], candidates: &[&str]) -> Option<(String, f32)>;
}

impl LanguageDetector for tinyasr::lid::Model {
    fn detect(&self, audio: &[f32], candidates: &[&str]) -> Option<(String, f32)> {
        tinyasr::lid::Model::detect(self, audio, candidates)
    }
}

#[derive(Clone)]
struct AutoCandidate {
    source: SourceLanguage,
    model_language: &'static str,
    pack_id: &'static str,
    pack: InstalledPack,
}

#[derive(Clone)]
struct AutoPlan {
    detector: Arc<dyn LanguageDetector>,
    candidates: Vec<AutoCandidate>,
}

/// Host seam: resolves the installed pack and loads its model files.
trait ScribeBackend: Send + Sync {
    fn resolve_pack(&self, source: SourceLanguage) -> Result<InstalledPack, String>;
    fn load_models(&self, pack: &InstalledPack) -> Result<Arc<dyn ScribeModels>, String>;
    fn resolve_auto(&self) -> Result<AutoPlan, String>;
}

impl ScribeSession for Session<'_> {
    fn set_context_phrases(&mut self, phrases: &[&str], score: f32) {
        Session::set_context_phrases(self, phrases, score)
    }

    fn push(&mut self, samples: &[f32]) -> Vec<Event> {
        Session::push(self, samples)
    }

    fn finish(&mut self) -> Vec<Event> {
        Session::finish(self)
    }
}

impl ScribeModels for Models {
    fn langs(&self) -> Vec<String> {
        Models::langs(self).into_iter().map(str::to_owned).collect()
    }

    fn open_session(&self, lang: &str) -> Result<Box<dyn ScribeSession + '_>, String> {
        let session = Session::new(
            self,
            lang,
            Options {
                // Live caption sessions use greedy mid-sentence refreshes and
                // space out re-decodes; sentence ends still use the full beam.
                low_cpu: true,
                ..Options::default()
            },
        )
        .map_err(|_| RECOGNITION_UNAVAILABLE.to_string())?;
        Ok(Box::new(session))
    }
}

struct SystemBackend {
    manager: Option<Arc<tinyasr_catalog::PackManager>>,
    detector: std::sync::Mutex<Option<Weak<dyn LanguageDetector>>>,
}

impl SystemBackend {
    fn global() -> Self {
        Self {
            manager: None,
            detector: std::sync::Mutex::new(None),
        }
    }

    #[cfg(test)]
    fn with_manager(manager: Arc<tinyasr_catalog::PackManager>) -> Self {
        Self {
            manager: Some(manager),
            detector: std::sync::Mutex::new(None),
        }
    }

    fn manager(&self) -> Option<Arc<tinyasr_catalog::PackManager>> {
        match &self.manager {
            Some(manager) => Some(Arc::clone(manager)),
            None => tinyasr_catalog::packs_manager(),
        }
    }
}

impl ScribeBackend for SystemBackend {
    fn resolve_pack(&self, source: SourceLanguage) -> Result<InstalledPack, String> {
        let mapping = tinyasr_catalog::mapping(source)
            .ok_or_else(|| "tinyasr_language_unsupported".to_string())?;
        // Starting never downloads a pack and never substitutes another provider.
        let manager = self
            .manager()
            .ok_or_else(|| "tinyasr_pack_not_installed".to_string())?;
        let support = manager.snapshot();
        let language = support
            .languages
            .into_iter()
            .find(|language| language.source_language == source)
            .ok_or_else(|| "tinyasr_language_unsupported".to_string())?;
        match language.status {
            tinyasr_catalog::TinyAsrPackStatus::Installed => {}
            tinyasr_catalog::TinyAsrPackStatus::Downloading => {
                return Err("tinyasr_pack_downloading".to_string());
            }
            tinyasr_catalog::TinyAsrPackStatus::NotInstalled => {
                return Err("tinyasr_pack_not_installed".to_string());
            }
        }
        manager
            .installed_pack(mapping.pack_id)
            .ok_or_else(|| "tinyasr_pack_not_installed".to_string())
    }

    fn load_models(&self, pack: &InstalledPack) -> Result<Arc<dyn ScribeModels>, String> {
        let mut models = Models::load_file(&pack.recognizer, &pack.vad)
            .map_err(|_| RECOGNITION_UNAVAILABLE.to_string())?;
        models.set_threads(model_threads());
        Ok(Arc::new(models))
    }

    fn resolve_auto(&self) -> Result<AutoPlan, String> {
        let manager = self
            .manager()
            .ok_or_else(|| String::from("tinyasr_pack_not_installed"))?;
        let support = manager.snapshot();
        let lid_status = support
            .languages
            .iter()
            .find(|language| language.source_language == SourceLanguage::Automatic)
            .map(|language| &language.status);
        match lid_status {
            Some(tinyasr_catalog::TinyAsrPackStatus::Installed) => {}
            Some(tinyasr_catalog::TinyAsrPackStatus::Downloading) => {
                return Err(String::from("tinyasr_pack_downloading"));
            }
            _ => return Err(String::from("tinyasr_pack_not_installed")),
        }
        let lid = manager
            .installed_pack(tinyasr_catalog::LID_PACK_ID)
            .ok_or_else(|| String::from("tinyasr_pack_not_installed"))?;
        let installed: HashSet<&str> = support
            .languages
            .iter()
            .filter(|language| {
                language.source_language != SourceLanguage::Automatic && language.installed
            })
            .map(|language| language.pack_id.as_str())
            .collect();
        if installed.is_empty() {
            let downloading = support.languages.iter().any(|language| {
                language.source_language != SourceLanguage::Automatic
                    && language.status == tinyasr_catalog::TinyAsrPackStatus::Downloading
            });
            return Err(String::from(if downloading {
                "tinyasr_pack_downloading"
            } else {
                "tinyasr_pack_not_installed"
            }));
        }
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        for (source, pack_id, model_language) in tinyasr_catalog::SOURCE_MAPPINGS {
            if !installed.contains(pack_id) || !seen.insert(*model_language) {
                continue;
            }
            let Some(pack) = manager.installed_pack(pack_id) else {
                continue;
            };
            candidates.push(AutoCandidate {
                source: *source,
                model_language,
                pack_id,
                pack,
            });
        }
        if candidates.is_empty() {
            return Err("tinyasr_pack_not_installed".to_string());
        }
        if let Some(detector) = self
            .detector
            .lock()
            .unwrap()
            .as_ref()
            .and_then(Weak::upgrade)
        {
            return Ok(AutoPlan {
                detector,
                candidates,
            });
        }
        let lid_bytes =
            std::fs::read(&lid.recognizer).map_err(|_| RECOGNITION_UNAVAILABLE.to_string())?;
        let vad_bytes = std::fs::read(&lid.vad).map_err(|_| RECOGNITION_UNAVAILABLE.to_string())?;
        let mut detector = tinyasr::lid::Model::from_bytes(&lid_bytes)
            .map_err(|_| RECOGNITION_UNAVAILABLE.to_string())?;
        detector
            .set_vad(&vad_bytes)
            .map_err(|_| RECOGNITION_UNAVAILABLE.to_string())?;
        detector.set_threads(model_threads());
        let detector: Arc<dyn LanguageDetector> = Arc::new(detector);
        *self.detector.lock().unwrap() = Some(Arc::downgrade(&detector));
        Ok(AutoPlan {
            detector,
            candidates,
        })
    }
}

/// Loaded models keyed by pack id and held only weakly, so the pack unloads
/// as soon as no session uses it.
struct ScribeRuntime {
    backend: Arc<dyn ScribeBackend>,
    models: std::sync::Mutex<HashMap<&'static str, Weak<dyn ScribeModels>>>,
}

impl ScribeRuntime {
    fn new(backend: Arc<dyn ScribeBackend>) -> Self {
        Self {
            backend,
            models: std::sync::Mutex::new(HashMap::new()),
        }
    }

    async fn shared_models(
        &self,
        pack_id: &'static str,
        pack: &InstalledPack,
    ) -> Result<Arc<dyn ScribeModels>, String> {
        {
            let cache = self.models.lock().unwrap();
            if let Some(models) = cache.get(pack_id).and_then(Weak::upgrade) {
                return Ok(models);
            }
        }
        let backend = Arc::clone(&self.backend);
        let pack = pack.clone();
        let models = tokio::task::spawn_blocking(move || backend.load_models(&pack))
            .await
            .map_err(|_| RECOGNITION_UNAVAILABLE.to_string())??;
        let mut cache = self.models.lock().unwrap();
        if let Some(models) = cache.get(pack_id).and_then(Weak::upgrade) {
            return Ok(models);
        }
        cache.insert(pack_id, Arc::downgrade(&models));
        Ok(models)
    }

    fn shared_models_sync(
        &self,
        pack_id: &'static str,
        pack: &InstalledPack,
    ) -> Result<Arc<dyn ScribeModels>, String> {
        {
            let cache = self.models.lock().unwrap();
            if let Some(models) = cache.get(pack_id).and_then(Weak::upgrade) {
                return Ok(models);
            }
        }
        let models = self.backend.load_models(pack)?;
        let mut cache = self.models.lock().unwrap();
        if let Some(models) = cache.get(pack_id).and_then(Weak::upgrade) {
            return Ok(models);
        }
        cache.insert(pack_id, Arc::downgrade(&models));
        Ok(models)
    }

    async fn auto_plan(&self) -> Result<AutoPlan, String> {
        let backend = Arc::clone(&self.backend);
        tokio::task::spawn_blocking(move || backend.resolve_auto())
            .await
            .map_err(|_| RECOGNITION_UNAVAILABLE.to_string())?
    }
}

fn system_runtime() -> Arc<ScribeRuntime> {
    static RUNTIME: LazyLock<Arc<ScribeRuntime>> =
        LazyLock::new(|| Arc::new(ScribeRuntime::new(Arc::new(SystemBackend::global()))));
    RUNTIME.clone()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MappedEvent {
    Draft(String),
    Final(String),
}

/// Pure mapping from a tinyasr event to a source draft or final text.
fn map_event(event: &Event) -> Option<MappedEvent> {
    match event {
        Event::Commit(words) => Some(MappedEvent::Final(join_words(words.iter()))),
        Event::Partial { open, tail } => Some(MappedEvent::Draft(join_words(
            open.iter().chain(tail.iter()),
        ))),
        // `Replace` only carries tinypar reformatting, which is not loaded.
        Event::Replace(_) | Event::Eou { .. } => None,
    }
}

fn join_words<'a>(words: impl IntoIterator<Item = &'a Word>) -> String {
    let mut text = String::new();
    for word in words {
        if word.text.is_empty() {
            continue;
        }
        if !text.is_empty() && !word.join {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    text
}

/// TinyAsr model language codes match case-insensitively with `-`/`_`
/// interchangeable, mirroring the library's own language lookup.
fn model_has_language(langs: &[String], code: &str) -> bool {
    langs
        .iter()
        .any(|candidate| language_code_matches(candidate, code))
}

fn language_code_matches(left: &str, right: &str) -> bool {
    let (left, right) = (left.trim(), right.trim());
    left.len() == right.len()
        && left.bytes().zip(right.bytes()).all(|(left, right)| {
            left.eq_ignore_ascii_case(&right)
                || (matches!(left, b'-' | b'_') && matches!(right, b'-' | b'_'))
        })
}

fn pcm16le_to_f32(pcm: &[u8]) -> Vec<f32> {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| i16::from_le_bytes(*chunk) as f32 / 32768.0)
        .collect()
}

fn label_from_str(label: &str) -> &'static str {
    match label {
        "tinyasr_pack_not_installed" => "tinyasr_pack_not_installed",
        "tinyasr_pack_downloading" => "tinyasr_pack_downloading",
        "tinyasr_language_unsupported" => "tinyasr_language_unsupported",
        _ => RECOGNITION_UNAVAILABLE,
    }
}

enum Command {
    Audio {
        samples: Vec<f32>,
        content_generation: u64,
        _pending: crate::core::audio::pending_pcm::PendingPcmGuard,
        _budget: tokio::sync::OwnedSemaphorePermit,
    },
    Clear {
        content_generation: u64,
        ack: tokio::sync::oneshot::Sender<()>,
    },
    Finish {
        content_generation: u64,
    },
    Stop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerExit {
    Finished,
    Failed { error_published: bool },
    Stopped,
}

struct Worker {
    commands: tokio::sync::mpsc::Sender<Command>,
    audio_budget: Arc<tokio::sync::Semaphore>,
    done: tokio::sync::oneshot::Receiver<WorkerExit>,
    join: Option<std::thread::JoinHandle<()>>,
}

#[derive(Default)]
struct Lifecycle {
    worker: Option<Worker>,
}

struct Inner {
    source: SourceLanguage,
    context_phrases: Vec<String>,
    sender: Mutex<Option<ProviderEventSender>>,
    failure: Mutex<Option<&'static str>>,
    lifecycle: tokio::sync::Mutex<Lifecycle>,
    generation: AtomicU64,
    content_generation: AtomicU64,
    connected: AtomicBool,
    finishing: AtomicBool,
    pending_pcm: Mutex<PendingPcmGate>,
    runtime: Arc<ScribeRuntime>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(worker) = self.lifecycle.get_mut().worker.take() {
            let _ = worker.commands.try_send(Command::Stop);
        }
    }
}

#[derive(Clone)]
pub struct TinyAsrClient {
    inner: Arc<Inner>,
}

impl TinyAsrClient {
    pub fn new(source: SourceLanguage, context_phrases: Vec<String>) -> Self {
        Self::with_runtime(source, system_runtime(), context_phrases)
    }

    fn with_runtime(
        source: SourceLanguage,
        runtime: Arc<ScribeRuntime>,
        context_phrases: Vec<String>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                source,
                context_phrases,
                sender: Mutex::new(None),
                failure: Mutex::new(None),
                lifecycle: tokio::sync::Mutex::new(Lifecycle::default()),
                generation: AtomicU64::new(0),
                content_generation: AtomicU64::new(0),
                connected: AtomicBool::new(false),
                finishing: AtomicBool::new(false),
                pending_pcm: Mutex::new(PendingPcmGate::default()),
                runtime,
            }),
        }
    }

    #[cfg(test)]
    fn with_runtime_for_test(source: SourceLanguage, runtime: Arc<ScribeRuntime>) -> Self {
        Self::with_runtime(source, runtime, Vec::new())
    }

    #[cfg(test)]
    fn with_runtime_and_phrases_for_test(
        source: SourceLanguage,
        runtime: Arc<ScribeRuntime>,
        context_phrases: Vec<String>,
    ) -> Self {
        Self::with_runtime(source, runtime, context_phrases)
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
        let setup = if source == SourceLanguage::Automatic {
            WorkerSetup::Auto(
                self.inner
                    .runtime
                    .auto_plan()
                    .await
                    .map_err(|label| label_from_str(&label))?,
            )
        } else {
            let mapping = tinyasr_catalog::mapping(source).ok_or("tinyasr_language_unsupported")?;
            let backend = Arc::clone(&self.inner.runtime.backend);
            let pack = tokio::task::spawn_blocking(move || backend.resolve_pack(source))
                .await
                .map_err(|_| RECOGNITION_UNAVAILABLE)?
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
            WorkerSetup::Explicit {
                models,
                lang: mapping.model_language.to_owned(),
            }
        };
        if self.inner.generation.load(Ordering::SeqCst) != generation {
            return Err(NOT_CONNECTED);
        }

        let (commands_tx, commands_rx) = tokio::sync::mpsc::channel(AUDIO_QUEUE_CAPACITY);
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let worker = WorkerContext {
            weak: Arc::downgrade(&self.inner),
            runtime: Arc::clone(&self.inner.runtime),
            setup,
            context_phrases: self.inner.context_phrases.clone(),
            commands: commands_rx,
            generation,
            ready_tx,
            done_tx,
        };
        let join = std::thread::Builder::new()
            .name("mimi-tinyasr".to_string())
            .spawn(move || worker_main(worker))
            .map_err(|_| RECOGNITION_UNAVAILABLE)?;

        let ready = ready_rx.await.map_err(|_| RECOGNITION_UNAVAILABLE)?;
        if let Err(label) = ready {
            let _ = join.join();
            return Err(label);
        }

        let mut lifecycle = self.inner.lifecycle.lock().await;
        if self.inner.generation.load(Ordering::SeqCst) != generation {
            let _ = commands_tx.try_send(Command::Stop);
            return Err(NOT_CONNECTED);
        }
        self.inner.content_generation.store(0, Ordering::SeqCst);
        self.inner.finishing.store(false, Ordering::SeqCst);
        self.inner.connected.store(true, Ordering::SeqCst);
        *self.inner.failure.lock().unwrap() = None;
        lifecycle.worker = Some(Worker {
            commands: commands_tx,
            audio_budget: Arc::new(tokio::sync::Semaphore::new(MAX_BUFFERED_AUDIO_SAMPLES)),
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
        let label = self.inner.failure.lock().unwrap().unwrap_or(NOT_CONNECTED);
        RecognitionClientError::TinyAsr(label.to_owned())
    }

    pub async fn send_audio(&self, pcm: &[u8]) -> Result<(), RecognitionClientError> {
        if self.inner.finishing.load(Ordering::SeqCst)
            || !self.inner.connected.load(Ordering::SeqCst)
        {
            return Err(self.failure_error());
        }
        let samples = pcm16le_to_f32(pcm);
        let gate = self.inner.pending_pcm.lock().unwrap().clone();
        let pending = gate.acquire();
        let generation = self.inner.generation.load(Ordering::SeqCst);
        let (commands, audio_budget, content_generation) = {
            let lifecycle = self.inner.lifecycle.lock().await;
            if self.inner.finishing.load(Ordering::SeqCst)
                || !self.inner.connected.load(Ordering::SeqCst)
            {
                return Err(self.failure_error());
            }
            let Some(worker) = lifecycle.worker.as_ref() else {
                return Err(self.failure_error());
            };
            (
                worker.commands.clone(),
                Arc::clone(&worker.audio_budget),
                self.inner.content_generation.load(Ordering::SeqCst),
            )
        };
        let cost = samples.len().min(MAX_BUFFERED_AUDIO_SAMPLES) as u32;
        let budget = match audio_budget.acquire_many_owned(cost).await {
            Ok(permit) => permit,
            Err(_) => {
                if self.inner.generation.load(Ordering::SeqCst) == generation {
                    self.inner.connected.store(false, Ordering::SeqCst);
                }
                let label = *self
                    .inner
                    .failure
                    .lock()
                    .unwrap()
                    .get_or_insert(RECOGNITION_UNAVAILABLE);
                return Err(RecognitionClientError::TinyAsr(label.to_owned()));
            }
        };
        if self.inner.generation.load(Ordering::SeqCst) != generation
            || self.inner.finishing.load(Ordering::SeqCst)
            || !self.inner.connected.load(Ordering::SeqCst)
        {
            return Err(self.failure_error());
        }
        commands
            .send(Command::Audio {
                samples,
                content_generation,
                _pending: pending,
                _budget: budget,
            })
            .await
            .map_err(|_| {
                if self.inner.generation.load(Ordering::SeqCst) == generation {
                    self.inner.connected.store(false, Ordering::SeqCst);
                }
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

    pub async fn finish(&self, timeout: Duration) {
        self.inner.finishing.store(true, Ordering::SeqCst);
        let deadline = tokio::time::Instant::now() + timeout;
        let mut lifecycle = self.inner.lifecycle.lock().await;
        let Some(mut worker) = lifecycle.worker.take() else {
            self.inner.connected.store(false, Ordering::SeqCst);
            return;
        };
        let generation = self.inner.generation.load(Ordering::SeqCst);
        let content_generation = self.inner.content_generation.load(Ordering::SeqCst);
        let outcome = tokio::time::timeout_at(deadline, async {
            let _ = worker
                .commands
                .send(Command::Finish { content_generation })
                .await;
            (&mut worker.done).await.ok()
        })
        .await;
        let (exit, timed_out) = match outcome {
            Ok(Some(exit)) => (exit, false),
            Ok(None) => (
                WorkerExit::Failed {
                    error_published: false,
                },
                false,
            ),
            Err(_) => (
                WorkerExit::Failed {
                    error_published: false,
                },
                true,
            ),
        };
        if timed_out {
            // The worker may still publish a valid final from the queued audio
            // and full-context finish decode. Keep the session generation valid
            // until it exits, then retire it from the cleanup task.
            self.inner.connected.store(false, Ordering::SeqCst);
            drop(lifecycle);
            spawn_finish_cleanup(
                Arc::downgrade(&self.inner),
                generation,
                worker,
                content_generation,
            );
            return;
        }
        self.inner.connected.store(false, Ordering::SeqCst);
        match exit {
            WorkerExit::Finished => {}
            WorkerExit::Failed { error_published } => {
                if !error_published {
                    let _ = record_failure(
                        &Arc::downgrade(&self.inner),
                        generation,
                        RECOGNITION_UNAVAILABLE,
                    );
                }
            }
            WorkerExit::Stopped => {
                let weak = Arc::downgrade(&self.inner);
                let _ = record_failure(&weak, generation, RECOGNITION_UNAVAILABLE);
            }
        }
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        drop(lifecycle);
        if let Some(join) = worker.join.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = join.join();
            })
            .await;
        }
    }

    pub async fn disconnect(&self) {
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        self.inner.connected.store(false, Ordering::SeqCst);
        let worker = self.inner.lifecycle.lock().await.worker.take();
        if let Some(worker) = worker {
            let _ = worker.commands.try_send(Command::Stop);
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

    pub fn set_audio_pending_gate(&self, gate: PendingPcmGate) {
        *self.inner.pending_pcm.lock().unwrap() = gate;
    }

    pub async fn clear_content(&self) -> u64 {
        let lifecycle = self.inner.lifecycle.lock().await;
        let generation = self.inner.generation.load(Ordering::SeqCst);
        let content_generation = self
            .inner
            .content_generation
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        let revision = self
            .inner
            .sender
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, ProviderEventSender::advance_content_revision);
        let cleared = match lifecycle.worker.as_ref() {
            None => true,
            Some(worker) => {
                let (ack, ack_rx) = tokio::sync::oneshot::channel();
                let delivered = tokio::time::timeout(CLEAR_TIMEOUT, async {
                    if worker
                        .commands
                        .send(Command::Clear {
                            content_generation,
                            ack,
                        })
                        .await
                        .is_ok()
                    {
                        ack_rx.await.is_ok()
                    } else {
                        false
                    }
                })
                .await;
                matches!(delivered, Ok(true))
            }
        };
        if cleared || self.inner.generation.load(Ordering::SeqCst) != generation {
            return revision;
        }
        // An unconfirmed clear must never keep feeding the old session.
        let weak = Arc::downgrade(&self.inner);
        record_failure(&weak, generation, RECOGNITION_UNAVAILABLE);
        drop(lifecycle);
        self.disconnect().await;
        revision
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
    Stale,
    Failed,
}

fn publish_event(
    weak: &Weak<Inner>,
    event: LiveTranslateServerEvent,
    content_generation: Option<u64>,
    generation: u64,
) -> PublishOutcome {
    let Some(inner) = weak.upgrade() else {
        return PublishOutcome::Stale;
    };
    if inner.generation.load(Ordering::SeqCst) != generation {
        return PublishOutcome::Stale;
    }
    if content_generation.is_some_and(|content_generation| {
        inner.content_generation.load(Ordering::SeqCst) != content_generation
    }) {
        return PublishOutcome::Skipped;
    }
    let Some(sender) = inner.sender.lock().unwrap().clone() else {
        return PublishOutcome::Sent;
    };
    let revision = sender.content_revision();
    let mut admitted = false;
    let result = sender.send_if(event, || {
        admitted = inner.generation.load(Ordering::SeqCst) == generation
            && content_generation.is_none_or(|content_generation| {
                inner.content_generation.load(Ordering::SeqCst) == content_generation
            })
            && (content_generation.is_none() || sender.content_revision() == revision);
        admitted
    });
    match result {
        Ok(()) if admitted => PublishOutcome::Sent,
        Ok(()) => {
            if inner.generation.load(Ordering::SeqCst) != generation {
                PublishOutcome::Stale
            } else {
                PublishOutcome::Skipped
            }
        }
        Err(_) => PublishOutcome::Failed,
    }
}

fn record_failure(weak: &Weak<Inner>, generation: u64, label: &'static str) -> bool {
    let Some(inner) = weak.upgrade() else {
        return false;
    };
    if inner.generation.load(Ordering::SeqCst) != generation {
        return false;
    }
    *inner.failure.lock().unwrap() = Some(label);
    inner.connected.store(false, Ordering::SeqCst);
    matches!(
        publish_event(weak, error_event(label), None, generation),
        PublishOutcome::Sent
    )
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
) -> Result<(), PublishOutcome> {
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
                match publish_event(weak, event, Some(content_generation), generation) {
                    PublishOutcome::Sent => *pending_draft = Some(text),
                    PublishOutcome::Skipped => {}
                    PublishOutcome::Stale => return Err(PublishOutcome::Stale),
                    PublishOutcome::Failed => return Err(PublishOutcome::Failed),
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
                match publish_event(weak, event, Some(content_generation), generation) {
                    PublishOutcome::Sent => *pending_draft = None,
                    PublishOutcome::Skipped => {}
                    PublishOutcome::Stale => return Err(PublishOutcome::Stale),
                    PublishOutcome::Failed => return Err(PublishOutcome::Failed),
                }
            }
        }
    }
    Ok(())
}

fn generation_is_current(weak: &Weak<Inner>, generation: u64) -> bool {
    weak.upgrade()
        .is_some_and(|inner| inner.generation.load(Ordering::SeqCst) == generation)
}

fn current_content_generation(weak: &Weak<Inner>) -> Option<u64> {
    weak.upgrade()
        .map(|inner| inner.content_generation.load(Ordering::SeqCst))
}

enum WorkerSetup {
    Explicit {
        models: Arc<dyn ScribeModels>,
        lang: String,
    },
    Auto(AutoPlan),
}

struct WorkerContext {
    weak: Weak<Inner>,
    runtime: Arc<ScribeRuntime>,
    setup: WorkerSetup,
    context_phrases: Vec<String>,
    commands: tokio::sync::mpsc::Receiver<Command>,
    generation: u64,
    ready_tx: tokio::sync::oneshot::Sender<Result<(), &'static str>>,
    done_tx: tokio::sync::oneshot::Sender<WorkerExit>,
}

struct AutoDetected {
    candidate: AutoCandidate,
    buffered: Vec<f32>,
    content_generation: u64,
    detector: Arc<dyn LanguageDetector>,
    candidates: Vec<AutoCandidate>,
}

struct LiveDetectionRequest {
    epoch: u64,
    audio: Vec<f32>,
}

struct LiveDetectionResult {
    epoch: u64,
    detected: Option<(String, f32)>,
}

/// Runs tinylid on its own thread so language checks never stall the CPU
/// recognizer worker. Only one snapshot is in flight; stale generations are
/// discarded by epoch.
struct LiveDetector {
    requests: std::sync::mpsc::Sender<LiveDetectionRequest>,
    results: std::sync::mpsc::Receiver<LiveDetectionResult>,
    in_flight: bool,
    epoch: u64,
}

impl LiveDetector {
    fn start(detector: Arc<dyn LanguageDetector>, candidates: Vec<&'static str>) -> Self {
        let (requests, request_rx) = std::sync::mpsc::channel::<LiveDetectionRequest>();
        let (result_tx, results) = std::sync::mpsc::channel::<LiveDetectionResult>();
        let _ = std::thread::Builder::new()
            .name("tinyasr-lid".into())
            .spawn(move || {
                while let Ok(request) = request_rx.recv() {
                    let detected = detector.detect(&request.audio, &candidates);
                    if result_tx
                        .send(LiveDetectionResult {
                            epoch: request.epoch,
                            detected,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
        Self {
            requests,
            results,
            in_flight: false,
            epoch: 0,
        }
    }

    fn request(&mut self, audio: Vec<f32>) {
        if self.in_flight {
            return;
        }
        if self
            .requests
            .send(LiveDetectionRequest {
                epoch: self.epoch,
                audio,
            })
            .is_ok()
        {
            self.in_flight = true;
        }
    }

    fn poll(&mut self) -> Option<Option<(String, f32)>> {
        match self.results.try_recv() {
            Ok(result) => {
                self.in_flight = false;
                (result.epoch == self.epoch).then_some(result.detected)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.in_flight = false;
                None
            }
        }
    }

    fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
}

struct AutoSession {
    live: LiveDetector,
    candidates: Vec<AutoCandidate>,
    current_language: String,
    rolling: Vec<f32>,
    since_detect: usize,
    cooldown_samples: usize,
    pending_switch: Option<(String, u8)>,
}

impl AutoSession {
    fn new(
        detector: Arc<dyn LanguageDetector>,
        candidates: Vec<AutoCandidate>,
        current_language: &str,
    ) -> Self {
        let candidate_codes = candidates
            .iter()
            .map(|candidate| candidate.model_language)
            .collect();
        Self {
            live: LiveDetector::start(detector, candidate_codes),
            candidates,
            current_language: current_language.to_owned(),
            rolling: Vec::new(),
            since_detect: 0,
            cooldown_samples: 0,
            pending_switch: None,
        }
    }

    fn reset_audio(&mut self) {
        self.rolling.clear();
        self.since_detect = 0;
        self.pending_switch = None;
        self.live.reset();
    }

    fn observe(&mut self, samples: &[f32]) -> Option<AutoCandidate> {
        self.rolling.extend_from_slice(samples);
        if self.rolling.len() > AUTO_SWITCH_WINDOW_SAMPLES {
            let excess = self.rolling.len() - AUTO_SWITCH_WINDOW_SAMPLES;
            self.rolling.drain(..excess);
        }
        self.since_detect += samples.len();
        self.cooldown_samples = self.cooldown_samples.saturating_sub(samples.len());
        let mut switch = None;
        if let Some(result) = self.live.poll() {
            if let Some((detected, confidence)) = result {
                if let Some(candidate) = self
                    .candidates
                    .iter()
                    .find(|candidate| candidate.model_language.eq_ignore_ascii_case(&detected))
                    .cloned()
                {
                    if candidate
                        .model_language
                        .eq_ignore_ascii_case(&self.current_language)
                    {
                        self.pending_switch = None;
                    } else {
                        let count = match &self.pending_switch {
                            Some((language, count)) if language.eq_ignore_ascii_case(&detected) => {
                                count + 1
                            }
                            _ => 1,
                        };
                        if count >= 2 || confidence >= AUTO_SWITCH_CONFIDENCE {
                            self.pending_switch = None;
                            switch = Some(candidate);
                        } else {
                            self.pending_switch = Some((detected, count));
                        }
                    }
                }
            } else {
                self.pending_switch = None;
            }
        }
        if switch.is_none()
            && self.cooldown_samples == 0
            && !self.live.in_flight
            && self.since_detect >= AUTO_SWITCH_DETECT_SAMPLES
        {
            self.since_detect = 0;
            self.live.request(self.rolling.clone());
        }
        switch
    }
}

enum SessionOutcome {
    Exit(WorkerExit),
    Switch {
        candidate: Box<AutoCandidate>,
        buffered: Vec<f32>,
        content_generation: u64,
        current_id: u64,
        auto: Box<AutoSession>,
    },
}

fn tail_samples(samples: &[f32], max: usize) -> Vec<f32> {
    if samples.len() <= max {
        samples.to_vec()
    } else {
        samples[samples.len() - max..].to_vec()
    }
}

fn open_scribe_session<'a>(
    models: &'a dyn ScribeModels,
    lang: &str,
    context_phrases: &[String],
) -> Result<Box<dyn ScribeSession + 'a>, &'static str> {
    let mut session = models
        .open_session(lang)
        .map_err(|_| RECOGNITION_UNAVAILABLE)?;
    let phrases: Vec<&str> = context_phrases.iter().map(String::as_str).collect();
    session.set_context_phrases(&phrases, DEFAULT_CONTEXT_SCORE);
    Ok(session)
}

fn spawn_finish_cleanup(
    weak: Weak<Inner>,
    generation: u64,
    mut worker: Worker,
    content_generation: u64,
) {
    tokio::spawn(async move {
        let _ = worker
            .commands
            .send(Command::Finish { content_generation })
            .await;
        let exit = (&mut worker.done).await.ok();
        if let Some(inner) = weak.upgrade() {
            if inner.generation.load(Ordering::SeqCst) == generation {
                if matches!(
                    exit,
                    Some(WorkerExit::Failed {
                        error_published: false
                    })
                ) {
                    let _ = record_failure(&weak, generation, RECOGNITION_UNAVAILABLE);
                }
                if inner.generation.load(Ordering::SeqCst) == generation {
                    inner.generation.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
        if let Some(join) = worker.join.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = join.join();
            })
            .await;
        }
    });
}

fn worker_main(worker: WorkerContext) {
    let WorkerContext {
        weak,
        runtime,
        setup,
        context_phrases,
        mut commands,
        generation,
        ready_tx,
        done_tx,
    } = worker;
    let Some(initial_source_language) = weak
        .upgrade()
        .map(|inner| inner.source.raw_value().to_owned())
    else {
        let _ = ready_tx.send(Err(RECOGNITION_UNAVAILABLE));
        return;
    };
    let exit = match setup {
        WorkerSetup::Explicit { models, lang } => {
            let session = match open_scribe_session(models.as_ref(), &lang, &context_phrases) {
                Ok(session) => session,
                Err(label) => {
                    let _ = ready_tx.send(Err(label));
                    return;
                }
            };
            let _ = ready_tx.send(Ok(()));
            let last = current_content_generation(&weak).unwrap_or(0);
            match run_session_loop(
                &weak,
                &models,
                &lang,
                initial_source_language,
                &context_phrases,
                session,
                None,
                &mut commands,
                generation,
                last,
                1,
                None,
            ) {
                SessionOutcome::Exit(exit) => exit,
                SessionOutcome::Switch { .. } => WorkerExit::Stopped,
            }
        }
        WorkerSetup::Auto(plan) => {
            let _ = ready_tx.send(Ok(()));
            let detected = match detect_auto_language(&weak, plan, &mut commands, generation) {
                Ok(detected) => detected,
                Err(exit) => {
                    let _ = done_tx.send(exit);
                    return;
                }
            };
            if !generation_is_current(&weak, generation) {
                let _ = done_tx.send(WorkerExit::Stopped);
                return;
            }
            let AutoDetected {
                candidate: mut current,
                buffered,
                content_generation,
                detector,
                candidates,
            } = detected;
            let mut replay = Some((buffered, content_generation));
            let mut last_generation = content_generation;
            let mut next_id = 1u64;
            let mut auto = Some(AutoSession::new(
                detector,
                candidates,
                current.model_language,
            ));
            let mut loaded_models: Option<(&'static str, Arc<dyn ScribeModels>)> = None;
            loop {
                if !generation_is_current(&weak, generation) {
                    break WorkerExit::Stopped;
                }
                if loaded_models
                    .as_ref()
                    .is_none_or(|(pack_id, _)| *pack_id != current.pack_id)
                {
                    drop(loaded_models.take());
                    match runtime.shared_models_sync(current.pack_id, &current.pack) {
                        Ok(models) => loaded_models = Some((current.pack_id, models)),
                        Err(_) => {
                            let error_published =
                                record_failure(&weak, generation, RECOGNITION_UNAVAILABLE);
                            break WorkerExit::Failed { error_published };
                        }
                    }
                }
                let models = Arc::clone(&loaded_models.as_ref().expect("auto models loaded").1);
                let lang = current.model_language.to_owned();
                let source_language = current.source.raw_value().to_owned();
                let session = match open_scribe_session(models.as_ref(), &lang, &context_phrases) {
                    Ok(session) => session,
                    Err(_) => {
                        let error_published =
                            record_failure(&weak, generation, RECOGNITION_UNAVAILABLE);
                        break WorkerExit::Failed { error_published };
                    }
                };
                let outcome = run_session_loop(
                    &weak,
                    &models,
                    &lang,
                    source_language,
                    &context_phrases,
                    session,
                    replay.take(),
                    &mut commands,
                    generation,
                    last_generation,
                    next_id,
                    auto.take(),
                );
                match outcome {
                    SessionOutcome::Exit(exit) => break exit,
                    SessionOutcome::Switch {
                        candidate,
                        buffered,
                        content_generation,
                        current_id,
                        auto: next_auto,
                    } => {
                        current = *candidate;
                        replay = Some((buffered, content_generation));
                        last_generation = content_generation;
                        next_id = current_id;
                        auto = Some(*next_auto);
                    }
                }
            }
        }
    };
    let _ = done_tx.send(exit);
}

fn detect_auto_language(
    weak: &Weak<Inner>,
    plan: AutoPlan,
    commands: &mut tokio::sync::mpsc::Receiver<Command>,
    generation: u64,
) -> Result<AutoDetected, WorkerExit> {
    let AutoPlan {
        detector,
        candidates,
    } = plan;
    let candidate_codes: Vec<&str> = candidates
        .iter()
        .map(|candidate| candidate.model_language)
        .collect();
    let mut buffer: Vec<f32> = Vec::new();
    let mut buffer_generation: Option<u64> = None;
    let mut attempts = 0usize;
    let mut since_attempt = 0usize;
    loop {
        if !generation_is_current(weak, generation) {
            return Err(WorkerExit::Stopped);
        }
        let Some(command) = commands.blocking_recv() else {
            return Err(WorkerExit::Stopped);
        };
        if !generation_is_current(weak, generation) {
            return Err(WorkerExit::Stopped);
        }
        match command {
            Command::Stop => return Err(WorkerExit::Stopped),
            Command::Audio {
                samples,
                content_generation,
                _pending,
                _budget,
            } => {
                let Some(current) = current_content_generation(weak) else {
                    return Err(WorkerExit::Stopped);
                };
                if content_generation != current {
                    continue;
                }
                if buffer_generation != Some(content_generation) {
                    buffer_generation = Some(content_generation);
                    buffer.clear();
                    attempts = 0;
                    since_attempt = 0;
                }
                buffer.extend_from_slice(&samples);
                if buffer.len() > AUTO_DETECT_MAX_SAMPLES {
                    let excess = buffer.len() - AUTO_DETECT_MAX_SAMPLES;
                    buffer.drain(..excess);
                }
                since_attempt += samples.len();
                let ready = if attempts == 0 {
                    buffer.len() >= AUTO_DETECT_INITIAL_SAMPLES
                } else {
                    since_attempt >= AUTO_DETECT_RETRY_SAMPLES
                };
                if !ready {
                    continue;
                }
                attempts += 1;
                since_attempt = 0;
                let Some((detected_language, _confidence)) =
                    detector.detect(&buffer, &candidate_codes)
                else {
                    continue;
                };
                if !generation_is_current(weak, generation) {
                    return Err(WorkerExit::Stopped);
                }
                let Some(candidate) = candidates
                    .iter()
                    .find(|candidate| {
                        candidate
                            .model_language
                            .eq_ignore_ascii_case(&detected_language)
                    })
                    .cloned()
                else {
                    continue;
                };
                if buffer.len() > AUTO_DETECT_PUSH_SAMPLES {
                    let drop = buffer.len() - AUTO_DETECT_PUSH_SAMPLES;
                    buffer.drain(..drop);
                }
                return Ok(AutoDetected {
                    candidate,
                    buffered: std::mem::take(&mut buffer),
                    content_generation,
                    detector,
                    candidates,
                });
            }
            Command::Clear {
                content_generation: _,
                ack,
            } => {
                buffer.clear();
                buffer_generation = None;
                attempts = 0;
                since_attempt = 0;
                let _ = ack.send(());
            }
            Command::Finish {
                content_generation: _,
            } => match publish_event(
                weak,
                LiveTranslateServerEvent::SessionFinished,
                None,
                generation,
            ) {
                PublishOutcome::Sent => return Err(WorkerExit::Finished),
                PublishOutcome::Stale => return Err(WorkerExit::Stopped),
                PublishOutcome::Skipped | PublishOutcome::Failed => {
                    let error_published = record_failure(weak, generation, RECOGNITION_UNAVAILABLE);
                    return Err(WorkerExit::Failed { error_published });
                }
            },
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_session_loop<'m>(
    weak: &Weak<Inner>,
    models: &'m Arc<dyn ScribeModels>,
    lang: &str,
    source_language: String,
    context_phrases: &[String],
    mut session: Box<dyn ScribeSession + 'm>,
    prebuffered: Option<(Vec<f32>, u64)>,
    commands: &mut tokio::sync::mpsc::Receiver<Command>,
    generation: u64,
    last_content_generation: u64,
    mut current_id: u64,
    mut auto: Option<AutoSession>,
) -> SessionOutcome {
    let mut pending_draft: Option<String> = None;
    let mut last_content_generation = last_content_generation;
    if let Some((buffered, content_generation)) = prebuffered {
        if !buffered.is_empty() && current_content_generation(weak) == Some(content_generation) {
            let events = session.push(&buffered);
            match publish_events(
                weak,
                &source_language,
                &mut current_id,
                &mut pending_draft,
                events,
                content_generation,
                generation,
            ) {
                Ok(()) => {}
                Err(PublishOutcome::Stale) => return SessionOutcome::Exit(WorkerExit::Stopped),
                Err(_) => {
                    let error_published = record_failure(weak, generation, RECOGNITION_UNAVAILABLE);
                    return SessionOutcome::Exit(WorkerExit::Failed { error_published });
                }
            }
        }
    }
    loop {
        if !generation_is_current(weak, generation) {
            break SessionOutcome::Exit(WorkerExit::Stopped);
        }
        let Some(command) = commands.blocking_recv() else {
            break SessionOutcome::Exit(WorkerExit::Stopped);
        };
        if !generation_is_current(weak, generation) {
            break SessionOutcome::Exit(WorkerExit::Stopped);
        }
        match command {
            Command::Stop => break SessionOutcome::Exit(WorkerExit::Stopped),
            Command::Audio {
                samples,
                content_generation,
                _pending,
                _budget,
            } => {
                let Some(current) = current_content_generation(weak) else {
                    break SessionOutcome::Exit(WorkerExit::Stopped);
                };
                if content_generation != current {
                    continue;
                }
                if content_generation != last_content_generation {
                    pending_draft = None;
                    last_content_generation = content_generation;
                }
                let events = session.push(&samples);
                let committed = events.iter().any(|event| matches!(event, Event::Commit(_)));
                match publish_events(
                    weak,
                    &source_language,
                    &mut current_id,
                    &mut pending_draft,
                    events,
                    content_generation,
                    generation,
                ) {
                    Ok(()) => {}
                    Err(PublishOutcome::Stale) => break SessionOutcome::Exit(WorkerExit::Stopped),
                    Err(_) => {
                        let error_published =
                            record_failure(weak, generation, RECOGNITION_UNAVAILABLE);
                        break SessionOutcome::Exit(WorkerExit::Failed { error_published });
                    }
                }
                let switch = match auto.as_mut() {
                    Some(state) => {
                        if committed {
                            state.reset_audio();
                            None
                        } else {
                            state.observe(&samples)
                        }
                    }
                    None => None,
                };
                if let Some(candidate) = switch {
                    let mut state = auto.take().expect("auto state");
                    let buffered = tail_samples(&state.rolling, AUTO_DETECT_PUSH_SAMPLES);
                    state.current_language = candidate.model_language.to_owned();
                    state.reset_audio();
                    state.cooldown_samples = AUTO_SWITCH_COOLDOWN_SAMPLES;
                    for event in [
                        LiveTranslateServerEvent::SubtitlePreviewCleared,
                        LiveTranslateServerEvent::SubtitlePreviewWithdrawn {
                            source_utterance_id: current_id,
                        },
                    ] {
                        match publish_event(weak, event, Some(content_generation), generation) {
                            PublishOutcome::Sent | PublishOutcome::Skipped => {}
                            PublishOutcome::Stale => {
                                return SessionOutcome::Exit(WorkerExit::Stopped)
                            }
                            PublishOutcome::Failed => {
                                let error_published =
                                    record_failure(weak, generation, RECOGNITION_UNAVAILABLE);
                                return SessionOutcome::Exit(WorkerExit::Failed {
                                    error_published,
                                });
                            }
                        }
                    }
                    return SessionOutcome::Switch {
                        candidate: Box::new(candidate),
                        buffered,
                        content_generation,
                        current_id,
                        auto: Box::new(state),
                    };
                }
            }
            Command::Clear {
                content_generation,
                ack,
            } => {
                let reopened = open_scribe_session(models.as_ref(), lang, context_phrases);
                match reopened {
                    Ok(reopened) => {
                        session = reopened;
                        pending_draft = None;
                        if let Some(state) = auto.as_mut() {
                            state.reset_audio();
                            state.cooldown_samples = 0;
                        }
                        last_content_generation =
                            current_content_generation(weak).unwrap_or(content_generation);
                        let _ = ack.send(());
                    }
                    Err(_) => {
                        let error_published =
                            record_failure(weak, generation, RECOGNITION_UNAVAILABLE);
                        let _ = ack.send(());
                        break SessionOutcome::Exit(WorkerExit::Failed { error_published });
                    }
                }
            }
            Command::Finish { content_generation } => {
                let Some(current) = current_content_generation(weak) else {
                    break SessionOutcome::Exit(WorkerExit::Stopped);
                };
                if content_generation != current || content_generation != last_content_generation {
                    pending_draft = None;
                }
                let events = session.finish();
                let finished = (|| -> Result<(), PublishOutcome> {
                    publish_events(
                        weak,
                        &source_language,
                        &mut current_id,
                        &mut pending_draft,
                        events,
                        content_generation,
                        generation,
                    )?;
                    if let Some(text) = pending_draft.take() {
                        if !text.is_empty() {
                            let utterance_id = current_id;
                            match publish_event(
                                weak,
                                LiveTranslateServerEvent::SourceUtteranceFinal {
                                    utterance_id,
                                    text,
                                    language: Some(source_language.clone()),
                                },
                                Some(content_generation),
                                generation,
                            ) {
                                PublishOutcome::Sent | PublishOutcome::Skipped => {}
                                PublishOutcome::Stale => return Err(PublishOutcome::Stale),
                                PublishOutcome::Failed => return Err(PublishOutcome::Failed),
                            }
                        }
                    }
                    // Lifecycle events only depend on the session generation,
                    // so a concurrent content clear cannot drop SessionFinished.
                    match publish_event(
                        weak,
                        LiveTranslateServerEvent::SessionFinished,
                        None,
                        generation,
                    ) {
                        PublishOutcome::Sent => Ok(()),
                        PublishOutcome::Stale => Err(PublishOutcome::Stale),
                        PublishOutcome::Skipped | PublishOutcome::Failed => {
                            Err(PublishOutcome::Failed)
                        }
                    }
                })();
                match finished {
                    Ok(()) => break SessionOutcome::Exit(WorkerExit::Finished),
                    Err(PublishOutcome::Stale) => break SessionOutcome::Exit(WorkerExit::Stopped),
                    Err(_) => {
                        let error_published =
                            record_failure(weak, generation, RECOGNITION_UNAVAILABLE);
                        break SessionOutcome::Exit(WorkerExit::Failed { error_published });
                    }
                }
            }
        }
    }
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
    use crate::clients::transport::provider_events::{
        provider_event_channel, ProviderEventReceiver,
    };
    use crate::tinyasr::{CatalogFile, CatalogPack, PackFileMetadata, PackManager, PackMetadata};
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicUsize;
    use tinyasr::Event;

    fn word(text: &str, join: bool) -> Word {
        Word {
            text: text.to_string(),
            start: 0.0,
            end: 0.0,
            join,
        }
    }

    #[test]
    fn commit_maps_to_final_text_respecting_word_join() {
        let event = Event::Commit(vec![
            word("hello", false),
            word("world", false),
            word("again", false),
        ]);
        assert_eq!(
            map_event(&event),
            Some(MappedEvent::Final("hello world again".into()))
        );

        let joined = Event::Commit(vec![word("你好", true), word("世界", true)]);
        assert_eq!(
            map_event(&joined),
            Some(MappedEvent::Final("你好世界".into()))
        );

        let mixed = Event::Commit(vec![word("hello", false), word("世界", true)]);
        assert_eq!(
            map_event(&mixed),
            Some(MappedEvent::Final("hello世界".into()))
        );
    }

    #[test]
    fn partial_maps_to_draft_text_from_open_then_tail() {
        let event = Event::Partial {
            open: vec![word("hello", false), word("big", false)],
            tail: vec![word("world", false)],
        };
        assert_eq!(
            map_event(&event),
            Some(MappedEvent::Draft("hello big world".into()))
        );

        let joined = Event::Partial {
            open: vec![word("你", true)],
            tail: vec![word("好", true)],
        };
        assert_eq!(map_event(&joined), Some(MappedEvent::Draft("你好".into())));
    }

    #[test]
    fn eou_and_replace_are_ignored() {
        assert_eq!(map_event(&Event::Eou { at: 1.0, p: 0.9 }), None);
        assert_eq!(
            map_event(&Event::Replace(vec![word("replaced", false)])),
            None
        );
    }

    #[test]
    fn pcm16le_converts_to_normalized_f32() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0i16.to_le_bytes());
        bytes.extend_from_slice(&16384i16.to_le_bytes());
        bytes.extend_from_slice(&(-16384i16).to_le_bytes());
        bytes.extend_from_slice(&i16::MIN.to_le_bytes());
        bytes.extend_from_slice(&i16::MAX.to_le_bytes());
        bytes.push(0x7f); // trailing odd byte ignored
        assert_eq!(
            pcm16le_to_f32(&bytes),
            vec![0.0, 0.5, -0.5, -1.0, 32767.0 / 32768.0]
        );
    }

    #[test]
    fn model_language_matching_mirrors_tinyasr_code_rules() {
        let langs = vec!["en".to_string(), "zh-Hans".to_string(), "fr-CA".to_string()];
        assert!(model_has_language(&langs, "en"));
        assert!(model_has_language(&langs, "EN"));
        assert!(model_has_language(&langs, "zh_Hans"));
        assert!(model_has_language(&langs, "FR_ca"));
        assert!(!model_has_language(&langs, "zh-Hant"));
        assert!(!model_has_language(&langs, "fr"));
    }

    struct TestGate {
        open: Mutex<bool>,
        released: std::sync::Condvar,
    }

    impl TestGate {
        fn open() -> Arc<Self> {
            Arc::new(Self {
                open: Mutex::new(true),
                released: std::sync::Condvar::new(),
            })
        }

        fn closed() -> Arc<Self> {
            Arc::new(Self {
                open: Mutex::new(false),
                released: std::sync::Condvar::new(),
            })
        }

        fn close(&self) {
            *self.open.lock().unwrap() = false;
        }

        fn wait(&self) {
            let mut open = self.open.lock().unwrap();
            while !*open {
                open = self.released.wait(open).unwrap();
            }
        }

        fn release(&self) {
            *self.open.lock().unwrap() = true;
            self.released.notify_all();
        }
    }

    struct FakeStats {
        load_count: AtomicUsize,
        opened_count: AtomicUsize,
        push_entered: AtomicUsize,
        finish_entered: AtomicUsize,
        phrase_calls: Mutex<Vec<(Vec<String>, f32)>>,
    }

    impl Default for FakeStats {
        fn default() -> Self {
            Self {
                load_count: AtomicUsize::new(0),
                opened_count: AtomicUsize::new(0),
                push_entered: AtomicUsize::new(0),
                finish_entered: AtomicUsize::new(0),
                phrase_calls: Mutex::new(Vec::new()),
            }
        }
    }

    struct FakeBackend {
        langs: Vec<String>,
        resolve_error: Option<&'static str>,
        load_error: Option<&'static str>,
        finish_commits: bool,
        push_gate: Option<Arc<TestGate>>,
        finish_gate: Option<Arc<TestGate>>,
        stats: Arc<FakeStats>,
        loaded: Mutex<Vec<Weak<FakeModels>>>,
        auto_plan: Mutex<Option<AutoPlan>>,
    }

    impl FakeBackend {
        fn new(langs: &[&str]) -> Arc<Self> {
            Self::build(langs, false, None, None)
        }

        fn with_finish_commits(langs: &[&str]) -> Arc<Self> {
            Self::build(langs, true, None, None)
        }

        fn gated(
            langs: &[&str],
            finish_commits: bool,
            push_gate: Option<Arc<TestGate>>,
            finish_gate: Option<Arc<TestGate>>,
        ) -> Arc<Self> {
            Self::build(langs, finish_commits, push_gate, finish_gate)
        }

        fn build(
            langs: &[&str],
            finish_commits: bool,
            push_gate: Option<Arc<TestGate>>,
            finish_gate: Option<Arc<TestGate>>,
        ) -> Arc<Self> {
            Arc::new(Self {
                langs: langs.iter().map(|lang| (*lang).to_string()).collect(),
                resolve_error: None,
                load_error: None,
                finish_commits,
                push_gate,
                finish_gate,
                stats: Arc::new(FakeStats::default()),
                loaded: Mutex::new(Vec::new()),
                auto_plan: Mutex::new(None),
            })
        }
    }

    fn dummy_pack() -> InstalledPack {
        InstalledPack {
            directory: PathBuf::from("test-pack"),
            recognizer: PathBuf::from("test-pack/en-es-it-pt.tzf"),
            vad: PathBuf::from("test-pack/silero_vad.onnx"),
            metadata: PackMetadata {
                pack_id: "en-es-it-pt".into(),
                revision: tinyasr_catalog::PINNED_REVISION.into(),
                sha256: "catalog-recognizer".into(),
                vad_sha256: "catalog-vad".into(),
                host: "test".into(),
                recognizer: PackFileMetadata {
                    name: "en-es-it-pt.tzf".into(),
                    size: 0,
                    sha256: String::new(),
                    modified_nanos: 0,
                },
                vad: PackFileMetadata {
                    name: "silero_vad.onnx".into(),
                    size: 0,
                    sha256: String::new(),
                    modified_nanos: 0,
                },
            },
        }
    }

    struct FakeModels {
        langs: Vec<String>,
        finish_commits: bool,
        push_gate: Option<Arc<TestGate>>,
        finish_gate: Option<Arc<TestGate>>,
        stats: Arc<FakeStats>,
    }

    impl ScribeModels for FakeModels {
        fn langs(&self) -> Vec<String> {
            self.langs.clone()
        }

        fn open_session(&self, lang: &str) -> Result<Box<dyn ScribeSession + '_>, String> {
            self.stats.opened_count.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FakeSession {
                lang: lang.to_string(),
                finish_commits: self.finish_commits,
                push_gate: self.push_gate.clone(),
                finish_gate: self.finish_gate.clone(),
                stats: Arc::clone(&self.stats),
            }))
        }
    }

    struct FakeSession {
        lang: String,
        finish_commits: bool,
        push_gate: Option<Arc<TestGate>>,
        finish_gate: Option<Arc<TestGate>>,
        stats: Arc<FakeStats>,
    }

    impl ScribeSession for FakeSession {
        fn set_context_phrases(&mut self, phrases: &[&str], score: f32) {
            self.stats.phrase_calls.lock().unwrap().push((
                phrases.iter().map(|phrase| (*phrase).to_string()).collect(),
                score,
            ));
        }

        fn push(&mut self, samples: &[f32]) -> Vec<Event> {
            self.stats.push_entered.fetch_add(1, Ordering::SeqCst);
            if let Some(gate) = &self.push_gate {
                gate.wait();
            }
            let tag = samples.first().copied().unwrap_or(0.0);
            if tag < 0.15 {
                vec![Event::Partial {
                    open: vec![word("hello", false)],
                    tail: vec![word("world", false)],
                }]
            } else if tag < 0.25 {
                vec![Event::Partial {
                    open: vec![word("bonjour", false)],
                    tail: Vec::new(),
                }]
            } else if tag < 0.35 {
                vec![Event::Commit(vec![
                    word("hello", false),
                    word("world", false),
                ])]
            } else if tag < 0.45 {
                vec![Event::Commit(vec![word("done", false)])]
            } else {
                Vec::new()
            }
        }

        fn finish(&mut self) -> Vec<Event> {
            self.stats.finish_entered.fetch_add(1, Ordering::SeqCst);
            if let Some(gate) = &self.finish_gate {
                gate.wait();
            }
            if self.finish_commits {
                vec![Event::Commit(vec![word(
                    &format!("final-{}", self.lang),
                    false,
                )])]
            } else {
                Vec::new()
            }
        }
    }

    impl ScribeBackend for FakeBackend {
        fn resolve_pack(&self, _source: SourceLanguage) -> Result<InstalledPack, String> {
            if let Some(label) = self.resolve_error {
                return Err(label.to_string());
            }
            Ok(dummy_pack())
        }

        fn load_models(&self, _pack: &InstalledPack) -> Result<Arc<dyn ScribeModels>, String> {
            if let Some(label) = self.load_error {
                return Err(label.to_string());
            }
            self.stats.load_count.fetch_add(1, Ordering::SeqCst);
            let models = Arc::new(FakeModels {
                langs: self.langs.clone(),
                finish_commits: self.finish_commits,
                push_gate: self.push_gate.clone(),
                finish_gate: self.finish_gate.clone(),
                stats: Arc::clone(&self.stats),
            });
            self.loaded.lock().unwrap().push(Arc::downgrade(&models));
            Ok(models)
        }

        fn resolve_auto(&self) -> Result<AutoPlan, String> {
            self.auto_plan
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| "tinyasr_pack_not_installed".to_string())
        }
    }

    fn fake_runtime(backend: &Arc<FakeBackend>) -> Arc<ScribeRuntime> {
        Arc::new(ScribeRuntime::new(backend.clone()))
    }

    fn pcm(sample: f32) -> Vec<u8> {
        ((sample * 32768.0) as i16).to_le_bytes().to_vec()
    }

    async fn next_event(receiver: &mut ProviderEventReceiver) -> LiveTranslateServerEvent {
        tokio::time::timeout(Duration::from_secs(2), receiver.recv())
            .await
            .expect("timed out waiting for provider event")
            .expect("provider event channel closed")
    }

    async fn wait_until(mut condition: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while !condition() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("condition timed out");
    }

    fn connect_with_events(
        client: &TinyAsrClient,
    ) -> (
        ProviderEventReceiver,
        tokio::task::JoinHandle<Result<(), RecognitionClientError>>,
    ) {
        let (sender, receiver) = provider_event_channel();
        client.set_event_sender(sender);
        let client = client.clone();
        (
            receiver,
            tokio::spawn(async move { client.connect().await }),
        )
    }

    struct FakeDetector {
        language: Mutex<String>,
        candidates_seen: Mutex<Vec<Vec<String>>>,
    }

    impl FakeDetector {
        fn new(language: &str) -> Arc<Self> {
            Arc::new(Self {
                language: Mutex::new(language.to_string()),
                candidates_seen: Mutex::new(Vec::new()),
            })
        }

        fn set_language(&self, language: &str) {
            *self.language.lock().unwrap() = language.to_string();
        }
    }

    impl LanguageDetector for FakeDetector {
        fn detect(&self, _audio: &[f32], candidates: &[&str]) -> Option<(String, f32)> {
            self.candidates_seen
                .lock()
                .unwrap()
                .push(candidates.iter().map(|code| (*code).to_string()).collect());
            Some((self.language.lock().unwrap().clone(), 0.9))
        }
    }

    #[tokio::test]
    async fn automatic_source_detects_an_installed_pack_language_and_reports_it() {
        let backend = FakeBackend::new(&["zh-Hans"]);
        let detector = FakeDetector::new("zh-Hans");
        *backend.auto_plan.lock().unwrap() = Some(AutoPlan {
            detector: detector.clone(),
            candidates: vec![AutoCandidate {
                source: SourceLanguage::Chinese,
                model_language: "zh-Hans",
                pack_id: "zh",
                pack: dummy_pack(),
            }],
        });
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_and_phrases_for_test(
            SourceLanguage::Automatic,
            runtime,
            vec!["Mimi".into()],
        );
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );

        client.send_audio(&pcm(0.5).repeat(32_000)).await.unwrap();
        wait_until(|| backend.stats.opened_count.load(Ordering::SeqCst) >= 1).await;
        wait_until(|| !backend.stats.phrase_calls.lock().unwrap().is_empty()).await;
        assert_eq!(
            detector.candidates_seen.lock().unwrap()[0],
            vec!["zh-Hans".to_string()]
        );
        assert_eq!(
            backend.stats.phrase_calls.lock().unwrap()[0].0,
            vec!["Mimi".to_string()]
        );

        client.send_audio(&pcm(0.3)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 1,
                text: "hello world".into(),
                language: Some("zh".into()),
            }
        );
        client.disconnect().await;
    }

    #[tokio::test]
    async fn automatic_source_switches_language_live_on_new_speech() {
        let backend = FakeBackend::new(&["zh-Hans", "en"]);
        let detector = FakeDetector::new("zh-Hans");
        *backend.auto_plan.lock().unwrap() = Some(AutoPlan {
            detector: detector.clone(),
            candidates: vec![
                AutoCandidate {
                    source: SourceLanguage::Chinese,
                    model_language: "zh-Hans",
                    pack_id: "multi",
                    pack: dummy_pack(),
                },
                AutoCandidate {
                    source: SourceLanguage::English,
                    model_language: "en",
                    pack_id: "multi",
                    pack: dummy_pack(),
                },
            ],
        });
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::Automatic, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        client.send_audio(&pcm(0.5).repeat(32_000)).await.unwrap();
        wait_until(|| backend.stats.opened_count.load(Ordering::SeqCst) >= 1).await;

        client.send_audio(&pcm(0.1).repeat(640)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceDraft {
                utterance_id: 1,
                text: "hello world".into(),
                language: Some("zh".into()),
            }
        );
        client.send_audio(&pcm(0.3).repeat(640)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 1,
                text: "hello world".into(),
                language: Some("zh".into()),
            }
        );

        detector.set_language("en");
        client.send_audio(&pcm(0.5).repeat(19_200)).await.unwrap();
        // The live detector runs off the worker; keep sending silent packets
        // until one polls the switch result (avoids racing result publication).
        for _ in 0..100 {
            if backend.stats.opened_count.load(Ordering::SeqCst) >= 2 {
                break;
            }
            client.send_audio(&pcm(0.5).repeat(640)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        wait_until(|| backend.stats.opened_count.load(Ordering::SeqCst) >= 2).await;
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SubtitlePreviewCleared
        );
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SubtitlePreviewWithdrawn {
                source_utterance_id: 2,
            }
        );
        wait_until(|| backend.stats.opened_count.load(Ordering::SeqCst) >= 2).await;
        assert_eq!(backend.stats.load_count.load(Ordering::SeqCst), 1);

        client.send_audio(&pcm(0.3).repeat(640)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 2,
                text: "hello world".into(),
                language: Some("en".into()),
            }
        );
        client.disconnect().await;
    }

    #[tokio::test]
    async fn automatic_source_without_an_installed_pack_is_refused() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::Automatic, runtime);
        let error = client.connect().await.unwrap_err();
        assert!(matches!(
            error,
            RecognitionClientError::TinyAsr(label) if label == "tinyasr_pack_not_installed"
        ));
    }

    #[tokio::test]
    async fn missing_pack_is_refused_without_download_or_fallback() {
        let client = TinyAsrClient::new(SourceLanguage::English, Vec::new());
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
    async fn session_start_passes_context_phrases_with_default_score() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_and_phrases_for_test(
            SourceLanguage::English,
            runtime,
            vec!["Kubernetes".into(), "Mimi".into()],
        );
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        let calls = backend.stats.phrase_calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![(
                vec!["Kubernetes".to_string(), "Mimi".to_string()],
                tinyasr::DEFAULT_CONTEXT_SCORE,
            )]
        );
        client.disconnect().await;
    }

    #[tokio::test]
    async fn session_start_without_glossary_terms_passes_no_phrases() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        let calls = backend.stats.phrase_calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![(Vec::<String>::new(), tinyasr::DEFAULT_CONTEXT_SCORE)]
        );
        client.disconnect().await;
    }

    #[tokio::test]
    async fn glossary_change_applies_to_next_session_only() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let active = TinyAsrClient::with_runtime_and_phrases_for_test(
            SourceLanguage::English,
            runtime.clone(),
            vec!["OldTerm".into()],
        );
        let (mut active_events, active_connect) = connect_with_events(&active);
        active_connect.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut active_events).await,
            LiveTranslateServerEvent::SessionCreated
        );

        let next = TinyAsrClient::with_runtime_and_phrases_for_test(
            SourceLanguage::English,
            runtime,
            vec!["NewTerm".into()],
        );
        let (mut next_events, next_connect) = connect_with_events(&next);
        next_connect.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut next_events).await,
            LiveTranslateServerEvent::SessionCreated
        );

        let calls = backend.stats.phrase_calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![
                (vec!["OldTerm".to_string()], tinyasr::DEFAULT_CONTEXT_SCORE),
                (vec!["NewTerm".to_string()], tinyasr::DEFAULT_CONTEXT_SCORE),
            ]
        );

        // The active session keeps working and never adopts the new terms.
        active.send_audio(&pcm(0.1)).await.unwrap();
        assert!(matches!(
            next_event(&mut active_events).await,
            LiveTranslateServerEvent::SourceUtteranceDraft { text, .. } if text == "hello world"
        ));
        active.disconnect().await;
        next.disconnect().await;
    }

    #[tokio::test]
    async fn standalone_factory_passes_only_enabled_source_terms_to_tinyasr() {
        use crate::clients::recognition::recognition_client::RecognitionClient;
        use crate::core::models::TargetLanguage;
        use crate::core::services::configuration::LiveTranslationConfiguration;
        use crate::core::services::credentials::ProviderCredentials;
        use crate::core::services::glossary::{
            GlossaryCatalog, GlossaryEntry, GlossarySet, GLOSSARY_CATALOG_SCHEMA_VERSION,
        };
        use crate::core::services::provider::ProviderKind;
        let catalog = GlossaryCatalog {
            schema_version: GLOSSARY_CATALOG_SCHEMA_VERSION,
            enabled: true,
            include_recent_context: true,
            sets: vec![
                GlossarySet {
                    id: "enabled-set".into(),
                    name: "Enabled".into(),
                    enabled: true,
                    context: "set context note".into(),
                    entries: vec![
                        GlossaryEntry {
                            id: "one".into(),
                            source: "Kubernetes".into(),
                            target: "k8s集群".into(),
                            enabled: true,
                        },
                        GlossaryEntry {
                            id: "two".into(),
                            source: "DisabledTerm".into(),
                            target: "disabled-target".into(),
                            enabled: false,
                        },
                    ],
                },
                GlossarySet {
                    id: "disabled-set".into(),
                    name: "Disabled".into(),
                    enabled: false,
                    context: "disabled context".into(),
                    entries: vec![GlossaryEntry {
                        id: "three".into(),
                        source: "HiddenTerm".into(),
                        target: "hidden-target".into(),
                        enabled: true,
                    }],
                },
            ],
        }
        .validated()
        .unwrap();
        let configuration = LiveTranslationConfiguration::with_credentials(
            ProviderKind::TinyAsr,
            ProviderCredentials::TinyAsr,
            SourceLanguage::English,
            TargetLanguage::Original,
            crate::core::models::TranslationMode::Turbo,
        )
        .with_glossary(catalog.resolve_active())
        .validated()
        .unwrap();
        let client = RecognitionClient::standalone(&configuration).unwrap();
        let RecognitionClient::TinyAsr(client) = client else {
            panic!("expected TinyAsr client");
        };
        assert_eq!(client.inner.context_phrases, vec!["Kubernetes".to_string()]);
    }

    #[tokio::test]
    async fn standalone_factory_passes_no_phrases_for_disabled_glossary() {
        use crate::clients::recognition::recognition_client::RecognitionClient;
        use crate::core::models::TargetLanguage;
        use crate::core::services::configuration::LiveTranslationConfiguration;
        use crate::core::services::credentials::ProviderCredentials;
        use crate::core::services::glossary::{
            GlossaryCatalog, GlossaryEntry, GlossarySet, GLOSSARY_CATALOG_SCHEMA_VERSION,
        };
        use crate::core::services::provider::ProviderKind;
        let catalog = GlossaryCatalog {
            schema_version: GLOSSARY_CATALOG_SCHEMA_VERSION,
            enabled: false,
            include_recent_context: true,
            sets: vec![GlossarySet {
                id: "set".into(),
                name: "Set".into(),
                enabled: true,
                context: "context".into(),
                entries: vec![GlossaryEntry {
                    id: "one".into(),
                    source: "Kubernetes".into(),
                    target: "k8s集群".into(),
                    enabled: true,
                }],
            }],
        }
        .validated()
        .unwrap();
        let configuration = LiveTranslationConfiguration::with_credentials(
            ProviderKind::TinyAsr,
            ProviderCredentials::TinyAsr,
            SourceLanguage::English,
            TargetLanguage::Original,
            crate::core::models::TranslationMode::Turbo,
        )
        .with_glossary(catalog.resolve_active())
        .validated()
        .unwrap();
        let client = RecognitionClient::standalone(&configuration).unwrap();
        let RecognitionClient::TinyAsr(client) = client else {
            panic!("expected TinyAsr client");
        };
        assert!(client.inner.context_phrases.is_empty());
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
        let client = TinyAsrClient::new(SourceLanguage::Filipino, Vec::new());
        assert!(matches!(
            client.connect().await,
            Err(RecognitionClientError::TinyAsr(label)) if label == "tinyasr_language_unsupported"
        ));
    }

    #[tokio::test]
    async fn connect_failure_publishes_a_content_free_error_event() {
        let client = TinyAsrClient::new(SourceLanguage::English, Vec::new());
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

    #[tokio::test]
    async fn unsupported_model_language_fails_at_session_start() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::French, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        let result = task.await.unwrap();
        assert!(matches!(
            result,
            Err(RecognitionClientError::TinyAsr(label)) if label == "tinyasr_language_unsupported"
        ));
        assert_eq!(backend.stats.opened_count.load(Ordering::SeqCst), 0);
        assert!(matches!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::Error { code, message }
                if code == "tinyasr_language_unsupported" && message == "tinyasr_language_unsupported"
        ));
    }

    #[tokio::test]
    async fn streaming_maps_partials_to_drafts_and_commits_to_finals() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        let language = Some(SourceLanguage::English.raw_value().to_owned());

        client.send_audio(&pcm(0.1)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceDraft {
                utterance_id: 1,
                text: "hello world".into(),
                language: language.clone(),
            }
        );
        client.send_audio(&pcm(0.3)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 1,
                text: "hello world".into(),
                language: language.clone(),
            }
        );
        client.send_audio(&pcm(0.2)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceDraft {
                utterance_id: 2,
                text: "bonjour".into(),
                language,
            }
        );
        client.disconnect().await;
    }

    #[tokio::test]
    async fn shared_models_serve_independent_lanes_and_unload_when_unused() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let system = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime.clone());
        let microphone = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);

        let (mut system_events, system_connect) = connect_with_events(&system);
        system_connect.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut system_events).await,
            LiveTranslateServerEvent::SessionCreated
        );
        let (mut mic_events, mic_connect) = connect_with_events(&microphone);
        mic_connect.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut mic_events).await,
            LiveTranslateServerEvent::SessionCreated
        );
        assert_eq!(backend.stats.load_count.load(Ordering::SeqCst), 1);
        assert_eq!(backend.stats.opened_count.load(Ordering::SeqCst), 2);

        system.send_audio(&pcm(0.1)).await.unwrap();
        assert!(matches!(
            next_event(&mut system_events).await,
            LiveTranslateServerEvent::SourceUtteranceDraft { text, .. } if text == "hello world"
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), mic_events.recv())
                .await
                .is_err()
        );

        microphone.send_audio(&pcm(0.2)).await.unwrap();
        assert!(matches!(
            next_event(&mut mic_events).await,
            LiveTranslateServerEvent::SourceUtteranceDraft { text, .. } if text == "bonjour"
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), system_events.recv())
                .await
                .is_err()
        );

        system.disconnect().await;
        microphone.disconnect().await;
        {
            let loaded = backend.loaded.lock().unwrap();
            assert_eq!(loaded.len(), 1);
            assert!(
                loaded[0].upgrade().is_none(),
                "models must unload when unused"
            );
        }

        let reconnected =
            TinyAsrClient::with_runtime_for_test(SourceLanguage::English, fake_runtime(&backend));
        let (mut events, task) = connect_with_events(&reconnected);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut events).await,
            LiveTranslateServerEvent::SessionCreated
        );
        assert_eq!(backend.stats.load_count.load(Ordering::SeqCst), 2);
        reconnected.disconnect().await;
    }

    #[tokio::test]
    async fn finish_flushes_remaining_draft_as_final_then_ends_session() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        let language = Some(SourceLanguage::English.raw_value().to_owned());

        client.send_audio(&pcm(0.1)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceDraft {
                utterance_id: 1,
                text: "hello world".into(),
                language: language.clone(),
            }
        );
        client.finish(Duration::from_secs(2)).await;
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 1,
                text: "hello world".into(),
                language,
            }
        );
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionFinished
        );
        assert!(client.ping(Duration::from_millis(10)).await.is_err());
    }

    #[tokio::test]
    async fn finish_maps_session_commit_to_final_without_duplicate() {
        let backend = FakeBackend::with_finish_commits(&["en"]);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );

        client.send_audio(&pcm(0.1)).await.unwrap();
        assert!(matches!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceDraft {
                utterance_id: 1,
                ..
            }
        ));
        client.finish(Duration::from_secs(2)).await;
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 1,
                text: "final-en".into(),
                language: Some(SourceLanguage::English.raw_value().to_owned()),
            }
        );
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionFinished
        );
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn test_catalog() -> Vec<CatalogPack> {
        vec![CatalogPack {
            id: "en-es-it-pt".into(),
            languages: vec!["en".into()],
            recognizer: CatalogFile {
                name: "en-es-it-pt.tzf.gz".into(),
                size: 1,
                sha256: "catalog-recognizer".into(),
            },
            vad: CatalogFile {
                name: "silero_vad.onnx.gz".into(),
                size: 1,
                sha256: "catalog-vad".into(),
            },
        }]
    }

    fn write_pack(root: &Path, recognizer: &[u8], vad: &[u8]) -> Arc<PackManager> {
        let directory = root.join("en-es-it-pt");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("en-es-it-pt.tzf"), recognizer).unwrap();
        std::fs::write(directory.join("silero_vad.onnx"), vad).unwrap();
        let metadata = PackMetadata {
            pack_id: "en-es-it-pt".into(),
            revision: tinyasr_catalog::PINNED_REVISION.into(),
            sha256: "catalog-recognizer".into(),
            vad_sha256: "catalog-vad".into(),
            host: "test".into(),
            recognizer: PackFileMetadata {
                name: "en-es-it-pt.tzf".into(),
                size: recognizer.len() as u64,
                sha256: sha256_hex(recognizer),
                modified_nanos: 0,
            },
            vad: PackFileMetadata {
                name: "silero_vad.onnx".into(),
                size: vad.len() as u64,
                sha256: sha256_hex(vad),
                modified_nanos: 0,
            },
        };
        std::fs::write(
            directory.join("metadata.json"),
            serde_json::to_vec(&metadata).unwrap(),
        )
        .unwrap();
        Arc::new(PackManager::with_catalog(root, test_catalog()))
    }

    #[tokio::test]
    async fn corrupt_pack_is_refused_as_not_installed_without_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("models").join("tinyasr");
        let manager = write_pack(&root, b"not a real tzf model", b"not a real vad");
        let recognizer = root.join("en-es-it-pt").join("en-es-it-pt.tzf");
        let bytes = std::fs::read(&recognizer).unwrap();
        std::fs::write(&recognizer, &bytes[..bytes.len() / 2]).unwrap();
        assert!(manager.installed_pack("en-es-it-pt").is_none());

        let runtime = Arc::new(ScribeRuntime::new(Arc::new(SystemBackend::with_manager(
            manager,
        ))));
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (sender, mut receiver) = provider_event_channel();
        client.set_event_sender(sender);
        assert!(matches!(
            client.connect().await,
            Err(RecognitionClientError::TinyAsr(label)) if label == "tinyasr_pack_not_installed"
        ));
        assert!(matches!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::Error { code, message }
                if code == "tinyasr_pack_not_installed" && message == "tinyasr_pack_not_installed"
        ));
        assert!(matches!(
            client.send_audio(&pcm(0.1)).await,
            Err(RecognitionClientError::TinyAsr(label)) if label == "tinyasr_pack_not_installed"
        ));
    }

    #[tokio::test]
    async fn unloadable_pack_fails_explicitly_without_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("models").join("tinyasr");
        let manager = write_pack(&root, b"not a real tzf model", b"not a real vad");
        assert!(manager.installed_pack("en-es-it-pt").is_some());

        let runtime = Arc::new(ScribeRuntime::new(Arc::new(SystemBackend::with_manager(
            manager,
        ))));
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (sender, mut receiver) = provider_event_channel();
        client.set_event_sender(sender);
        assert!(matches!(
            client.connect().await,
            Err(RecognitionClientError::TinyAsr(label)) if label == "tinyasr_recognition_unavailable"
        ));
        assert!(matches!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::Error { code, message }
                if code == "tinyasr_recognition_unavailable"
                    && message == "tinyasr_recognition_unavailable"
        ));
        assert!(matches!(
            client.send_audio(&pcm(0.1)).await,
            Err(RecognitionClientError::TinyAsr(label)) if label == "tinyasr_recognition_unavailable"
        ));
    }

    #[tokio::test]
    async fn clear_content_reopens_session_and_keeps_utterance_identity_monotonic() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_and_phrases_for_test(
            SourceLanguage::English,
            runtime,
            vec!["Kubernetes".into()],
        );
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        let language = Some(SourceLanguage::English.raw_value().to_owned());

        client.send_audio(&pcm(0.3)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 1,
                text: "hello world".into(),
                language: language.clone(),
            }
        );
        client.send_audio(&pcm(0.1)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceDraft {
                utterance_id: 2,
                text: "hello world".into(),
                language: language.clone(),
            }
        );

        assert_eq!(client.clear_content().await, 1);
        assert_eq!(backend.stats.opened_count.load(Ordering::SeqCst), 2);
        let calls = backend.stats.phrase_calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].0, vec!["Kubernetes".to_string()]);
        assert_eq!(calls[1].1, tinyasr::DEFAULT_CONTEXT_SCORE);

        client.send_audio(&pcm(0.3)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 2,
                text: "hello world".into(),
                language,
            }
        );
        client.disconnect().await;
    }

    #[tokio::test]
    async fn unconfirmed_clear_fails_the_session_instead_of_feeding_the_old_one() {
        let push_gate = TestGate::closed();
        let backend = FakeBackend::gated(&["en"], false, Some(push_gate.clone()), None);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );

        client.send_audio(&pcm(0.3)).await.unwrap();
        wait_until(|| backend.stats.push_entered.load(Ordering::SeqCst) >= 1).await;

        let clearing = client.clone();
        let clear = tokio::spawn(async move { clearing.clear_content().await });
        tokio::time::sleep(CLEAR_TIMEOUT + Duration::from_millis(100)).await;
        push_gate.release();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), clear)
                .await
                .unwrap()
                .unwrap(),
            1
        );
        assert!(matches!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::Error { code, message }
                if code == RECOGNITION_UNAVAILABLE && message == RECOGNITION_UNAVAILABLE
        ));
        assert!(matches!(
            client.send_audio(&pcm(0.1)).await,
            Err(RecognitionClientError::TinyAsr(label)) if label == RECOGNITION_UNAVAILABLE
        ));
        client.disconnect().await;
    }

    #[tokio::test]
    async fn audio_queued_before_clear_is_dropped_and_old_session_is_discarded() {
        let push_gate = TestGate::open();
        let backend = FakeBackend::gated(&["en"], false, Some(push_gate.clone()), None);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_and_phrases_for_test(
            SourceLanguage::English,
            runtime,
            vec!["Mimi".into()],
        );
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        let language = Some(SourceLanguage::English.raw_value().to_owned());

        client.send_audio(&pcm(0.3)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 1,
                text: "hello world".into(),
                language: language.clone(),
            }
        );
        push_gate.close();
        client.send_audio(&pcm(0.1)).await.unwrap();
        wait_until(|| backend.stats.push_entered.load(Ordering::SeqCst) >= 2).await;

        let clearing = client.clone();
        let clear = tokio::spawn(async move { clearing.clear_content().await });
        wait_until(|| client.inner.content_generation.load(Ordering::SeqCst) == 1).await;
        push_gate.release();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), clear)
                .await
                .unwrap()
                .unwrap(),
            1
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), receiver.recv())
                .await
                .is_err(),
            "stale audio must not publish after clear_content"
        );
        assert_eq!(backend.stats.opened_count.load(Ordering::SeqCst), 2);
        assert_eq!(backend.stats.phrase_calls.lock().unwrap().len(), 2);

        client.send_audio(&pcm(0.3)).await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 2,
                text: "hello world".into(),
                language,
            }
        );
        client.disconnect().await;
    }

    #[tokio::test]
    async fn send_audio_backpressures_at_the_bounded_sample_budget_and_holds_pending_gate() {
        let push_gate = TestGate::closed();
        let backend = FakeBackend::gated(&["en"], false, Some(push_gate.clone()), None);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        let pending = PendingPcmGate::default();
        client.set_audio_pending_gate(pending.clone());

        fn quiet_pcm(samples: usize) -> Vec<u8> {
            pcm(0.5).repeat(samples)
        }

        client.send_audio(&pcm(0.5)).await.unwrap();
        wait_until(|| backend.stats.push_entered.load(Ordering::SeqCst) >= 1).await;
        // A sentence re-decode can stall the CPU worker; 40 ms packets must
        // buffer for over a second instead of failing the session at 4 chunks.
        let frame = quiet_pcm(640);
        for _ in 0..49 {
            client.send_audio(&frame).await.unwrap();
        }
        assert_eq!(pending.pending_count(), 50);
        let remaining = MAX_BUFFERED_AUDIO_SAMPLES - 1 - 49 * 640;
        client.send_audio(&quiet_pcm(remaining)).await.unwrap();
        assert_eq!(pending.pending_count(), 51);

        let blocked_client = client.clone();
        let blocked = tokio::spawn(async move { blocked_client.send_audio(&pcm(0.5)).await });
        wait_until(|| pending.pending_count() == 52).await;
        assert!(!blocked.is_finished());

        push_gate.release();
        tokio::time::timeout(Duration::from_secs(2), blocked)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        wait_until(|| pending.pending_count() == 0).await;
        client.disconnect().await;
    }

    #[tokio::test]
    async fn finish_timeout_allows_a_late_valid_final_before_retiring_generation() {
        let finish_gate = TestGate::closed();
        let backend = FakeBackend::gated(&["en"], true, None, Some(finish_gate.clone()));
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );

        let finishing_client = client.clone();
        let finishing = tokio::spawn(async move {
            finishing_client.finish(Duration::from_millis(50)).await;
        });
        wait_until(|| backend.stats.finish_entered.load(Ordering::SeqCst) >= 1).await;
        tokio::time::timeout(Duration::from_secs(2), finishing)
            .await
            .unwrap()
            .unwrap();
        assert!(client.ping(Duration::from_millis(10)).await.is_err());

        finish_gate.release();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceFinal {
                utterance_id: 1,
                text: "final-en".into(),
                language: Some(SourceLanguage::English.raw_value().to_owned()),
            }
        );
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionFinished
        );
        wait_until(|| client.inner.generation.load(Ordering::SeqCst) == 2).await;
        client.disconnect().await;
    }

    #[tokio::test]
    async fn session_finished_is_not_gated_by_content_generation() {
        let finish_gate = TestGate::closed();
        let backend = FakeBackend::gated(&["en"], true, None, Some(finish_gate.clone()));
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (mut receiver, task) = connect_with_events(&client);
        task.await.unwrap().unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        client.send_audio(&pcm(0.1)).await.unwrap();
        assert!(matches!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SourceUtteranceDraft { .. }
        ));

        let finishing_client = client.clone();
        let finishing = tokio::spawn(async move {
            finishing_client.finish(Duration::from_secs(2)).await;
        });
        wait_until(|| backend.stats.finish_entered.load(Ordering::SeqCst) >= 1).await;
        let sender = client.inner.sender.lock().unwrap().clone().unwrap();
        sender.advance_content_revision();
        client
            .inner
            .content_generation
            .fetch_add(1, Ordering::SeqCst);
        finish_gate.release();
        tokio::time::timeout(Duration::from_secs(2), finishing)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionFinished
        );
        client.disconnect().await;
    }

    #[tokio::test]
    async fn publish_backpressure_fails_worker_and_finish_does_not_claim_success() {
        let backend = FakeBackend::new(&["en"]);
        let runtime = fake_runtime(&backend);
        let client = TinyAsrClient::with_runtime_for_test(SourceLanguage::English, runtime);
        let (sender, mut receiver) = provider_event_channel();
        client.set_event_sender(sender.clone());
        client.connect().await.unwrap();
        assert_eq!(
            next_event(&mut receiver).await,
            LiveTranslateServerEvent::SessionCreated
        );
        while sender
            .send(LiveTranslateServerEvent::SessionCreated)
            .is_ok()
        {}
        client.send_audio(&pcm(0.1)).await.unwrap();
        wait_until(|| !client.inner.connected.load(Ordering::SeqCst)).await;
        assert_eq!(
            *client.inner.failure.lock().unwrap(),
            Some(RECOGNITION_UNAVAILABLE)
        );

        client.finish(Duration::from_secs(2)).await;
        while let Ok(event) = receiver.try_recv() {
            assert!(!matches!(event, LiveTranslateServerEvent::SessionFinished));
        }
        assert!(client.ping(Duration::from_millis(10)).await.is_err());
        assert!(matches!(
            client.send_audio(&pcm(0.1)).await,
            Err(RecognitionClientError::TinyAsr(label)) if label == RECOGNITION_UNAVAILABLE
        ));
    }
}
