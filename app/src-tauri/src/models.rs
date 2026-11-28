//! Local speech models: a small catalog pinned from Handy's `catalog.json`
//! (MIT), stored in `<app data>/models/`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::dictation::mode::SpeechModelId;

#[derive(Debug, Clone, Copy)]
pub struct CatalogEntry {
    pub id: SpeechModelId,
    pub name: &'static str,
    pub repository: &'static str,
    pub revision: &'static str,
    pub file: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub const CATALOG: [CatalogEntry; 2] = [
    CatalogEntry {
        id: SpeechModelId::GigaamV3E2eRnnt,
        name: "GigaAM v3 (Russian)",
        repository: "handy-computer/gigaam-v3-e2e-rnnt-gguf",
        revision: "f719d70812344f4d0fb8c11c0887b190501a7465",
        file: "gigaam-v3-e2e-rnnt-Q8_0.gguf",
        size: 273_724_832,
        sha256: "78d63b47723b7f8d78c6113a6ef983b5a86e2a86f6c273e1f5cb6967b1c4467a",
    },
    CatalogEntry {
        id: SpeechModelId::WhisperLargeV3Turbo,
        name: "Whisper Large v3 Turbo (many languages)",
        repository: "handy-computer/whisper-large-v3-turbo-gguf",
        revision: "5eaf945c7978e564bae5b28a5b1639dd93c2bfb1",
        file: "whisper-large-v3-turbo-Q8_0.gguf",
        size: 886_381_760,
        sha256: "b2e30cc286bc9f3aba4db9099fc7403543497c05ce7100d0d83091ddfd25a183",
    },
];

pub fn entry(id: SpeechModelId) -> &'static CatalogEntry {
    CATALOG.iter().find(|e| e.id == id).unwrap_or(&CATALOG[0])
}

pub fn path_of(models_dir: &Path, id: SpeechModelId) -> PathBuf {
    models_dir.join(entry(id).file)
}

/// A catalog model as the Settings window shows it.
#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub id: SpeechModelId,
    pub name: &'static str,
    pub size: u64,
    pub status: ModelStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelStatus {
    Missing,
    Downloading { done: u64 },
    Ready,
}

/// Every catalog model with its state; `downloading` maps the models being
/// downloaded to the bytes received so far.
pub fn list(models_dir: &Path, downloading: &HashMap<SpeechModelId, u64>) -> Vec<ModelInfo> {
    CATALOG
        .iter()
        .map(|e| ModelInfo {
            id: e.id,
            name: e.name,
            size: e.size,
            status: match downloading.get(&e.id) {
                Some(&done) => ModelStatus::Downloading { done },
                None if models_dir.join(e.file).is_file() => ModelStatus::Ready,
                None => ModelStatus::Missing,
            },
        })
        .collect()
}

/// Models being downloaded now, with the bytes received so far.
pub static DOWNLOADS: std::sync::Mutex<Option<HashMap<SpeechModelId, u64>>> =
    std::sync::Mutex::new(None);

pub const HUGGING_FACE: &str = "https://huggingface.co";
/// A download that receives nothing for this long fails.
pub const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// The HTTP client for model downloads.
pub fn download_client(read_timeout: std::time::Duration) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(read_timeout)
        .build()
}

/// Download `entry` into `models_dir`: stream to `<file>.part`, hash while
/// writing, check size and sha256, then rename. On any failure no file is left.
pub async fn download(
    client: &reqwest::Client,
    base_url: &str,
    models_dir: &Path,
    entry: &CatalogEntry,
    on_progress: impl FnMut(u64),
) -> Result<(), String> {
    std::fs::create_dir_all(models_dir)
        .map_err(|e| format!("cannot create {}: {e}", models_dir.display()))?;
    let part = models_dir.join(format!("{}.part", entry.file));
    let result = fetch(client, base_url, &part, entry, on_progress).await;
    match result {
        Ok(()) => std::fs::rename(&part, models_dir.join(entry.file)).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("cannot save the model: {e}")
        }),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

async fn fetch(
    client: &reqwest::Client,
    base_url: &str,
    part: &Path,
    entry: &CatalogEntry,
    mut on_progress: impl FnMut(u64),
) -> Result<(), String> {
    use futures_util::StreamExt;
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let url = format!(
        "{}/{}/resolve/{}/{}",
        base_url.trim_end_matches('/'),
        entry.repository,
        entry.revision,
        entry.file
    );
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("download failed: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("download failed: HTTP {}", status.as_u16()));
    }
    let mut file =
        std::fs::File::create(part).map_err(|e| format!("cannot write the model: {e}"))?;
    let mut hasher = Sha256::new();
    let mut done: u64 = 0;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("download interrupted: {e}"))?;
        done += chunk.len() as u64;
        if done > entry.size {
            return Err("download is larger than expected".into());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .map_err(|e| format!("cannot write the model: {e}"))?;
        on_progress(done);
    }
    file.sync_all()
        .map_err(|e| format!("cannot write the model: {e}"))?;
    if done != entry.size {
        return Err(format!(
            "download incomplete: {done} of {} bytes",
            entry.size
        ));
    }
    let hash: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if hash != entry.sha256 {
        return Err("downloaded file failed the checksum".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const BODY: &[u8] = b"pretend this is a GGUF model file";

    fn hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn test_entry(sha256: &'static str, size: u64) -> CatalogEntry {
        CatalogEntry {
            id: SpeechModelId::GigaamV3E2eRnnt,
            name: "Test",
            repository: "org/repo",
            revision: "abc123",
            file: "model.gguf",
            size,
            sha256,
        }
    }

    async fn serve(body: &'static [u8]) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/org/repo/resolve/abc123/model.gguf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
        server
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .map(|it| {
                it.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn list_reports_missing_ready_and_downloading() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CATALOG[1].file), b"x").unwrap();
        let downloading = HashMap::from([(CATALOG[0].id, 42)]);
        let models = list(dir.path(), &downloading);
        assert_eq!(models.len(), CATALOG.len());
        assert_eq!(models[0].status, ModelStatus::Downloading { done: 42 });
        assert_eq!(models[1].status, ModelStatus::Ready);
        let models = list(dir.path(), &HashMap::new());
        assert_eq!(models[0].status, ModelStatus::Missing);
    }

    #[tokio::test]
    async fn download_writes_the_file_when_hash_matches() {
        let server = serve(BODY).await;
        let dir = tempfile::tempdir().unwrap();
        let sha: &'static str = Box::leak(hex(BODY).into_boxed_str());
        let entry = test_entry(sha, BODY.len() as u64);
        let mut last = 0;
        download(
            &reqwest::Client::new(),
            &server.uri(),
            dir.path(),
            &entry,
            |done| last = done,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(dir.path().join("model.gguf")).unwrap(), BODY);
        assert_eq!(last, BODY.len() as u64);
        assert_eq!(leftovers(dir.path()), vec!["model.gguf".to_string()]);
    }

    #[tokio::test]
    async fn hash_mismatch_leaves_no_file() {
        let server = serve(BODY).await;
        let dir = tempfile::tempdir().unwrap();
        let entry = test_entry(
            "0000000000000000000000000000000000000000000000000000000000000000",
            BODY.len() as u64,
        );
        let err = download(
            &reqwest::Client::new(),
            &server.uri(),
            dir.path(),
            &entry,
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(err.contains("checksum"), "{err}");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn interrupted_download_leaves_no_file() {
        let server = serve(&BODY[..10]).await;
        let dir = tempfile::tempdir().unwrap();
        let sha: &'static str = Box::leak(hex(BODY).into_boxed_str());
        let entry = test_entry(sha, BODY.len() as u64);
        let err = download(
            &reqwest::Client::new(),
            &server.uri(),
            dir.path(),
            &entry,
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(err.contains("incomplete"), "{err}");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn stalled_download_times_out_and_leaves_no_file() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(BODY)
                    .set_delay(std::time::Duration::from_secs(3)),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let entry = test_entry("00", BODY.len() as u64);
        let client = download_client(std::time::Duration::from_millis(200)).unwrap();
        let started = std::time::Instant::now();
        let err = download(&client, &server.uri(), dir.path(), &entry, |_| {})
            .await
            .unwrap_err();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{err}"
        );
        assert!(leftovers(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn http_error_leaves_no_file() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let entry = test_entry("00", 1);
        let err = download(
            &reqwest::Client::new(),
            &server.uri(),
            dir.path(),
            &entry,
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(err.contains("404"), "{err}");
        assert!(leftovers(dir.path()).is_empty());
    }
}
