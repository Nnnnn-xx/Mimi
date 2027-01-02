use super::*;
use crate::clients::transport::provider_network::ProviderNetwork;
use crate::core::models::SourceLanguage;
use crate::core::services::network_proxy::{ProxyConfig, ProxyMode};
use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

#[tokio::test]
async fn retired_manager_refuses_new_downloads_and_deletes() {
    let temp = tempfile::tempdir().unwrap();
    let manager = Arc::new(PackManager::new(temp.path().join("models")));
    let revision = manager.cached_with_revision().1;
    manager.retire_for_reconfigure().unwrap();
    assert!(!manager.record_status("zh", TinyAsrPackStatus::Installed));
    assert_eq!(manager.cached_with_revision().1, revision);
    let network = ProviderNetwork::resolve(&ProxyConfig::default()).unwrap();
    assert_eq!(
        manager
            .prepare_source(SourceLanguage::English, network)
            .await
            .unwrap_err(),
        "tinyasr_pack_storage_unavailable"
    );
    assert_eq!(
        manager.delete("en-es-it-pt").unwrap_err(),
        "tinyasr_pack_storage_unavailable"
    );
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

struct TestPack {
    pack: CatalogPack,
    recognizer_raw: Vec<u8>,
    vad_raw: Vec<u8>,
    recognizer_gz: Vec<u8>,
    vad_gz: Vec<u8>,
}

fn test_pack(id: &str, languages: &[&str], size_hint: usize) -> TestPack {
    let recognizer_raw: Vec<u8> = (0..size_hint)
        .map(|index| ((index * 31 + 7) % 251) as u8)
        .collect();
    let vad_raw = b"fake-vad-model-bytes".to_vec();
    let recognizer_gz = gzip(&recognizer_raw);
    let vad_gz = gzip(&vad_raw);
    let pack = CatalogPack {
        id: id.to_string(),
        languages: languages
            .iter()
            .map(|language| (*language).to_string())
            .collect(),
        recognizer: CatalogFile {
            name: format!("{id}.tzf.gz"),
            size: recognizer_gz.len() as u64,
            sha256: sha256_hex(&recognizer_gz),
        },
        vad: CatalogFile {
            name: "silero_vad.onnx.gz".to_string(),
            size: vad_gz.len() as u64,
            sha256: sha256_hex(&vad_gz),
        },
    };
    TestPack {
        pack,
        recognizer_raw,
        vad_raw,
        recognizer_gz,
        vad_gz,
    }
}

fn test_catalog() -> (
    Vec<CatalogPack>,
    HashMap<String, Vec<u8>>,
    TestPack,
    TestPack,
) {
    let english = test_pack("en-es-it-pt", &["en", "es", "it", "pt"], 2048);
    let chinese = test_pack("zh", &["zh-Hans", "zh-Hant"], 1024);
    let mut files = HashMap::new();
    files.insert(
        format!("/models/{}", english.pack.recognizer.name),
        english.recognizer_gz.clone(),
    );
    files.insert(
        format!("/models/{}", english.pack.vad.name),
        english.vad_gz.clone(),
    );
    files.insert(
        format!("/models/{}", chinese.pack.recognizer.name),
        chinese.recognizer_gz.clone(),
    );
    let catalog = vec![english.pack.clone(), chinese.pack.clone()];
    (catalog, files, english, chinese)
}

fn direct() -> ProviderNetwork {
    ProviderNetwork::resolve(&ProxyConfig {
        mode: ProxyMode::Direct,
        url: None,
    })
    .unwrap()
}

async fn request_path(socket: &mut tokio::net::TcpStream) -> String {
    let mut raw = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        let read = socket.read(&mut buffer).await.unwrap();
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);
        if raw.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&raw);
    text.lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_string()
}

async fn serve_files(files: HashMap<String, Vec<u8>>) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let files = files.clone();
            tokio::spawn(async move {
                let path = request_path(&mut socket).await;
                let matched = files.get(&path).or_else(|| {
                    files
                        .iter()
                        .find(|(key, _)| path.ends_with(key.as_str()))
                        .map(|(_, body)| body)
                });
                let body = matched.cloned().unwrap_or_default();
                let status = if matched.is_some() {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let _ = socket
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = socket.write_all(&body).await;
            });
        }
    });
    (format!("http://{addr}"), handle)
}

async fn serve_failure() -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let _ = request_path(&mut socket).await;
                let _ = socket
                    .write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            });
        }
    });
    (format!("http://{addr}"), handle)
}

async fn serve_slow_first_chunk(files: HashMap<String, Vec<u8>>) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let files = files.clone();
            tokio::spawn(async move {
                let path = request_path(&mut socket).await;
                let body = files
                    .iter()
                    .find(|(key, _)| path.ends_with(key.as_str()))
                    .map(|(_, body)| body.clone())
                    .unwrap_or_default();
                let _ = socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
                let split = body.len().saturating_sub(1).min(64);
                let _ = socket.write_all(&body[..split]).await;
                tokio::time::sleep(Duration::from_secs(30)).await;
                let _ = socket.write_all(&body[split..]).await;
            });
        }
    });
    (format!("http://{addr}"), handle)
}

async fn serve_silent() -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let _ = request_path(&mut socket).await;
                tokio::time::sleep(Duration::from_secs(30)).await;
            });
        }
    });
    (format!("http://{addr}"), handle)
}

fn wait_for_support<F>(manager: &Arc<PackManager>, predicate: F) -> TinyAsrSupport
where
    F: Fn(&TinyAsrSupport) -> bool,
{
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let support = manager.snapshot();
        if predicate(&support) {
            return support;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for support state: {support:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_last_event<F>(
    events: &Arc<Mutex<Vec<TinyAsrPackEvent>>>,
    predicate: F,
) -> TinyAsrPackEvent
where
    F: Fn(&TinyAsrPackEvent) -> bool,
{
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(event) = events
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|event| predicate(event))
            .cloned()
        {
            return event;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for pack event: {:?}",
            events.lock().unwrap().last()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn english_language(support: &TinyAsrSupport) -> &TinyAsrLanguage {
    support
        .languages
        .iter()
        .find(|language| language.source_language == SourceLanguage::English)
        .unwrap()
}

fn staging_dir(root: &Path, pack_id: &str) -> std::path::PathBuf {
    root.join("staging").join(pack_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_download_verifies_decompresses_installs_and_survives_restart() {
    let (catalog, files, english, _) = test_catalog();
    let (base, server) = serve_files(files).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager =
        Arc::new(PackManager::with_catalog(&root, catalog.clone()).with_hosts(vec![base.clone()]));
    let events = Arc::new(Mutex::new(Vec::<TinyAsrPackEvent>::new()));
    let captured = Arc::clone(&events);
    manager.set_listener(Some(move |event: TinyAsrPackEvent| {
        captured.lock().unwrap().push(event);
    }));

    // No auto-download: observing the snapshot never contacts the server.
    let initial = manager.snapshot();
    assert_eq!(
        english_language(&initial).status,
        TinyAsrPackStatus::NotInstalled
    );
    assert!(!staging_dir(&root, "en-es-it-pt").exists());
    assert!(!root.join("staging").exists());
    assert!(!root.join("en-es-it-pt").exists());

    let started = manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    assert_eq!(
        english_language(&started).status,
        TinyAsrPackStatus::Downloading
    );
    let first_event = events.lock().unwrap().first().cloned().unwrap();
    assert_eq!(first_event.status, TinyAsrPackStatus::Downloading);

    let installed = wait_for_support(&manager, |support| {
        english_language(support).status == TinyAsrPackStatus::Installed
    });
    let language = english_language(&installed);
    assert!(language.installed);
    assert_eq!(
        language.host.as_deref(),
        Some(base.trim_start_matches("http://"))
    );
    assert!(language.downloaded_bytes > 0);

    let directory = root.join("en-es-it-pt");
    assert_eq!(
        std::fs::read(directory.join("en-es-it-pt.tzf")).unwrap(),
        english.recognizer_raw
    );
    assert_eq!(
        std::fs::read(directory.join("silero_vad.onnx")).unwrap(),
        english.vad_raw
    );
    assert!(!directory.join("en-es-it-pt.tzf.gz").exists());
    assert!(!directory.join("silero_vad.onnx.gz").exists());
    assert!(!root.join("staging").join("en-es-it-pt").exists());
    let metadata: PackMetadata =
        serde_json::from_slice(&std::fs::read(directory.join("metadata.json")).unwrap()).unwrap();
    assert_eq!(metadata.pack_id, "en-es-it-pt");
    assert_eq!(metadata.revision, PINNED_REVISION);
    assert_eq!(metadata.sha256, english.pack.recognizer.sha256);
    assert_eq!(metadata.vad_sha256, english.pack.vad.sha256);

    let last_event = wait_for_last_event(&events, |event| {
        event.status == TinyAsrPackStatus::Installed
    });
    assert_eq!(last_event.status, TinyAsrPackStatus::Installed);
    assert_eq!(last_event.pack_id, "en-es-it-pt");

    // Restart: a new manager discovers the uncompressed install without a server.
    server.abort();
    let restarted = Arc::new(PackManager::with_catalog(&root, catalog));
    let support = restarted.snapshot();
    let language = english_language(&support);
    assert_eq!(language.status, TinyAsrPackStatus::Installed);
    assert!(language.installed);
    assert!(restarted.installed_pack("en-es-it-pt").is_some());

    // Explicit download of an installed pack does not start another download.
    let again = restarted
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    assert_eq!(
        english_language(&again).status,
        TinyAsrPackStatus::Installed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_prepare_installs_the_shared_language_detection_model() {
    let (mut catalog, mut files, english, _) = test_catalog();
    let lid_gz = gzip(b"fake-tinylid-model-bytes");
    files.insert("/models/tinylid.bin.gz".into(), lid_gz.clone());
    catalog.push(CatalogPack {
        id: LID_PACK_ID.into(),
        languages: vec!["auto".into()],
        recognizer: CatalogFile {
            name: "tinylid.bin.gz".into(),
            size: lid_gz.len() as u64,
            sha256: sha256_hex(&lid_gz),
        },
        vad: english.pack.vad.clone(),
    });
    let (base, server) = serve_files(files).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(PackManager::with_catalog(&root, catalog).with_hosts(vec![base]));
    manager
        .prepare_source(SourceLanguage::Automatic, direct())
        .await
        .unwrap();
    let installed = wait_for_support(&manager, |support| {
        support.languages.iter().any(|language| {
            language.source_language == SourceLanguage::Automatic
                && language.status == TinyAsrPackStatus::Installed
        })
    });
    let automatic = installed
        .languages
        .iter()
        .find(|language| language.source_language == SourceLanguage::Automatic)
        .unwrap();
    assert_eq!(automatic.pack_id, LID_PACK_ID);
    assert!(root.join(LID_PACK_ID).join("tinylid.bin").exists());
    assert!(manager.installed_pack(LID_PACK_ID).is_some());
    let deleted = manager.delete(LID_PACK_ID).unwrap();
    assert!(deleted.languages.iter().any(|language| {
        language.source_language == SourceLanguage::Automatic
            && language.status == TinyAsrPackStatus::NotInstalled
    }));
    assert!(!root.join(LID_PACK_ID).exists());
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_one_download_runs_at_a_time_globally() {
    let (catalog, files, _, _) = test_catalog();
    let (base, server) = serve_slow_first_chunk(files).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(PackManager::with_catalog(&root, catalog).with_hosts(vec![base]));

    manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    assert_eq!(
        manager
            .prepare_source(SourceLanguage::Chinese, direct())
            .await,
        Err("tinyasr_pack_download_busy".to_string())
    );
    assert_eq!(
        manager
            .prepare_source(SourceLanguage::English, direct())
            .await,
        Err("tinyasr_pack_downloading".to_string())
    );
    let cancelled = manager.cancel("en-es-it-pt").await.unwrap();
    assert_eq!(
        english_language(&cancelled).status,
        TinyAsrPackStatus::NotInstalled
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_stops_the_download_and_removes_temporary_files() {
    let (catalog, files, _, _) = test_catalog();
    let (base, server) = serve_slow_first_chunk(files).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(PackManager::with_catalog(&root, catalog).with_hosts(vec![base]));
    let events = Arc::new(Mutex::new(Vec::<TinyAsrPackEvent>::new()));
    let captured = Arc::clone(&events);
    manager.set_listener(Some(move |event: TinyAsrPackEvent| {
        captured.lock().unwrap().push(event);
    }));

    manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    wait_for_support(&manager, |support| {
        english_language(support).downloaded_bytes > 0
    });
    assert!(staging_dir(&root, "en-es-it-pt").exists());

    let cancelled = manager.cancel("en-es-it-pt").await.unwrap();
    let language = english_language(&cancelled);
    assert_eq!(language.status, TinyAsrPackStatus::NotInstalled);
    assert_eq!(language.downloaded_bytes, 0);
    assert!(!staging_dir(&root, "en-es-it-pt").exists());
    assert!(!root.join("en-es-it-pt").exists());
    assert!(!root.join("staging").exists());
    let last_event = wait_for_last_event(&events, |event| {
        event.status == TinyAsrPackStatus::NotInstalled && event.error.is_none()
    });
    assert_eq!(last_event.status, TinyAsrPackStatus::NotInstalled);
    assert!(last_event.error.is_none());

    // A new explicit download can start after cancellation.
    let restarted = manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    assert_eq!(
        english_language(&restarted).status,
        TinyAsrPackStatus::Downloading
    );
    manager.cancel("en-es-it-pt").await.unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sha256_mismatch_is_rejected_and_leaves_no_installed_pack() {
    let (catalog, files, english, _) = test_catalog();
    let mut bad_files = HashMap::new();
    for (path, body) in &files {
        let mut mutated = body.clone();
        let last = mutated.len() - 1;
        mutated[last] ^= 0xff;
        bad_files.insert(path.clone(), mutated);
    }
    let (base, server) = serve_files(bad_files).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(PackManager::with_catalog(&root, catalog).with_hosts(vec![base]));
    let events = Arc::new(Mutex::new(Vec::<TinyAsrPackEvent>::new()));
    let captured = Arc::clone(&events);
    manager.set_listener(Some(move |event: TinyAsrPackEvent| {
        captured.lock().unwrap().push(event);
    }));

    manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    let failed = wait_for_support(&manager, |support| {
        english_language(support).status == TinyAsrPackStatus::NotInstalled
            && english_language(support).error.is_some()
    });
    let language = english_language(&failed);
    assert_eq!(language.status, TinyAsrPackStatus::NotInstalled);
    assert_eq!(
        language.error.as_deref(),
        Some("tinyasr_pack_checksum_mismatch")
    );
    assert!(!root.join("en-es-it-pt").exists());
    assert!(!staging_dir(&root, "en-es-it-pt").exists());
    assert_eq!(english.pack.recognizer.sha256.len(), 64);
    let last_event = wait_for_last_event(&events, |event| {
        event.status == TinyAsrPackStatus::NotInstalled
            && event.error.as_deref() == Some("tinyasr_pack_checksum_mismatch")
    });
    assert_eq!(last_event.status, TinyAsrPackStatus::NotInstalled);
    assert_eq!(
        last_event.error.as_deref(),
        Some("tinyasr_pack_checksum_mismatch")
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mirror_failure_falls_back_and_reports_the_host_actually_used() {
    let (catalog, files, _, _) = test_catalog();
    let (bad_base, bad_server) = serve_failure().await;
    let (good_base, good_server) = serve_files(files).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(
        PackManager::with_catalog(&root, catalog).with_hosts(vec![bad_base, good_base.clone()]),
    );
    let events = Arc::new(Mutex::new(Vec::<TinyAsrPackEvent>::new()));
    let captured = Arc::clone(&events);
    manager.set_listener(Some(move |event: TinyAsrPackEvent| {
        captured.lock().unwrap().push(event);
    }));

    manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    let installed = wait_for_support(&manager, |support| {
        english_language(support).status == TinyAsrPackStatus::Installed
    });
    let expected_host = good_base.trim_start_matches("http://").to_string();
    assert_eq!(
        english_language(&installed).host.as_deref(),
        Some(expected_host.as_str())
    );
    let last_event = wait_for_last_event(&events, |event| {
        event.status == TinyAsrPackStatus::Installed
            && event.host.as_deref() == Some(expected_host.as_str())
    });
    assert_eq!(last_event.status, TinyAsrPackStatus::Installed);
    assert_eq!(last_event.host.as_deref(), Some(expected_host.as_str()));
    let metadata: PackMetadata = serde_json::from_slice(
        &std::fs::read(root.join("en-es-it-pt").join("metadata.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(metadata.host, expected_host);
    bad_server.abort();
    good_server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_hosts_time_out_and_fall_back_to_the_next_host() {
    let (catalog, files, _, _) = test_catalog();
    let (silent, silent_server) = serve_silent().await;
    let (slow, slow_server) = serve_slow_first_chunk(files.clone()).await;
    let (good, good_server) = serve_files(files).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(
        PackManager::with_catalog(&root, catalog)
            .with_hosts(vec![silent, slow, good.clone()])
            .with_timeouts(Duration::from_millis(150), Duration::from_millis(150)),
    );
    manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    let installed = wait_for_support(&manager, |support| {
        english_language(support).status == TinyAsrPackStatus::Installed
    });
    let expected_host = good.trim_start_matches("http://").to_string();
    assert_eq!(
        english_language(&installed).host.as_deref(),
        Some(expected_host.as_str())
    );
    assert!(!staging_dir(&root, "en-es-it-pt").exists());
    silent_server.abort();
    slow_server.abort();
    good_server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrupt_installed_files_are_reported_as_not_installed() {
    let (catalog, files, _, _) = test_catalog();
    let (base, server) = serve_files(files).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager =
        Arc::new(PackManager::with_catalog(&root, catalog.clone()).with_hosts(vec![base]));
    manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    wait_for_support(&manager, |support| {
        english_language(support).status == TinyAsrPackStatus::Installed
    });

    let recognizer = root.join("en-es-it-pt").join("en-es-it-pt.tzf");
    let original = std::fs::read(&recognizer).unwrap();
    std::fs::write(&recognizer, &original[..original.len() / 2]).unwrap();
    let support = manager.snapshot();
    assert_eq!(
        english_language(&support).status,
        TinyAsrPackStatus::NotInstalled
    );
    assert!(manager.installed_pack("en-es-it-pt").is_none());

    // Mismatched metadata is also not installed.
    std::fs::write(&recognizer, &original).unwrap();
    let metadata_path = root.join("en-es-it-pt").join("metadata.json");
    let mut metadata: PackMetadata =
        serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
    metadata.revision = "stale".into();
    std::fs::write(&metadata_path, serde_json::to_vec(&metadata).unwrap()).unwrap();
    let support = manager.snapshot();
    assert_eq!(
        english_language(&support).status,
        TinyAsrPackStatus::NotInstalled
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_removes_files_and_returns_to_not_installed() {
    let (catalog, files, _, _) = test_catalog();
    let (base, server) = serve_files(files).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(PackManager::with_catalog(&root, catalog).with_hosts(vec![base]));
    let events = Arc::new(Mutex::new(Vec::<TinyAsrPackEvent>::new()));
    let captured = Arc::clone(&events);
    manager.set_listener(Some(move |event: TinyAsrPackEvent| {
        captured.lock().unwrap().push(event);
    }));
    manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    wait_for_support(&manager, |support| {
        english_language(support).status == TinyAsrPackStatus::Installed
    });
    assert!(root.join("en-es-it-pt").exists());

    let deleted = manager.delete("en-es-it-pt").unwrap();
    let language = english_language(&deleted);
    assert_eq!(language.status, TinyAsrPackStatus::NotInstalled);
    assert!(!language.installed);
    assert!(language.host.is_none());
    assert!(!root.join("en-es-it-pt").exists());
    let last_event = wait_for_last_event(&events, |event| {
        event.status == TinyAsrPackStatus::NotInstalled && event.pack_id == "en-es-it-pt"
    });
    assert_eq!(last_event.status, TinyAsrPackStatus::NotInstalled);
    assert_eq!(last_event.pack_id, "en-es-it-pt");
    assert_eq!(
        manager.delete("missing"),
        Err("tinyasr_pack_unknown".into())
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn observing_snapshot_never_downloads_and_failed_download_cleans_up() {
    let (catalog, files, _, _) = test_catalog();
    let requests = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let counter = Arc::clone(&requests);
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let counter = Arc::clone(&counter);
            tokio::spawn(async move {
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = request_path(&mut socket).await;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 500 Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            });
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(
        PackManager::with_catalog(&root, catalog).with_hosts(vec![format!("http://{addr}")]),
    );
    for _ in 0..3 {
        let support = manager.snapshot();
        assert_eq!(
            english_language(&support).status,
            TinyAsrPackStatus::NotInstalled
        );
    }
    assert_eq!(requests.load(Ordering::SeqCst), 0);

    manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    let failed = wait_for_support(&manager, |support| {
        english_language(support).status == TinyAsrPackStatus::NotInstalled
            && english_language(support).error.is_some()
    });
    assert_eq!(
        english_language(&failed).error.as_deref(),
        Some("tinyasr_pack_download_failed")
    );
    assert!(requests.load(Ordering::SeqCst) > 0);
    assert!(!staging_dir(&root, "en-es-it-pt").exists());
    assert!(!root.join("en-es-it-pt").exists());
    let _ = files;
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_uses_the_configured_provider_proxy() {
    let (catalog, files, english, _) = test_catalog();
    let recognizer = files
        .get(&format!("/models/{}", english.pack.recognizer.name))
        .cloned()
        .unwrap();
    let vad = files
        .get(&format!("/models/{}", english.pack.vad.name))
        .cloned()
        .unwrap();
    let recognizer_name = english.pack.recognizer.name.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let recognizer = recognizer.clone();
            let vad = vad.clone();
            let recognizer_name = recognizer_name.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buffer = [0u8; 1024];
                loop {
                    let read = socket.read(&mut buffer).await.unwrap();
                    if read == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buffer[..read]);
                    if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&raw);
                let line = request.lines().next().unwrap_or("");
                // The client asks the proxy for an absolute-form URL.
                assert!(line.starts_with("GET http://tinyasr.invalid/"), "{line}");
                let body = if line.contains(&recognizer_name) {
                    recognizer
                } else {
                    vad
                };
                let _ = socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = socket.write_all(&body).await;
            });
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(
        PackManager::with_catalog(&root, catalog).with_hosts(vec!["http://tinyasr.invalid".into()]),
    );
    let proxy = ProviderNetwork::resolve(&ProxyConfig {
        mode: ProxyMode::Custom,
        url: Some(format!("http://{addr}")),
    })
    .unwrap();
    manager
        .prepare_source(SourceLanguage::English, proxy)
        .await
        .unwrap();
    let installed = wait_for_support(&manager, |support| {
        english_language(support).status == TinyAsrPackStatus::Installed
    });
    assert_eq!(
        english_language(&installed).host.as_deref(),
        Some("tinyasr.invalid")
    );
    server.abort();
}

#[test]
fn stale_staging_from_an_interrupted_download_is_cleaned_on_init() {
    let (catalog, _, _, _) = test_catalog();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let stale = staging_dir(&root, "en-es-it-pt");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("en-es-it-pt.tzf.gz.download"), b"partial").unwrap();
    std::fs::create_dir_all(staging_dir(&root, "zh")).unwrap();
    std::fs::write(root.join("staging").join("stray"), b"partial").unwrap();

    let manager = Arc::new(PackManager::with_catalog(&root, catalog));
    assert!(!root.join("staging").exists());
    assert!(!stale.exists());
    let support = manager.snapshot();
    assert_eq!(
        english_language(&support).status,
        TinyAsrPackStatus::NotInstalled
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_storage_failure_is_not_retried_against_another_host() {
    let (mut catalog, mut files, _, _) = test_catalog();
    let old_vad_name = catalog[0].vad.name.clone();
    let vad_body = files.remove(&format!("/models/{old_vad_name}")).unwrap();
    let broken_vad_name = "missing/vad.gz".to_string();
    files.insert(format!("/models/{broken_vad_name}"), vad_body);
    catalog[0].vad.name = broken_vad_name;

    let (base, server) = serve_files(files).await;
    let second_requests = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second_addr = listener.local_addr().unwrap();
    let counter = Arc::clone(&second_requests);
    let second_server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let counter = Arc::clone(&counter);
            tokio::spawn(async move {
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = request_path(&mut socket).await;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            });
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("models").join("tinyasr");
    let manager = Arc::new(
        PackManager::with_catalog(&root, catalog)
            .with_hosts(vec![base, format!("http://{second_addr}")]),
    );
    manager
        .prepare_source(SourceLanguage::English, direct())
        .await
        .unwrap();
    let failed = wait_for_support(&manager, |support| {
        english_language(support).status == TinyAsrPackStatus::NotInstalled
            && english_language(support).error.is_some()
    });
    assert_eq!(
        english_language(&failed).error.as_deref(),
        Some("tinyasr_pack_storage_failed")
    );
    assert_eq!(second_requests.load(Ordering::SeqCst), 0);
    assert!(!staging_dir(&root, "en-es-it-pt").exists());
    assert!(!root.join("en-es-it-pt").exists());
    server.abort();
    second_server.abort();
}
