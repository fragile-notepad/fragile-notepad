//! Saves session layout separately from recovery text shared by unchanged snapshots.
//!
//! Recovery text is written before session metadata; the previous readable snapshot
//! is kept for fallback. The older format with inline text can still be loaded.

use crate::core::{Session, SessionDocument};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::io::AsyncReadExt;

const MAX_SESSION_BYTES: u64 = 256 * 1024 * 1024; // Legacy inline JSON only.
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const CHUNK_BYTES: usize = 8 * 1024 * 1024;
const MAX_CHUNKS: usize = 100_000;

pub(crate) enum CapturedDocument {
    /// Keeps unloaded recovery text and an updated pinned flag.
    Deferred(Arc<SessionDocument>, bool),
    Live(Box<SessionDocument>, Option<ropey::Rope>),
}

/// Text shares the editor's immutable Rope nodes until a worker materializes it.
pub(crate) struct SessionSnapshot {
    pub layout: Session,
    pub documents: Vec<CapturedDocument>,
}

impl SessionSnapshot {
    pub(crate) fn materialize(&self) -> Session {
        let mut session = self.layout.clone();
        session.documents = self
            .documents
            .iter()
            .map(|document| match document {
                CapturedDocument::Deferred(entry, pinned) => {
                    let mut entry = (**entry).clone();
                    entry.is_pinned = *pinned;
                    entry
                }
                CapturedDocument::Live(entry, rope) => {
                    let mut entry = (**entry).clone();
                    entry.text = rope.as_ref().map(ToString::to_string);
                    entry
                }
            })
            .collect();
        session
    }
}

impl From<Session> for SessionSnapshot {
    fn from(mut session: Session) -> Self {
        let documents = std::mem::take(&mut session.documents)
            .into_iter()
            .map(|entry| {
                let pinned = entry.is_pinned;
                CapturedDocument::Deferred(Arc::new(entry), pinned)
            })
            .collect();
        Self {
            layout: session,
            documents,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    storage_version: u32,
    session: Session,
    recovery: Vec<Option<Vec<String>>>,
}

struct Prepared {
    manifest: Manifest,
    encoded: Vec<u8>,
    texts: Vec<Option<String>>,
}

#[derive(Default)]
struct SessionWriter {
    // The request number prevents an older write from clearing a newer snapshot.
    pending: Mutex<(u64, Option<Arc<SessionSnapshot>>)>,
    writing: tokio::sync::Mutex<()>,
}

impl SessionWriter {
    fn enqueue(&self, session: impl Into<SessionSnapshot>) -> Result<(), String> {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        pending.0 = pending.0.wrapping_add(1);
        pending.1 = Some(Arc::new(session.into()));
        Ok(())
    }

    async fn flush(&self, path: &Path) -> Result<(), String> {
        let _writing = self.writing.lock().await;
        loop {
            let snapshot = self
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            let (generation, Some(snapshot)) = snapshot else {
                return Ok(());
            };
            let prepared =
                tokio::task::spawn_blocking(move || prepare(snapshot.materialize(), CHUNK_BYTES))
                    .await
                    .map_err(|error| error.to_string())??;
            publish(path, &prepared, CHUNK_BYTES).await?;
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if pending.0 == generation {
                pending.1 = None;
            }
        }
    }
}

fn writer() -> &'static SessionWriter {
    static WRITER: OnceLock<SessionWriter> = OnceLock::new();
    WRITER.get_or_init(SessionWriter::default)
}

fn session_path() -> Result<PathBuf, String> {
    crate::platform::paths::config_dir()
        .map(|path| path.join("session.json"))
        .ok_or_else(|| "Session storage is unavailable".into())
}

#[derive(Debug, Clone)]
pub struct LoadedSession {
    pub session: Option<Session>,
    pub warning: Option<String>,
}

/// Tries the previous snapshot if the latest fails, returning a warning on fallback.
pub async fn load_session() -> Result<LoadedSession, String> {
    load_with_fallback(&session_path()?).await
}

/// Queues a snapshot immediately, before the returned future is polled.
/// Newer snapshots can replace pending work; awaiting the future flushes the queue.
pub(crate) fn save_session(
    session: impl Into<SessionSnapshot>,
) -> impl Future<Output = Result<(), String>> {
    let queued = writer().enqueue(session);
    async move {
        queued?;
        flush_session().await
    }
}

/// A failed write leaves its snapshot queued so a later call can retry it.
pub async fn flush_session() -> Result<(), String> {
    writer().flush(&session_path()?).await
}

fn previous_path(path: &Path) -> PathBuf {
    path.with_extension("previous.json")
}
fn chunks_path(path: &Path) -> PathBuf {
    path.with_extension("chunks")
}

async fn read_limited(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "Recovery file exceeds its {} MiB limit; previous recovery is preserved. Save large documents explicitly.",
            limit / (1024 * 1024)
        ));
    }
    Ok(Some(bytes))
}

#[derive(Debug, PartialEq)]
enum Snapshot {
    Missing,
    Complete(Session),
    Partial { session: Session, skipped: usize },
}

async fn load_with_fallback(path: &Path) -> Result<LoadedSession, String> {
    let root = chunks_path(path);
    let current = load_from(path, &root).await;
    let reason = match &current {
        Ok(Snapshot::Complete(_)) => return current.map(Snapshot::into_loaded),
        Ok(Snapshot::Missing) => "latest snapshot missing",
        Ok(Snapshot::Partial { .. }) => "recovery files missing",
        Err(error) => error,
    };

    // Prefer a complete backup. Use a partial backup only when the latest
    // snapshot is missing or has no tabs left to restore.
    match load_from(&previous_path(path), &root).await {
        Ok(Snapshot::Complete(session)) => Ok(LoadedSession {
            session: Some(session),
            warning: Some(format!(
                "Recovered the previous session snapshot ({reason}). Recent edits may be missing. Original recovery files were preserved."
            )),
        }),
        Ok(previous) if previous.has_tabs() && current.as_ref().is_ok_and(|s| !s.has_tabs()) => {
            Ok(previous.into_loaded())
        }
        _ => current.map(Snapshot::into_loaded),
    }
}

impl Snapshot {
    fn has_tabs(&self) -> bool {
        match self {
            Self::Missing => false,
            Self::Complete(session) | Self::Partial { session, .. } => {
                !session.documents.is_empty()
            }
        }
    }

    fn into_loaded(self) -> LoadedSession {
        match self {
            Self::Missing => LoadedSession {
                session: None,
                warning: None,
            },
            Self::Complete(session) => LoadedSession {
                session: Some(session),
                warning: None,
            },
            Self::Partial { session, skipped } => {
                let tabs = if skipped == 1 { "tab" } else { "tabs" };
                LoadedSession {
                    session: (!session.documents.is_empty()).then_some(session),
                    warning: Some(format!(
                        "Skipped {skipped} {tabs} because recovery files are missing. Session saving will continue."
                    )),
                }
            }
        }
    }
}

async fn load_from(path: &Path, root: &Path) -> Result<Snapshot, String> {
    let Some(bytes) = read_limited(path, MAX_SESSION_BYTES).await? else {
        return Ok(Snapshot::Missing);
    };
    let root = root.to_owned();
    tokio::task::spawn_blocking(move || {
        decode_snapshot(&bytes, &root, CHUNK_BYTES, ReadMode::Restore)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Clone, Copy, PartialEq)]
enum ReadMode {
    Restore,
    CheckBackup,
}

fn decode_snapshot(
    bytes: &[u8],
    root: &Path,
    chunk_bytes: usize,
    mode: ReadMode,
) -> Result<Snapshot, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|error| format!("Invalid session: {error}"))?;
    if value.get("storage_version").is_none() {
        let session: Session = serde_json::from_value(value).map_err(|error| error.to_string())?;
        session.validate()?;
        return Ok(Snapshot::Complete(session));
    }
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("Recovery manifest exceeds the 16 MiB limit".into());
    }
    let manifest: Manifest = serde_json::from_value(value).map_err(|error| error.to_string())?;
    if manifest.storage_version != 1
        || manifest.recovery.len() != manifest.session.documents.len()
        || manifest
            .recovery
            .iter()
            .flatten()
            .map(Vec::len)
            .sum::<usize>()
            > MAX_CHUNKS
    {
        return Err("Invalid recovery manifest version or document/chunk count".into());
    }
    let mut session = manifest.session;
    // Validate layout/counts before touching text. An empty placeholder records
    // the existence of recovery data without allocating the document contents.
    for (entry, recovery) in session.documents.iter_mut().zip(&manifest.recovery) {
        if entry.text.is_some() {
            return Err("Recovery manifest contains inline text".into());
        }
        entry.text = recovery.as_ref().map(|_| String::new());
    }
    session.validate()?;
    let mut missing = HashSet::new();
    for (index, recovery) in manifest.recovery.into_iter().enumerate() {
        let Some(hashes) = recovery else { continue };
        match read_text(root, &hashes, chunk_bytes, mode)? {
            Some(text) => session.documents[index].text = Some(text),
            None => {
                missing.insert(index);
            }
        }
    }

    if missing.is_empty() {
        return Ok(Snapshot::Complete(session));
    }
    session.remove_documents(&missing);
    session.validate()?;
    Ok(Snapshot::Partial {
        session,
        skipped: missing.len(),
    })
}

/// Only a missing file can be skipped on restore. A backup needs every chunk.
/// When checking a backup, carry only an incomplete UTF-8 suffix between chunks.
fn read_text(
    root: &Path,
    hashes: &[String],
    chunk_bytes: usize,
    mode: ReadMode,
) -> Result<Option<String>, String> {
    let mut text = Vec::new();
    for hash in hashes {
        let Some(bytes) = read_chunk(root, hash, chunk_bytes)? else {
            return match mode {
                ReadMode::Restore => Ok(None),
                ReadMode::CheckBackup => Err(format!("Missing recovery chunk {hash}")),
            };
        };
        text.try_reserve(bytes.len()).map_err(|error| format!(
            "Not enough memory to restore recovery text: {error}. Recovery files were preserved."
        ))?;
        text.extend_from_slice(&bytes);
        if mode == ReadMode::CheckBackup {
            match std::str::from_utf8(&text) {
                Ok(_) => text.clear(),
                Err(error) if error.error_len().is_none() => {
                    text.drain(..error.valid_up_to());
                }
                Err(error) => return Err(format!("Invalid recovery text: {error}")),
            }
        }
    }
    if mode == ReadMode::CheckBackup {
        if !text.is_empty() {
            return Err("Incomplete UTF-8 recovery text".into());
        }
        return Ok(Some(String::new()));
    }
    String::from_utf8(text)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn read_chunk(root: &Path, hash: &str, chunk_bytes: usize) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;

    if !valid_hash(hash) {
        return Err("Invalid recovery chunk name".into());
    }
    let file = match std::fs::File::open(root.join(hash)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Recovery chunk {hash}: {error}")),
    };
    let mut bytes = Vec::new();
    file.take(chunk_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > chunk_bytes || blake3::hash(&bytes).to_hex().as_str() != hash {
        return Err(format!("Recovery chunk {hash} failed integrity validation"));
    }
    Ok(Some(bytes))
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn prepare(mut session: Session, chunk_bytes: usize) -> Result<Prepared, String> {
    session.validate()?;
    let texts: Vec<_> = session
        .documents
        .iter_mut()
        .map(|entry| entry.text.take())
        .collect();
    let recovery: Vec<_> = texts
        .iter()
        .map(|text| {
            text.as_ref().map(|text| {
                text.as_bytes()
                    .chunks(chunk_bytes)
                    .map(|bytes| blake3::hash(bytes).to_hex().to_string())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    if recovery.iter().flatten().map(Vec::len).sum::<usize>() > MAX_CHUNKS {
        return Err("Session exceeds the 100,000 recovery chunk limit; previous recovery is preserved. Save large documents explicitly.".into());
    }
    let manifest = Manifest {
        storage_version: 1,
        session,
        recovery,
    };
    let encoded = encode_limited(&manifest, MAX_MANIFEST_BYTES)?;
    Ok(Prepared {
        manifest,
        encoded,
        texts,
    })
}

async fn publish(path: &Path, prepared: &Prepared, chunk_bytes: usize) -> Result<(), String> {
    let root = chunks_path(path);
    let mut directory = tokio::fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    directory.mode(0o700);
    directory
        .create(&root)
        .await
        .map_err(|error| error.to_string())?;
    let check_root = root.clone();
    let hashes: HashSet<_> = prepared
        .manifest
        .recovery
        .iter()
        .flatten()
        .flatten()
        .cloned()
        .collect();
    let mut written = tokio::task::spawn_blocking(move || {
        hashes
            .into_iter()
            .filter(|hash| matches!(read_chunk(&check_root, hash, chunk_bytes), Ok(Some(_))))
            .collect::<HashSet<_>>()
    })
    .await
    .map_err(|error| error.to_string())?;
    for (text, hashes) in prepared.texts.iter().zip(&prepared.manifest.recovery) {
        if let (Some(text), Some(hashes)) = (text, hashes) {
            for (bytes, hash) in text.as_bytes().chunks(chunk_bytes).zip(hashes) {
                if written.contains(hash) {
                    continue;
                }
                super::atomic_write::write_private(&root.join(hash), bytes)
                    .await
                    .map_err(|error| error.to_string())?;
                written.insert(hash.clone());
            }
        }
    }
    let previous = previous_path(path);
    // Only rotate a validated snapshot. Save a corrupt manifest separately
    // so it cannot replace the last valid recovery copy.
    if let Some(bytes) = read_limited(path, MAX_SESSION_BYTES).await? {
        let check_root = root.clone();
        let (original, valid) = tokio::task::spawn_blocking(move || {
            let valid =
                decode_snapshot(&bytes, &check_root, chunk_bytes, ReadMode::CheckBackup).is_ok();
            (bytes, valid)
        })
        .await
        .map_err(|error| error.to_string())?;
        let destination = if valid {
            previous.clone()
        } else {
            path.with_extension("unreadable.json")
        };
        super::atomic_write::write_private(&destination, &original)
            .await
            .map_err(|error| error.to_string())?;
    }
    super::atomic_write::write_private(path, &prepared.encoded)
        .await
        .map_err(|error| error.to_string())?;
    // Cleanup is best effort after commit. Keep chunks while a damaged
    // manifest remains, since some of them may still be recoverable.
    let unreadable_manifest = path.with_extension("unreadable.json");
    if !tokio::fs::try_exists(unreadable_manifest)
        .await
        .unwrap_or(true)
    {
        let mut keep: HashSet<String> = prepared
            .manifest
            .recovery
            .iter()
            .flatten()
            .flatten()
            .cloned()
            .collect();
        if let Ok(Some(bytes)) = read_limited(&previous, MAX_SESSION_BYTES).await
            && let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes)
        {
            keep.extend(manifest.recovery.into_iter().flatten().flatten());
        }
        if let Ok(mut entries) = tokio::fs::read_dir(&root).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let name = entry.file_name();
                if let Some(name) = name.to_str()
                    && valid_hash(name)
                    && !keep.contains(name)
                {
                    let _ = tokio::fs::remove_file(entry.path()).await;
                }
            }
        }
    }
    Ok(())
}

fn encode_limited(value: &impl Serialize, limit: u64) -> Result<Vec<u8>, String> {
    struct LimitedOutput {
        bytes: Vec<u8>,
        limit: u64,
    }
    impl std::io::Write for LimitedOutput {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.bytes.len().saturating_add(bytes.len()) as u64 > self.limit {
                return Err(std::io::Error::other(
                    "Recovery metadata exceeds its capacity; previous recovery is preserved. Save documents explicitly.",
                ));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = LimitedOutput {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut output, value).map_err(|error| error.to_string())?;
    Ok(output.bytes)
}

#[cfg(test)]
fn encode(session: &Session) -> Result<Vec<u8>, String> {
    encode_limited(session, MAX_SESSION_BYTES)
}

#[cfg(test)]
#[path = "session_store_tests.rs"]
mod tests;
