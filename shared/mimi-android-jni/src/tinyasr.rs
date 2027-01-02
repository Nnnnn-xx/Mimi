//! Android Language Pack management for the on-device TinyAsr provider.
//! Downloads, verification, installation and status live in the shared pack
//! manager; this adapter only owns exchange handles and storage-root wiring.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use mimi_runtime::{
    clients::transport::provider_network::ProviderNetwork,
    core::models::SourceLanguage,
    core::services::network_proxy::ProxyConfig,
    tinyasr::{
        self as catalog, TinyAsrLanguage, TinyAsrPackEvent, TinyAsrPackStatus, TinyAsrSupport,
        HF_UPSTREAM_HOST,
    },
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

pub(crate) const INVALID: &str = "tinyasr_invalid_request";
const STORAGE_UNAVAILABLE: &str = "tinyasr_pack_storage_unavailable";
const STORAGE_MISMATCH: &str = "tinyasr_pack_storage_mismatch";
const MAX_HANDLES: usize = 8;
const MAX_STORAGE_ROOT: usize = 4096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Network {
    proxy: ProxyConfig,
    trust_roots: Vec<String>,
}

impl Network {
    fn resolve(self) -> Result<ProviderNetwork, &'static str> {
        let roots = self
            .trust_roots
            .iter()
            .map(|root| STANDARD.decode(root).map_err(|_| "native_network_invalid"))
            .collect::<Result<Vec<_>, _>>()?;
        ProviderNetwork::resolve(&self.proxy)
            .and_then(|network| network.with_trust_roots(roots))
            .map_err(|_| "native_network_invalid")
    }
}

#[derive(Deserialize)]
#[serde(tag = "operation", deny_unknown_fields)]
enum Request {
    #[serde(rename = "tinyasr_endpoint")]
    Endpoint {},
    #[serde(rename = "tinyasr_support")]
    Support {
        #[serde(rename = "storageRoot")]
        storage_root: Option<String>,
    },
    #[serde(rename = "tinyasr_prepare")]
    Prepare {
        #[serde(rename = "sourceLanguage")]
        source_language: SourceLanguage,
        network: Network,
        #[serde(rename = "storageRoot")]
        storage_root: Option<String>,
    },
    #[serde(rename = "tinyasr_poll")]
    Poll { handle: u64 },
    #[serde(rename = "tinyasr_cancel")]
    Cancel {
        handle: Option<u64>,
        #[serde(rename = "packId")]
        pack_id: Option<String>,
        #[serde(rename = "storageRoot")]
        storage_root: Option<String>,
    },
    #[serde(rename = "tinyasr_delete")]
    Delete {
        #[serde(rename = "packId")]
        pack_id: String,
        #[serde(rename = "storageRoot")]
        storage_root: Option<String>,
    },
}

#[derive(Default)]
struct Handles {
    next_id: u64,
    pending: HashMap<u64, String>,
}

static HANDLES: LazyLock<Mutex<Handles>> = LazyLock::new(Default::default);

fn handles() -> &'static Mutex<Handles> {
    &HANDLES
}

fn storage_root(value: &str) -> Result<PathBuf, &'static str> {
    if value.is_empty() || value.len() > MAX_STORAGE_ROOT {
        return Err(INVALID);
    }
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err(INVALID);
    }
    Ok(path)
}

fn manager_for_root(
    manager: Arc<catalog::PackManager>,
    root: &Path,
) -> Result<Arc<catalog::PackManager>, &'static str> {
    if manager.storage_root() == root {
        Ok(manager)
    } else {
        Err(STORAGE_MISMATCH)
    }
}

fn ensure_manager(root: &Path) -> Result<Arc<catalog::PackManager>, &'static str> {
    if let Some(manager) = catalog::packs_manager() {
        return manager_for_root(manager, root);
    }
    catalog::initialize_packs(root.to_path_buf()).map_err(|_| STORAGE_UNAVAILABLE)?;
    let manager = catalog::packs_manager().ok_or(STORAGE_UNAVAILABLE)?;
    manager_for_root(manager, root)
}

fn resolve_manager(
    injected: Option<&Arc<catalog::PackManager>>,
    storage_root_value: Option<&str>,
) -> Result<Arc<catalog::PackManager>, &'static str> {
    if let Some(manager) = injected {
        return Ok(Arc::clone(manager));
    }
    if let Some(value) = storage_root_value {
        return ensure_manager(&storage_root(value)?);
    }
    catalog::packs_manager().ok_or(STORAGE_UNAVAILABLE)
}

fn manager_error(code: String) -> &'static str {
    match code.as_str() {
        "tinyasr_language_unsupported" => "tinyasr_language_unsupported",
        "tinyasr_pack_downloading" => "tinyasr_pack_downloading",
        "tinyasr_pack_download_busy" => "tinyasr_pack_download_busy",
        "tinyasr_pack_unknown" => "tinyasr_pack_unknown",
        "tinyasr_pack_delete_failed" => "tinyasr_pack_delete_failed",
        "tinyasr_pack_storage_unavailable" => STORAGE_UNAVAILABLE,
        _ => INVALID,
    }
}

fn language_for_pack<'a>(
    support: &'a TinyAsrSupport,
    pack_id: &str,
) -> Option<&'a TinyAsrLanguage> {
    support
        .languages
        .iter()
        .find(|language| language.pack_id == pack_id)
}

fn event_for(support: &TinyAsrSupport, pack_id: &str) -> Result<TinyAsrPackEvent, &'static str> {
    let language = language_for_pack(support, pack_id).ok_or(INVALID)?;
    Ok(TinyAsrPackEvent {
        pack_id: language.pack_id.clone(),
        status: language.status,
        downloaded_bytes: language.downloaded_bytes,
        total_bytes: language.total_bytes,
        host: language.host.clone(),
        error: language.error.clone(),
        revision: support.revision,
    })
}

fn register_handle(pack_id: &str) -> Result<u64, &'static str> {
    let mut handles = handles().lock().map_err(|_| INVALID)?;
    handles.next_id = handles.next_id.wrapping_add(1);
    if handles.next_id == 0 {
        handles.next_id = 1;
    }
    if handles.pending.len() >= MAX_HANDLES {
        return Err("tinyasr_capacity");
    }
    let id = handles.next_id;
    handles.pending.insert(id, pack_id.to_string());
    Ok(id)
}

fn take_handle(handle: u64) -> Option<String> {
    handles().lock().ok()?.pending.remove(&handle)
}

fn release_handle(handle: u64) {
    let _ = take_handle(handle);
}

fn remove_pack_handles(pack_id: &str) {
    if let Ok(mut handles) = handles().lock() {
        handles.pending.retain(|_, value| value != pack_id);
    }
}

pub(crate) fn exchange(value: &Value) -> Result<Value, &'static str> {
    dispatch(value, None)
}

#[cfg(test)]
pub(crate) fn exchange_with(
    value: &Value,
    manager: &Arc<catalog::PackManager>,
) -> Result<Value, &'static str> {
    dispatch(value, Some(manager))
}

fn dispatch(
    value: &Value,
    injected: Option<&Arc<catalog::PackManager>>,
) -> Result<Value, &'static str> {
    let request: Request = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
    match request {
        Request::Endpoint {} => Ok(json!({"endpoint": HF_UPSTREAM_HOST})),
        Request::Support { storage_root: root } => {
            let support = match (injected, root.as_deref()) {
                (Some(manager), _) => manager.snapshot(),
                (None, Some(value)) => ensure_manager(&storage_root(value)?)?.snapshot(),
                (None, None) => catalog::snapshot(),
            };
            Ok(json!(support))
        }
        Request::Prepare {
            source_language,
            network,
            storage_root: root,
        } => {
            let network = network.resolve()?;
            let pack_id = if source_language == SourceLanguage::Automatic {
                catalog::LID_PACK_ID
            } else {
                catalog::mapping(source_language)
                    .ok_or("tinyasr_language_unsupported")?
                    .pack_id
            };
            let manager = resolve_manager(injected, root.as_deref())?;
            let handle = register_handle(pack_id)?;
            if let Err(error) = crate::runtime::executor()
                .block_on(manager.prepare_source(source_language, network))
            {
                release_handle(handle);
                return Err(manager_error(error));
            }
            Ok(json!({"handle": handle}))
        }
        Request::Poll { handle } => {
            let pack_id = handles()
                .lock()
                .map_err(|_| INVALID)?
                .pending
                .get(&handle)
                .cloned()
                .ok_or(INVALID)?;
            let manager = resolve_manager(injected, None)?;
            let support = manager.snapshot();
            let event = event_for(&support, &pack_id)?;
            let finished = event.status != TinyAsrPackStatus::Downloading;
            if finished {
                let _ = take_handle(handle);
            }
            Ok(json!({"finished": finished, "event": event}))
        }
        Request::Cancel {
            handle,
            pack_id,
            storage_root: root,
        } => {
            let manager = resolve_manager(injected, root.as_deref())?;
            let from_handle = handle.and_then(take_handle);
            let pack_id = from_handle.or(pack_id).ok_or(INVALID)?;
            remove_pack_handles(&pack_id);
            let support = crate::runtime::executor()
                .block_on(manager.cancel(&pack_id))
                .map_err(manager_error)?;
            Ok(json!(support))
        }
        Request::Delete {
            pack_id,
            storage_root: root,
        } => {
            let manager = resolve_manager(injected, root.as_deref())?;
            let support = manager.delete(&pack_id).map_err(manager_error)?;
            remove_pack_handles(&pack_id);
            Ok(json!(support))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::executor;
    use mimi_runtime::tinyasr::{CatalogFile, CatalogPack, PackManager, HF_UPSTREAM_HOST};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    const REC_GZ: &[u8] = &[
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x0a, 0x4b, 0x4b, 0xcc, 0x4e, 0xd5,
        0x2d, 0xc9, 0xcc, 0xab, 0x4c, 0x2c, 0x2e, 0xd2, 0x2d, 0x4a, 0x4d, 0xce, 0x4f, 0xcf, 0xcb,
        0xac, 0x4a, 0x2d, 0xd2, 0x4d, 0xaa, 0x2c, 0x49, 0x2d, 0xd6, 0x4d, 0x1b, 0x95, 0x1d, 0x95,
        0x25, 0x4b, 0x16, 0x00, 0xef, 0x6a, 0xd3, 0xed, 0x58, 0x02, 0x00, 0x00,
    ];
    const VAD_GZ: &[u8] = &[
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x0a, 0x4b, 0x4b, 0xcc, 0x4e, 0xd5,
        0x2d, 0xc9, 0xcc, 0xab, 0x4c, 0x2c, 0x2e, 0xd2, 0x2d, 0x4b, 0x4c, 0xd1, 0x4d, 0xaa, 0x2c,
        0x49, 0x2d, 0xd6, 0x4d, 0x1b, 0x5e, 0xc2, 0x00, 0xab, 0xc2, 0xab, 0x46, 0xe6, 0x00, 0x00,
        0x00,
    ];
    const REC_SHA: &str = "953c8f3ea4c7946252acbadee5779c344410eb9aeac1a8444a23c64e6263d993";
    const VAD_SHA: &str = "907bde3354db954434948eabfa005e56409f83468d52182500e1c61d2c1ea4c4";
    const REC_PACK: &str = "en-es-it-pt";
    const TEST_PACKS: [&str; 6] = ["en-es-it-pt", "zh", "ja", "ko", "vi", "be"];

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let path = std::env::temp_dir().join(format!(
                "mimi-tinyasr-jni-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn catalog_pack(id: &str) -> CatalogPack {
        CatalogPack {
            id: id.to_string(),
            languages: vec![id.to_string()],
            recognizer: CatalogFile {
                name: format!("{id}.tzf.gz"),
                size: REC_GZ.len() as u64,
                sha256: REC_SHA.to_string(),
            },
            vad: CatalogFile {
                name: "silero_vad.onnx.gz".to_string(),
                size: VAD_GZ.len() as u64,
                sha256: VAD_SHA.to_string(),
            },
        }
    }

    fn catalog() -> Vec<CatalogPack> {
        TEST_PACKS.iter().map(|id| catalog_pack(id)).collect()
    }

    const TEST_TRUST_ROOT: &str = "MIIC2TCCAcGgAwIBAgIUAmmL+Bq7RSqPCjneYjWWyZmCqLwwDQYJKoZIhvcNAQELBQAwHDEaMBgGA1UEAwwRbWltaS10ZXN0LmludmFsaWQwHhcNMjYxMjMwMDA0NjUwWhcNMzYxMjI4MDA0NjUwWjAcMRowGAYDVQQDDBFtaW1pLXRlc3QuaW52YWxpZDCCASIwDQYJKoZIhvcNAQEBBQADggEPADCCAQoCggEBAL5s0Dkz3WnZe6IlJZpXkO/tXjTM5YCewToUcywegWDP7clfIhurneK7ZG4rJYz0jfzKCqwpxf2RrNyUuQ4qUrA8kLx+9oFYncN2+FBEeM5SFBT7neLjlarjY3vE+onkcW2S0v3cFalTrYpWWgmqYcT0psSSAysx6KzgEUBGB+hA6pCMrYPGsPBcqfGNn2AFnxNUncZ/a8YgSc+ffqPCP3ReaQiDPBzntp9JxrzN6nOFplKwHintIikKKBn9+UN+a3D9F0FMXlBF66h5vWSl9a/Tlix8bAghI6P0RKQd20ZcL10U1grSnW5cnVx6ckangJzK1lBSp2fnN2hMWvuW/5UCAwEAAaMTMBEwDwYDVR0TAQH/BAUwAwEB/zANBgkqhkiG9w0BAQsFAAOCAQEAYUdXA7IWUsPFL5Kp103+3q6bHW8KmuWCE+1doHIu/zmQJ9MEantKM7A1a0bQSjntj8xqVTGgf3/v37OMsLWM3TKg3lWVP3OM13p/GztPTtcvZ1zLmIZz95ZL1cw6yerlhy8MELP5jjif1OIEOgt4xWuzw4z39ZbcPY7w/EmcdwWn05c81mnetXfGN27Py91JrVeOW+hxr+MDBPl7cqkK1hA87xGNpc/Hb/cXqvO/HJkRwCBw1RX4IC1X6iQWkYx8yKIfqT4qaIQOHMvT5lPhGqFbepU80lADISUXxtDgelKptYbYCmWcajjEAHsw/DzoB244OdOEwyrjQCQcbMqJAg==";

    fn direct_network() -> Value {
        json!({
            "proxy": {"mode": "direct", "url": null},
            "trustRoots": [TEST_TRUST_ROOT],
        })
    }

    async fn request_path(socket: &mut tokio::net::TcpStream) -> String {
        let mut raw = Vec::new();
        let mut buffer = [0u8; 1024];
        loop {
            let Ok(read) = socket.read(&mut buffer).await else {
                return String::new();
            };
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&buffer[..read]);
            if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&raw)
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("/")
            .to_string()
    }

    async fn serve(files: Vec<(String, Vec<u8>)>, slow: bool) -> (String, JoinHandle<()>) {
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
                    let Some((_, body)) = files
                        .iter()
                        .find(|(key, _)| path.ends_with(key.trim_start_matches('/')))
                    else {
                        let _ = socket
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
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
                    if slow {
                        let split = body.len().min(8);
                        let _ = socket.write_all(&body[..split]).await;
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        let _ = socket.write_all(&body[split..]).await;
                    } else {
                        let _ = socket.write_all(body).await;
                    }
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    fn files() -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = TEST_PACKS
            .iter()
            .map(|id| (format!("/{id}.tzf.gz"), REC_GZ.to_vec()))
            .collect();
        files.push(("/silero_vad.onnx.gz".to_string(), VAD_GZ.to_vec()));
        files
    }

    fn test_manager(root: &Path, hosts: Vec<String>) -> Arc<PackManager> {
        Arc::new(PackManager::with_catalog(root, catalog()).with_hosts(hosts))
    }

    fn language_json(support: &Value, pack_id: &str) -> Value {
        support["languages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|language| language["packId"] == pack_id)
            .cloned()
            .unwrap()
    }

    fn event_poll(value: &Value, manager: &Arc<PackManager>) -> Value {
        exchange_with(value, manager).unwrap()
    }

    fn wait_for_event(
        handle: u64,
        manager: &Arc<PackManager>,
        predicate: impl Fn(&Value) -> bool,
    ) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let poll = event_poll(
                &json!({"operation": "tinyasr_poll", "handle": handle}),
                manager,
            );
            if predicate(&poll) {
                return poll;
            }
            assert!(Instant::now() < deadline, "timed out polling: {poll}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn endpoint_and_request_validation_stay_on_the_fixed_contract() {
        assert_eq!(
            exchange(&json!({"operation": "tinyasr_endpoint"})).unwrap()["endpoint"],
            HF_UPSTREAM_HOST
        );
        for invalid in [
            json!({"operation": "tinyasr_endpoint", "endpoint": "https://untrusted.invalid"}),
            json!({"operation": "tinyasr_support", "storageRoot": "relative/path"}),
            json!({"operation": "tinyasr_support", "storageRoot": ""}),
            json!({"operation": "tinyasr_cancel"}),
            json!({"operation": "tinyasr_delete"}),
        ] {
            assert!(exchange(&invalid).is_err(), "accepted {invalid}");
        }
        assert_eq!(
            exchange(&json!({"operation": "tinyasr_poll", "handle": 0})),
            Err(INVALID)
        );
        let fallback = exchange(&json!({"operation": "tinyasr_support"})).unwrap();
        assert_eq!(fallback["available"], true);
        assert!(!fallback["languages"].as_array().unwrap().is_empty());
    }

    #[test]
    fn prepare_poll_installs_progress_reports_host_and_survives_restart() {
        let (base, server) = executor().block_on(serve(files(), false));
        let temp = TempDir::new();
        let root = temp.path().join("models").join("tinyasr");
        let manager = test_manager(&root, vec![base.clone()]);
        let handle = exchange_with(
            &json!({
                "operation": "tinyasr_prepare",
                "sourceLanguage": "en",
                "network": direct_network(),
            }),
            &manager,
        )
        .unwrap()["handle"]
            .as_u64()
            .unwrap();
        let finished = wait_for_event(handle, &manager, |poll| poll["finished"] == true);
        let event = &finished["event"];
        assert_eq!(event["packId"], REC_PACK);
        assert_eq!(event["status"], "installed");
        assert_eq!(
            event["downloadedBytes"],
            (REC_GZ.len() + VAD_GZ.len()) as u64
        );
        assert_eq!(event["totalBytes"], (REC_GZ.len() + VAD_GZ.len()) as u64);
        assert_eq!(
            event["host"],
            base.trim_start_matches("http://").to_string()
        );
        assert!(event.get("error").is_none());
        // Completed handles are consumed like app_update tickets.
        assert!(exchange_with(
            &json!({"operation": "tinyasr_poll", "handle": handle}),
            &manager
        )
        .is_err());

        let directory = root.join(REC_PACK);
        assert_eq!(
            std::fs::read_to_string(directory.join("en-es-it-pt.tzf")).unwrap(),
            "fake-tinyasr-recognizer-bytes-".repeat(20)
        );
        assert_eq!(
            std::fs::read_to_string(directory.join("silero_vad.onnx")).unwrap(),
            "fake-tinyasr-vad-bytes-".repeat(10)
        );
        assert!(!root.join("staging").join(REC_PACK).exists());
        assert!(!directory.join("en-es-it-pt.tzf.gz").exists());

        let support = exchange_with(&json!({"operation": "tinyasr_support"}), &manager).unwrap();
        let english = language_json(&support, REC_PACK);
        assert_eq!(english["status"], "installed");
        assert_eq!(
            english["host"],
            base.trim_start_matches("http://").to_string()
        );

        // A fresh manager discovers the install without contacting any server.
        server.abort();
        let restarted = test_manager(&root, vec!["http://127.0.0.1:1".to_string()]);
        let snapshot = restarted.snapshot();
        assert_eq!(
            language_for_pack(&snapshot, REC_PACK).unwrap().status,
            TinyAsrPackStatus::Installed
        );

        // Corrupting an installed file makes it count as not installed.
        std::fs::write(directory.join("silero_vad.onnx"), b"corrupt").unwrap();
        let corrupt = test_manager(&root, vec![]);
        assert_eq!(
            language_for_pack(&corrupt.snapshot(), REC_PACK)
                .unwrap()
                .status,
            TinyAsrPackStatus::NotInstalled
        );
    }

    #[test]
    fn slow_download_reports_progress_cancel_cleans_staging_and_restarts() {
        let (base, server) = executor().block_on(serve(files(), true));
        let temp = TempDir::new();
        let root = temp.path().join("models").join("tinyasr");
        let manager = test_manager(&root, vec![base]);
        let handle = exchange_with(
            &json!({
                "operation": "tinyasr_prepare",
                "sourceLanguage": "zh",
                "network": direct_network(),
            }),
            &manager,
        )
        .unwrap()["handle"]
            .as_u64()
            .unwrap();
        let progress = wait_for_event(handle, &manager, |poll| {
            poll["finished"] == false && poll["event"]["downloadedBytes"].as_u64() > Some(0)
        });
        assert_eq!(progress["event"]["status"], "downloading");
        let total = progress["event"]["totalBytes"].as_u64().unwrap();
        assert!(progress["event"]["downloadedBytes"].as_u64().unwrap() <= total);
        assert!(root.join("staging").join("zh").exists());

        let cancelled = exchange_with(
            &json!({"operation": "tinyasr_cancel", "handle": handle}),
            &manager,
        )
        .unwrap();
        let chinese = language_json(&cancelled, "zh");
        assert_eq!(chinese["status"], "not_installed");
        assert_eq!(chinese["downloadedBytes"], 0);
        assert!(chinese.get("error").is_none());
        assert!(!root.join("staging").join("zh").exists());
        assert!(!root.join("zh").exists());
        assert!(exchange_with(
            &json!({"operation": "tinyasr_poll", "handle": handle}),
            &manager
        )
        .is_err());

        // The next prepare starts cleanly, including cancellation by pack id
        // (for a UI that lost its handle when the activity was recreated).
        let restarted = exchange_with(
            &json!({
                "operation": "tinyasr_prepare",
                "sourceLanguage": "zh",
                "network": direct_network(),
            }),
            &manager,
        )
        .unwrap()["handle"]
            .as_u64()
            .unwrap();
        wait_for_event(restarted, &manager, |poll| {
            poll["event"]["downloadedBytes"].as_u64() > Some(0)
        });
        let cancelled = exchange_with(
            &json!({"operation": "tinyasr_cancel", "packId": "zh"}),
            &manager,
        )
        .unwrap();
        assert_eq!(language_json(&cancelled, "zh")["status"], "not_installed");
        assert!(!root.join("staging").join("zh").exists());
        server.abort();
    }

    #[test]
    fn checksum_mismatch_finishes_with_error_and_leaves_pack_not_installed() {
        let mut corrupted = files();
        let target = corrupted
            .iter_mut()
            .find(|(path, _)| path.ends_with("/ja.tzf.gz"))
            .unwrap();
        let last = target.1.len() - 1;
        target.1[last] ^= 0xff;
        let (base, server) = executor().block_on(serve(corrupted, false));
        let temp = TempDir::new();
        let root = temp.path().join("models").join("tinyasr");
        let manager = test_manager(&root, vec![base]);
        let handle = exchange_with(
            &json!({
                "operation": "tinyasr_prepare",
                "sourceLanguage": "ja",
                "network": direct_network(),
            }),
            &manager,
        )
        .unwrap()["handle"]
            .as_u64()
            .unwrap();
        let finished = wait_for_event(handle, &manager, |poll| poll["finished"] == true);
        assert_eq!(finished["event"]["status"], "not_installed");
        assert_eq!(finished["event"]["error"], "tinyasr_pack_checksum_mismatch");
        assert!(!root.join("ja").exists());
        assert!(!root.join("staging").join("ja").exists());
        server.abort();
    }

    #[test]
    fn single_flight_busy_errors_and_delete_semantics_match_the_shared_manager() {
        let (base, server) = executor().block_on(serve(files(), true));
        let temp = TempDir::new();
        let root = temp.path().join("models").join("tinyasr");
        let manager = test_manager(&root, vec![base]);
        let handle = exchange_with(
            &json!({
                "operation": "tinyasr_prepare",
                "sourceLanguage": "ko",
                "network": direct_network(),
            }),
            &manager,
        )
        .unwrap()["handle"]
            .as_u64()
            .unwrap();
        assert_eq!(
            exchange_with(
                &json!({
                    "operation": "tinyasr_prepare",
                    "sourceLanguage": "ko",
                    "network": direct_network(),
                }),
                &manager
            ),
            Err("tinyasr_pack_downloading")
        );
        assert_eq!(
            exchange_with(
                &json!({
                    "operation": "tinyasr_prepare",
                    "sourceLanguage": "vi",
                    "network": direct_network(),
                }),
                &manager
            ),
            Err("tinyasr_pack_download_busy")
        );
        assert_eq!(
            exchange_with(
                &json!({"operation": "tinyasr_delete", "packId": "ko"}),
                &manager
            ),
            Err("tinyasr_pack_downloading")
        );
        exchange_with(
            &json!({"operation": "tinyasr_cancel", "handle": handle}),
            &manager,
        )
        .unwrap();
        let auto_handle = exchange_with(
            &json!({
                "operation": "tinyasr_prepare",
                "sourceLanguage": "auto",
                "network": direct_network(),
            }),
            &manager,
        )
        .unwrap()["handle"]
            .as_u64()
            .unwrap();
        exchange_with(
            &json!({"operation": "tinyasr_cancel", "handle": auto_handle}),
            &manager,
        )
        .unwrap();
        assert_eq!(
            exchange_with(
                &json!({"operation": "tinyasr_delete", "packId": "missing"}),
                &manager
            ),
            Err("tinyasr_pack_unknown")
        );
        server.abort();

        // Install from a fast server and delete it.
        let (base, server) = executor().block_on(serve(files(), false));
        let manager = test_manager(&root, vec![base]);
        let handle = exchange_with(
            &json!({
                "operation": "tinyasr_prepare",
                "sourceLanguage": "ko",
                "network": direct_network(),
            }),
            &manager,
        )
        .unwrap()["handle"]
            .as_u64()
            .unwrap();
        wait_for_event(handle, &manager, |poll| poll["finished"] == true);
        assert!(root.join("ko").exists());
        let deleted = exchange_with(
            &json!({"operation": "tinyasr_delete", "packId": "ko"}),
            &manager,
        )
        .unwrap();
        assert_eq!(language_json(&deleted, "ko")["status"], "not_installed");
        assert!(!root.join("ko").exists());
        server.abort();
    }

    #[test]
    fn interrupted_download_leftovers_are_not_installed_and_clean_up_on_next_prepare() {
        let temp = TempDir::new();
        let root = temp.path().join("models").join("tinyasr");
        let staging = root.join("staging").join("be");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("be.tzf.gz.download"), b"partial download").unwrap();

        // After a process kill nothing in memory survives; leftover temp files
        // never look like an installed pack or block the next attempt.
        let manager = test_manager(&root, vec![]);
        let support = exchange_with(&json!({"operation": "tinyasr_support"}), &manager).unwrap();
        let belarusian = language_json(&support, "be");
        assert_eq!(belarusian["status"], "not_installed");
        assert_eq!(belarusian["downloadedBytes"], 0);
        assert!(belarusian.get("error").is_none());

        let (base, server) = executor().block_on(serve(files(), false));
        let manager = test_manager(&root, vec![base]);
        let handle = exchange_with(
            &json!({
                "operation": "tinyasr_prepare",
                "sourceLanguage": "be",
                "network": direct_network(),
            }),
            &manager,
        )
        .unwrap()["handle"]
            .as_u64()
            .unwrap();
        let finished = wait_for_event(handle, &manager, |poll| poll["finished"] == true);
        assert_eq!(finished["event"]["status"], "installed");
        assert!(!staging.exists());
        assert!(root.join("be").exists());
        server.abort();
    }

    #[test]
    fn invalid_network_is_rejected_before_touching_storage_or_handles() {
        let temp = TempDir::new();
        let root = temp.path().join("models").join("tinyasr");
        let manager = test_manager(&root, vec![]);
        assert_eq!(
            exchange_with(
                &json!({
                    "operation": "tinyasr_prepare",
                    "sourceLanguage": "en",
                    "network": {"proxy": {"mode": "direct", "url": null}, "trustRoots": ["!not-base64"]},
                }),
                &manager
            ),
            Err("native_network_invalid")
        );
        assert!(!root.exists());

        // An invalid network must not initialize and pin the global manager.
        assert_eq!(
            exchange(&json!({
                "operation": "tinyasr_prepare",
                "sourceLanguage": "en",
                "network": {"proxy": {"mode": "direct", "url": null}, "trustRoots": ["!not-base64"]},
                "storageRoot": root.to_string_lossy().into_owned(),
            })),
            Err("native_network_invalid")
        );
        assert!(catalog::packs_manager().is_none());
    }

    #[test]
    fn ensure_manager_rejects_a_manager_bound_to_another_root() {
        let expected = TempDir::new();
        let other = TempDir::new();
        let manager = Arc::new(PackManager::with_catalog(
            other.path().to_path_buf(),
            catalog(),
        ));
        assert!(matches!(
            manager_for_root(manager.clone(), expected.path()),
            Err(STORAGE_MISMATCH)
        ));
        let matched = manager_for_root(manager.clone(), other.path()).unwrap();
        assert!(Arc::ptr_eq(&matched, &manager));
    }
}
