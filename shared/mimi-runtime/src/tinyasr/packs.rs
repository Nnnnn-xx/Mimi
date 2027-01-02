//! Language Pack download, sha256 verification, gzip install, deletion and
//! live Pack Status. One download at a time globally; never resumes.

use super::{
    mapping, PackRuntime, SourceLanguage, SupportCache, TinyAsrPackStatus, TinyAsrSupport,
    LID_FILE, LID_PACK_ID, PACKS, PINNED_REVISION, VAD_FILE,
};
use crate::clients::transport::provider_network::ProviderNetwork;
use flate2::read::GzDecoder;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

pub const HF_MIRROR_HOST: &str = "https://hf-mirror.com";
pub const HF_UPSTREAM_HOST: &str = "https://huggingface.co";
pub const DEFAULT_HOSTS: [&str; 2] = [HF_MIRROR_HOST, HF_UPSTREAM_HOST];

const METADATA_FILE: &str = "metadata.json";
const VAD_INSTALLED_NAME: &str = "silero_vad.onnx";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPack {
    pub id: String,
    pub languages: Vec<String>,
    pub recognizer: CatalogFile,
    pub vad: CatalogFile,
}

impl CatalogPack {
    pub fn size_bytes(&self) -> u64 {
        self.recognizer.size + self.vad.size
    }

    fn lid() -> Self {
        Self {
            id: LID_PACK_ID.to_owned(),
            languages: vec!["auto".to_owned()],
            recognizer: CatalogFile::from(LID_FILE),
            vad: CatalogFile::from(VAD_FILE),
        }
    }

    fn from_catalog(pack: &super::TinyAsrPack) -> Self {
        Self {
            id: pack.id.to_string(),
            languages: pack
                .languages
                .iter()
                .map(|language| (*language).to_string())
                .collect(),
            recognizer: CatalogFile::from(pack.recognizer),
            vad: CatalogFile::from(pack.vad),
        }
    }
}

impl From<super::TinyAsrFile> for CatalogFile {
    fn from(file: super::TinyAsrFile) -> Self {
        Self {
            name: file.name.to_owned(),
            size: file.size,
            sha256: file.sha256.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackFileMetadata {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub modified_nanos: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackMetadata {
    pub pack_id: String,
    pub revision: String,
    pub sha256: String,
    pub vad_sha256: String,
    pub host: String,
    pub recognizer: PackFileMetadata,
    pub vad: PackFileMetadata,
}

#[derive(Debug, Clone)]
pub struct InstalledPack {
    pub directory: PathBuf,
    pub recognizer: PathBuf,
    pub vad: PathBuf,
    pub metadata: PackMetadata,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TinyAsrPackEvent {
    pub pack_id: String,
    pub status: TinyAsrPackStatus,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub revision: u64,
}

struct ActiveDownload {
    id: u64,
    pack_id: String,
    cancel: watch::Sender<bool>,
    handle: Option<JoinHandle<()>>,
}

struct ManagerState {
    cache: SupportCache,
    active: Option<ActiveDownload>,
    accepting_downloads: bool,
    next_id: u64,
}

type Listener = Arc<dyn Fn(TinyAsrPackEvent) + Send + Sync>;

pub struct PackManager {
    storage_root: PathBuf,
    catalog: Vec<CatalogPack>,
    hosts: Vec<String>,
    response_timeout: Duration,
    stream_idle_timeout: Duration,
    state: Mutex<ManagerState>,
    listener: Mutex<Option<Listener>>,
}

#[derive(Debug)]
enum DownloadFailure {
    Cancelled,
    Failed(&'static str),
}

struct ProgressTracker {
    last_emit: Instant,
    last_percent: u64,
}

impl ProgressTracker {
    fn new() -> Self {
        Self {
            last_emit: Instant::now(),
            last_percent: 0,
        }
    }

    fn should_emit(&mut self, downloaded: u64, total: u64) -> bool {
        let percent = downloaded
            .saturating_mul(100)
            .checked_div(total)
            .unwrap_or(100);
        let now = Instant::now();
        let emit = percent >= self.last_percent.saturating_add(1)
            || now.duration_since(self.last_emit) >= PROGRESS_INTERVAL
            || downloaded >= total;
        if emit {
            self.last_percent = percent;
            self.last_emit = now;
        }
        emit
    }
}

impl PackManager {
    pub fn new(storage_root: impl Into<PathBuf>) -> Self {
        let catalog = PACKS
            .iter()
            .map(CatalogPack::from_catalog)
            .collect::<Vec<_>>();
        Self::with_catalog(storage_root, catalog)
    }

    pub fn with_catalog(storage_root: impl Into<PathBuf>, mut catalog: Vec<CatalogPack>) -> Self {
        if !catalog.iter().any(|pack| pack.id == LID_PACK_ID) {
            catalog.push(CatalogPack::lid());
        }
        let manager = Self {
            storage_root: storage_root.into(),
            catalog,
            hosts: DEFAULT_HOSTS
                .iter()
                .map(|host| (*host).to_string())
                .collect(),
            response_timeout: RESPONSE_TIMEOUT,
            stream_idle_timeout: STREAM_IDLE_TIMEOUT,
            state: Mutex::new(ManagerState {
                cache: SupportCache::default(),
                active: None,
                accepting_downloads: true,
                next_id: 1,
            }),
            listener: Mutex::new(None),
        };
        // Only one download runs at a time, so any staging directory left
        // behind belongs to an interrupted earlier run.
        let _ = remove_dir_if_exists(&manager.storage_root.join("staging"));
        manager.discover_installed();
        manager
    }

    /// Injectable host/mirror list; tests point this at loopback HTTP servers.
    pub fn with_hosts(mut self, hosts: Vec<String>) -> Self {
        self.hosts = hosts;
        self
    }

    #[cfg(test)]
    pub(super) fn with_timeouts(
        mut self,
        response_timeout: Duration,
        stream_idle_timeout: Duration,
    ) -> Self {
        self.response_timeout = response_timeout;
        self.stream_idle_timeout = stream_idle_timeout;
        self
    }

    pub fn storage_root(&self) -> &Path {
        &self.storage_root
    }

    pub fn set_listener<F>(&self, listener: Option<F>)
    where
        F: Fn(TinyAsrPackEvent) + Send + Sync + 'static,
    {
        *self.listener.lock().unwrap() = listener.map(|callback| Arc::new(callback) as Listener);
    }

    fn notify(&self, event: TinyAsrPackEvent) {
        let listener = self.listener.lock().unwrap().clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }

    fn pack(&self, pack_id: &str) -> Option<&CatalogPack> {
        self.catalog.iter().find(|pack| pack.id == pack_id)
    }

    fn discover_installed(&self) {
        let mut state = self.state.lock().unwrap();
        for pack in &self.catalog {
            if let Some(metadata) = verify_installed(&self.storage_root, pack) {
                if let Some(key) = global_pack_key(&pack.id) {
                    state
                        .cache
                        .runtimes
                        .insert(key, PackRuntime::installed(Some(metadata.host)));
                }
            }
        }
        state.cache.revision = 0;
    }

    fn event_for(&self, cache: &SupportCache, pack_id: &str) -> TinyAsrPackEvent {
        let runtime = cache.runtime(pack_id);
        let total = if runtime.total_bytes == 0 {
            self.pack(pack_id).map_or(0, CatalogPack::size_bytes)
        } else {
            runtime.total_bytes
        };
        TinyAsrPackEvent {
            pack_id: pack_id.to_string(),
            status: runtime.status,
            downloaded_bytes: runtime.downloaded_bytes,
            total_bytes: total,
            host: runtime.host,
            error: runtime.error,
            revision: cache.revision,
        }
    }

    fn sync_installed(&self, cache: &mut SupportCache, events: &mut Vec<TinyAsrPackEvent>) {
        for pack in &self.catalog {
            if global_pack_key(&pack.id).is_none() {
                continue;
            }
            let status = cache.runtime(&pack.id).status;
            if status == TinyAsrPackStatus::Downloading {
                continue;
            }
            let installed = verify_installed(&self.storage_root, pack);
            match (status, installed) {
                (TinyAsrPackStatus::Installed, None) => {
                    if cache.set_status(&pack.id, TinyAsrPackStatus::NotInstalled) {
                        events.push(self.event_for(cache, &pack.id));
                    }
                }
                (TinyAsrPackStatus::NotInstalled, Some(metadata)) => {
                    if cache.set_runtime(&pack.id, PackRuntime::installed(Some(metadata.host))) {
                        events.push(self.event_for(cache, &pack.id));
                    }
                }
                _ => {}
            }
        }
    }

    pub fn snapshot(&self) -> TinyAsrSupport {
        self.cached_with_revision().0
    }

    pub fn has_active_download(&self) -> bool {
        self.state.lock().unwrap().active.is_some()
    }

    pub fn retire_for_reconfigure(&self) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if state.active.is_some() {
            return Err(String::from("tinyasr_pack_download_busy"));
        }
        state.accepting_downloads = false;
        Ok(())
    }

    fn lid_pack_size(&self) -> u64 {
        self.pack(LID_PACK_ID)
            .map(CatalogPack::size_bytes)
            .unwrap_or(super::LID_PACK_SIZE)
    }

    pub fn ensure_revision_floor(&self, revision: u64) {
        let mut state = self.state.lock().unwrap();
        if state.cache.revision < revision {
            state.cache.revision = revision;
        }
    }

    pub fn cached_with_revision(&self) -> (TinyAsrSupport, u64) {
        let mut events = Vec::new();
        let (support, revision) = {
            let mut state = self.state.lock().unwrap();
            if !state.accepting_downloads {
                let support = state.cache.snapshot_with_lid_size(self.lid_pack_size());
                let revision = support.revision;
                return (support, revision);
            }
            let mut cache = std::mem::take(&mut state.cache);
            self.sync_installed(&mut cache, &mut events);
            let support = cache.snapshot_with_lid_size(self.lid_pack_size());
            let revision = support.revision;
            state.cache = cache;
            (support, revision)
        };
        for event in events {
            self.notify(event);
        }
        (support, revision)
    }

    pub fn record_status(&self, pack_id: &str, status: TinyAsrPackStatus) -> bool {
        let mut state = self.state.lock().unwrap();
        if !state.accepting_downloads {
            return false;
        }
        let changed = state.cache.set_status(pack_id, status);
        let event = changed.then(|| self.event_for(&state.cache, pack_id));
        drop(state);
        if let Some(event) = event {
            self.notify(event);
            true
        } else {
            false
        }
    }

    pub fn installed_pack(&self, pack_id: &str) -> Option<InstalledPack> {
        let pack = self.pack(pack_id)?;
        let metadata = verify_installed(&self.storage_root, pack)?;
        let directory = self.storage_root.join(&pack.id);
        Some(InstalledPack {
            recognizer: directory.join(&metadata.recognizer.name),
            vad: directory.join(&metadata.vad.name),
            directory,
            metadata,
        })
    }

    /// Explicit user action only: starts a background download and returns the
    /// current snapshot. Refuses while any other download is in flight.
    pub async fn prepare_source(
        self: &Arc<Self>,
        source: SourceLanguage,
        network: ProviderNetwork,
    ) -> Result<TinyAsrSupport, String> {
        let pack = match source {
            SourceLanguage::Automatic => self
                .pack(LID_PACK_ID)
                .cloned()
                .ok_or_else(|| "tinyasr_language_unsupported".to_string())?,
            _ => {
                let mapping =
                    mapping(source).ok_or_else(|| "tinyasr_language_unsupported".to_string())?;
                self.pack(mapping.pack_id)
                    .cloned()
                    .ok_or_else(|| "tinyasr_language_unsupported".to_string())?
            }
        };

        let _ = self.cached_with_revision();
        {
            let state = self.state.lock().unwrap();
            if !state.accepting_downloads {
                return Err(String::from("tinyasr_pack_storage_unavailable"));
            }
            if state.cache.runtime(&pack.id).status == TinyAsrPackStatus::Installed {
                return Ok(state.cache.snapshot_with_lid_size(self.lid_pack_size()));
            }
            if let Some(active) = &state.active {
                return Err(if active.pack_id == pack.id {
                    "tinyasr_pack_downloading".into()
                } else {
                    "tinyasr_pack_download_busy".into()
                });
            }
        }

        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (ready_tx, ready_rx) = oneshot::channel::<()>();
        let (support, event) = {
            let mut state = self.state.lock().unwrap();
            if !state.accepting_downloads {
                return Err(String::from("tinyasr_pack_storage_unavailable"));
            }
            if let Some(active) = &state.active {
                return Err(if active.pack_id == pack.id {
                    "tinyasr_pack_downloading".into()
                } else {
                    "tinyasr_pack_download_busy".into()
                });
            }
            let id = state.next_id;
            state.next_id = state.next_id.wrapping_add(1);
            state
                .cache
                .set_runtime(&pack.id, PackRuntime::downloading(pack.size_bytes()));
            let manager = Arc::clone(self);
            let task_pack = pack.clone();
            let handle = tokio::spawn(async move {
                if ready_rx.await.is_err() {
                    return;
                }
                manager
                    .run_download(id, task_pack, network, cancel_rx)
                    .await;
            });
            state.active = Some(ActiveDownload {
                id,
                pack_id: pack.id.clone(),
                cancel: cancel_tx,
                handle: Some(handle),
            });
            let event = self.event_for(&state.cache, &pack.id);
            let support = state.cache.snapshot_with_lid_size(self.lid_pack_size());
            (support, event)
        };
        self.notify(event);
        let _ = ready_tx.send(());
        Ok(support)
    }

    /// Cancel the in-flight download for a pack and wait until temporary files
    /// are removed and the status is back to not installed.
    pub async fn cancel(self: &Arc<Self>, pack_id: &str) -> Result<TinyAsrSupport, String> {
        if self.pack(pack_id).is_none() {
            return Err("tinyasr_pack_unknown".into());
        }
        let handle = {
            let mut state = self.state.lock().unwrap();
            match state.active.as_mut() {
                Some(active) if active.pack_id == pack_id => {
                    let _ = active.cancel.send(true);
                    active.handle.take()
                }
                _ => None,
            }
        };
        if let Some(handle) = handle {
            let _ = handle.await;
        } else {
            for _ in 0..3000 {
                let still = {
                    let state = self.state.lock().unwrap();
                    state
                        .active
                        .as_ref()
                        .is_some_and(|active| active.pack_id == pack_id)
                };
                if !still {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        Ok(self.snapshot())
    }

    /// Remove an installed pack (and any temporary staging) from disk.
    pub fn delete(&self, pack_id: &str) -> Result<TinyAsrSupport, String> {
        let pack = self
            .pack(pack_id)
            .cloned()
            .ok_or_else(|| "tinyasr_pack_unknown".to_string())?;
        let mut events = Vec::new();
        let support = {
            let mut state = self.state.lock().unwrap();
            if !state.accepting_downloads {
                return Err(String::from("tinyasr_pack_storage_unavailable"));
            }
            if state
                .active
                .as_ref()
                .is_some_and(|active| active.pack_id == pack.id)
            {
                return Err("tinyasr_pack_downloading".into());
            }
            remove_dir_if_exists(&self.storage_root.join(&pack.id))
                .map_err(|_| "tinyasr_pack_delete_failed".to_string())?;
            remove_dir_if_exists(&self.storage_root.join("staging").join(&pack.id))
                .map_err(|_| "tinyasr_pack_delete_failed".to_string())?;
            if state.cache.set_runtime(&pack.id, PackRuntime::default()) {
                events.push(self.event_for(&state.cache, &pack.id));
            }
            state.cache.snapshot_with_lid_size(self.lid_pack_size())
        };
        for event in events {
            self.notify(event);
        }
        Ok(support)
    }

    fn update_progress(
        &self,
        pack_id: &str,
        downloaded: u64,
        total: u64,
        host: Option<&str>,
        emit: bool,
    ) {
        let mut state = self.state.lock().unwrap();
        let mut runtime = state.cache.runtime(pack_id);
        if runtime.status != TinyAsrPackStatus::Downloading {
            return;
        }
        runtime.downloaded_bytes = downloaded.min(total);
        runtime.total_bytes = total;
        if let Some(host) = host {
            runtime.host = Some(host.to_string());
        }
        state.cache.set_runtime(pack_id, runtime);
        let event = emit.then(|| self.event_for(&state.cache, pack_id));
        drop(state);
        if let Some(event) = event {
            self.notify(event);
        }
    }

    fn finish_download(&self, id: u64, pack_id: &str, runtime: PackRuntime) {
        let mut state = self.state.lock().unwrap();
        let changed = state.cache.set_runtime(pack_id, runtime);
        if state.active.as_ref().is_some_and(|active| active.id == id) {
            state.active = None;
        }
        let event = changed.then(|| self.event_for(&state.cache, pack_id));
        drop(state);
        if let Some(event) = event {
            self.notify(event);
        }
    }

    async fn run_download(
        self: Arc<Self>,
        id: u64,
        pack: CatalogPack,
        network: ProviderNetwork,
        cancel_rx: watch::Receiver<bool>,
    ) {
        let outcome = self.download_and_install(&pack, network, cancel_rx).await;
        let runtime = match outcome {
            Ok(host) => PackRuntime {
                status: TinyAsrPackStatus::Installed,
                downloaded_bytes: pack.size_bytes(),
                total_bytes: pack.size_bytes(),
                host: Some(host),
                error: None,
            },
            Err(DownloadFailure::Cancelled) => PackRuntime::default(),
            Err(DownloadFailure::Failed(code)) => PackRuntime {
                status: TinyAsrPackStatus::NotInstalled,
                error: Some(code.to_string()),
                ..Default::default()
            },
        };
        self.finish_download(id, &pack.id, runtime);
    }

    async fn download_and_install(
        &self,
        pack: &CatalogPack,
        network: ProviderNetwork,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, DownloadFailure> {
        if *cancel_rx.borrow() {
            return Err(DownloadFailure::Cancelled);
        }
        let staging_root = self.storage_root.join("staging");
        let staging = staging_root.join(&pack.id);
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging)
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
        let result = self
            .download_and_install_inner(pack, network, &mut cancel_rx, &staging)
            .await;
        if result.is_err() {
            let _ = fs::remove_dir_all(&staging);
            let _ = fs::remove_dir(&staging_root);
        }
        result
    }

    async fn download_and_install_inner(
        &self,
        pack: &CatalogPack,
        network: ProviderNetwork,
        cancel_rx: &mut watch::Receiver<bool>,
        staging: &Path,
    ) -> Result<String, DownloadFailure> {
        let total = pack.size_bytes();
        let first_host = self
            .hosts
            .first()
            .map(|host| authority(host))
            .unwrap_or_default();
        let mut fallback_host: Option<String> = None;
        let mut last_host: Option<String> = None;

        let recognizer_installed = installed_recognizer_name(&pack.id);
        let files = [
            (&pack.recognizer, recognizer_installed.as_str()),
            (&pack.vad, VAD_INSTALLED_NAME),
        ];
        let mut file_metadata = Vec::with_capacity(2);
        let mut context = DownloadContext {
            pack_id: &pack.id,
            network: &network,
            cancel_rx,
            total,
            completed: 0,
            tracker: ProgressTracker::new(),
        };
        for (file, installed_name) in files {
            let (gz_path, host) = self.download_file(file, staging, &mut context).await?;
            if host != first_host {
                fallback_host = Some(host.clone());
            }
            last_host = Some(host);
            if *context.cancel_rx.borrow() {
                return Err(DownloadFailure::Cancelled);
            }
            let installed_path = staging.join(installed_name);
            let decompressed = decompress_file(&gz_path, &installed_path)?;
            let _ = fs::remove_file(&gz_path);
            file_metadata.push(PackFileMetadata {
                name: installed_name.to_string(),
                size: decompressed.size,
                sha256: decompressed.sha256,
                modified_nanos: decompressed.modified_nanos,
            });
            context.completed += file.size;
            let current_host = fallback_host.as_deref().or(last_host.as_deref());
            self.update_progress(
                &pack.id,
                context.completed,
                context.total,
                current_host,
                context
                    .tracker
                    .should_emit(context.completed, context.total),
            );
        }
        if *context.cancel_rx.borrow() {
            return Err(DownloadFailure::Cancelled);
        }
        let mut metadata_iter = file_metadata.into_iter();
        let metadata = PackMetadata {
            pack_id: pack.id.clone(),
            revision: PINNED_REVISION.to_string(),
            sha256: pack.recognizer.sha256.clone(),
            vad_sha256: pack.vad.sha256.clone(),
            host: fallback_host
                .or(last_host)
                .unwrap_or_else(|| first_host.clone()),
            recognizer: metadata_iter.next().expect("two files"),
            vad: metadata_iter.next().expect("two files"),
        };
        let bytes = serde_json::to_vec_pretty(&metadata)
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
        fs::write(staging.join(METADATA_FILE), bytes)
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
        if *context.cancel_rx.borrow() {
            return Err(DownloadFailure::Cancelled);
        }
        let final_dir = self.storage_root.join(&pack.id);
        if final_dir.exists() {
            remove_dir_if_exists(&final_dir)
                .map_err(|_| DownloadFailure::Failed("tinyasr_pack_install_failed"))?;
        }
        fs::create_dir_all(&self.storage_root)
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_install_failed"))?;
        fs::rename(staging, &final_dir)
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_install_failed"))?;
        let _ = fs::remove_dir(self.storage_root.join("staging"));
        Ok(metadata.host)
    }

    async fn download_file(
        &self,
        file: &CatalogFile,
        staging: &Path,
        context: &mut DownloadContext<'_>,
    ) -> Result<(PathBuf, String), DownloadFailure> {
        let pack_id = context.pack_id;
        let completed = context.completed;
        let total = context.total;
        for host in &self.hosts {
            if *context.cancel_rx.borrow() {
                return Err(DownloadFailure::Cancelled);
            }
            let gz_path = staging.join(format!("{}.download", file.name));
            let url = super::pack_file_url(host, &file.name);
            let host_authority = authority(host);
            self.update_progress(pack_id, completed, total, Some(&host_authority), false);
            match self.download_from_host(&url, file, &gz_path, context).await {
                Ok(()) => return Ok((gz_path, host_authority)),
                Err(DownloadFailure::Cancelled) => {
                    let _ = fs::remove_file(&gz_path);
                    return Err(DownloadFailure::Cancelled);
                }
                Err(DownloadFailure::Failed(code)) => {
                    let _ = fs::remove_file(&gz_path);
                    if matches!(
                        code,
                        "tinyasr_pack_checksum_mismatch" | "tinyasr_pack_storage_failed"
                    ) {
                        return Err(DownloadFailure::Failed(code));
                    }
                }
            }
        }
        Err(DownloadFailure::Failed("tinyasr_pack_download_failed"))
    }

    async fn download_from_host(
        &self,
        url: &str,
        file: &CatalogFile,
        gz_path: &Path,
        context: &mut DownloadContext<'_>,
    ) -> Result<(), DownloadFailure> {
        let pack_id = context.pack_id;
        let network = context.network;
        let total = context.total;
        let completed = context.completed;
        let mut current = url::Url::parse(url)
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_download_failed"))?;
        let mut response = None;
        for _ in 0..=MAX_REDIRECTS {
            if *context.cancel_rx.borrow() {
                return Err(DownloadFailure::Cancelled);
            }
            let client = network
                .http_client_builder(&current)
                .map_err(|_| DownloadFailure::Failed("tinyasr_pack_download_failed"))?
                .connect_timeout(CONNECT_TIMEOUT)
                .build()
                .map_err(|_| DownloadFailure::Failed("tinyasr_pack_download_failed"))?;
            let request =
                tokio::time::timeout(self.response_timeout, client.get(current.clone()).send());
            let sent = tokio::select! {
                biased;
                _ = wait_cancel(context.cancel_rx) => return Err(DownloadFailure::Cancelled),
                result = request => result,
            };
            let response_value = sent
                .map_err(|_| DownloadFailure::Failed("tinyasr_pack_download_failed"))?
                .map_err(|_| DownloadFailure::Failed("tinyasr_pack_download_failed"))?;
            if response_value.status().is_redirection() {
                let location = response_value
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|location| current.join(location).ok());
                match location {
                    Some(next) if matches!(next.scheme(), "http" | "https") => {
                        current = next;
                        continue;
                    }
                    _ => return Err(DownloadFailure::Failed("tinyasr_pack_download_failed")),
                }
            }
            if !response_value.status().is_success() {
                return Err(DownloadFailure::Failed("tinyasr_pack_download_failed"));
            }
            response = Some(response_value);
            break;
        }
        let response = response.ok_or(DownloadFailure::Failed("tinyasr_pack_download_failed"))?;

        let mut output = File::create(gz_path)
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;
        let mut stream = response.bytes_stream();
        loop {
            let next = tokio::select! {
                biased;
                _ = wait_cancel(context.cancel_rx) => return Err(DownloadFailure::Cancelled),
                next = tokio::time::timeout(self.stream_idle_timeout, stream.next()) => match next {
                    Ok(next) => next,
                    Err(_) => return Err(DownloadFailure::Failed("tinyasr_pack_download_failed")),
                },
            };
            let Some(chunk) = next else { break };
            let bytes =
                chunk.map_err(|_| DownloadFailure::Failed("tinyasr_pack_download_failed"))?;
            downloaded += bytes.len() as u64;
            if downloaded > file.size {
                return Err(DownloadFailure::Failed("tinyasr_pack_checksum_mismatch"));
            }
            hasher.update(&bytes);
            output
                .write_all(&bytes)
                .map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
            let overall = completed + downloaded;
            let emit = context.tracker.should_emit(overall, total);
            self.update_progress(pack_id, overall, total, None, emit);
        }
        output
            .flush()
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
        drop(output);
        if downloaded != file.size {
            return Err(DownloadFailure::Failed("tinyasr_pack_checksum_mismatch"));
        }
        if hex(hasher.finalize()) != file.sha256 {
            return Err(DownloadFailure::Failed("tinyasr_pack_checksum_mismatch"));
        }
        Ok(())
    }
}

struct DownloadContext<'a> {
    pack_id: &'a str,
    network: &'a ProviderNetwork,
    cancel_rx: &'a mut watch::Receiver<bool>,
    total: u64,
    completed: u64,
    tracker: ProgressTracker,
}

struct DecompressedFile {
    size: u64,
    sha256: String,
    modified_nanos: u64,
}

fn decompress_file(gz_path: &Path, dest: &Path) -> Result<DecompressedFile, DownloadFailure> {
    let input =
        File::open(gz_path).map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
    let mut decoder = GzDecoder::new(input);
    let mut output =
        File::create(dest).map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = decoder
            .read(&mut buffer)
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_invalid_gzip"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        output
            .write_all(&buffer[..read])
            .map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
        size += read as u64;
    }
    output
        .flush()
        .map_err(|_| DownloadFailure::Failed("tinyasr_pack_storage_failed"))?;
    drop(output);
    Ok(DecompressedFile {
        size,
        sha256: hex(hasher.finalize()),
        modified_nanos: modified_nanos(dest),
    })
}

fn installed_recognizer_name(pack_id: &str) -> String {
    if pack_id == LID_PACK_ID {
        "tinylid.bin".to_string()
    } else {
        format!("{}.tzf", pack_id)
    }
}

fn global_pack_key(pack_id: &str) -> Option<&'static str> {
    if pack_id == LID_PACK_ID {
        return Some(LID_PACK_ID);
    }
    PACKS
        .iter()
        .find(|pack| pack.id == pack_id)
        .map(|pack| pack.id)
}

fn verify_installed(root: &Path, pack: &CatalogPack) -> Option<PackMetadata> {
    let directory = root.join(&pack.id);
    let bytes = fs::read(directory.join(METADATA_FILE)).ok()?;
    let metadata: PackMetadata = serde_json::from_slice(&bytes).ok()?;
    if metadata.pack_id != pack.id
        || metadata.revision != PINNED_REVISION
        || metadata.sha256 != pack.recognizer.sha256
        || metadata.vad_sha256 != pack.vad.sha256
    {
        return None;
    }
    if metadata.recognizer.name != installed_recognizer_name(&pack.id)
        || metadata.vad.name != VAD_INSTALLED_NAME
    {
        return None;
    }
    if !verify_installed_file(&directory, &metadata.recognizer)
        || !verify_installed_file(&directory, &metadata.vad)
    {
        return None;
    }
    Some(metadata)
}

fn verify_installed_file(directory: &Path, file: &PackFileMetadata) -> bool {
    let path = directory.join(&file.name);
    let Ok(meta) = fs::metadata(&path) else {
        return false;
    };
    if !meta.is_file() || meta.len() != file.size || file.sha256.len() != 64 {
        return false;
    }
    let current = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    if current != 0 && current == file.modified_nanos {
        return true;
    }
    sha256_file(&path).is_some_and(|digest| digest == file.sha256)
}

fn sha256_file(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Some(hex(hasher.finalize()))
}

fn modified_nanos(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0)
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    let mut output = String::with_capacity(bytes.as_ref().len() * 2);
    for byte in bytes.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

fn authority(host: &str) -> String {
    match url::Url::parse(host) {
        Ok(url) => match (url.host_str(), url.port()) {
            (Some(hostname), Some(port)) => format!("{hostname}:{port}"),
            (Some(hostname), None) => hostname.to_string(),
            _ => host.to_string(),
        },
        Err(_) => host.to_string(),
    }
}

fn remove_dir_if_exists(path: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

async fn wait_cancel(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    let _ = cancel_rx.changed().await;
}
