//! Durable Fusion storage (ADR-043): one document per Fusion chat written as
//! complete create-only generations under
//! `app_data/fusion-v1/<lead session dir>/fusion-<20-digit generation>.json`,
//! the pattern of the board store. A failed write leaves the previous
//! generation authoritative; a damaged generation is skipped on load; the
//! newest three are kept. Never written into the project folder.

use super::model::{FUSION_PROTOCOL, FusionDocument};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

pub const DIRECTORY: &str = "fusion-v1";
const PREFIX: &str = "fusion-";
const SUFFIX: &str = ".json";
const KEPT_GENERATIONS: u64 = 3;
const MAX_ID_BYTES: usize = 128;

/// The folder name of one chat: its id when that is plain (`[A-Za-z0-9_-]`,
/// not starting `x-`), else the hex of its bytes behind `x-`. This is the
/// board store's directory naming, byte for byte, so a document written by
/// either host is found by the other (Desktop pins the two against each
/// other in a test).
pub fn workspace_directory_name(lead_session_id: &str) -> Result<String, StoreError> {
    if lead_session_id.is_empty() || lead_session_id.len() > MAX_ID_BYTES {
        return Err(StoreError);
    }
    let plain = lead_session_id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        && !lead_session_id.starts_with("x-");
    if plain {
        return Ok(lead_session_id.to_owned());
    }
    let mut name = String::with_capacity(2 + lead_session_id.len() * 2);
    name.push_str("x-");
    for byte in lead_session_id.bytes() {
        name.push_str(&format!("{byte:02x}"));
    }
    Ok(name)
}

#[derive(Debug, Eq, PartialEq)]
pub struct StoreError;

pub trait FusionStore: Send + Sync {
    /// Every intact Fusion document.
    fn load_all(&self) -> Vec<FusionDocument>;
    /// Durably stores `document` as its chat's newest generation.
    fn save(&self, document: &FusionDocument) -> Result<(), StoreError>;
    /// Removes every generation of a deleted chat (PiUI's own metadata).
    fn forget(&self, lead_session_id: &str) -> Result<(), StoreError>;
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    version: u8,
    generation: u64,
    document: FusionDocument,
}

pub struct FileFusionStore {
    root: PathBuf,
}

impl FileFusionStore {
    pub fn open(app_data_dir: &Path) -> io::Result<Self> {
        let root = app_data_dir.join(DIRECTORY);
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }
}

fn generation_of(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?;
    let number = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    (number.len() == 20).then(|| number.parse().ok()).flatten()
}

fn newest(directory: &Path) -> Option<(u64, FusionDocument)> {
    let mut best: Option<(u64, FusionDocument)> = None;
    for entry in fs::read_dir(directory).ok()?.flatten() {
        let path = entry.path();
        let Some(generation) = generation_of(&path) else {
            continue;
        };
        if best
            .as_ref()
            .is_some_and(|(current, _)| *current >= generation)
        {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(envelope) = serde_json::from_slice::<Envelope>(&bytes) else {
            continue;
        };
        if envelope.version != FUSION_PROTOCOL || envelope.generation != generation {
            continue;
        }
        let mut document = envelope.document;
        document.restore_round_hosts();
        best = Some((generation, document));
    }
    best
}

impl FusionStore for FileFusionStore {
    fn load_all(&self) -> Vec<FusionDocument> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|entry| {
                let directory = entry.path();
                let (_, document) = newest(&directory)?;
                // A document stored under another chat's folder is foreign.
                let expected = workspace_directory_name(&document.lead_session_id).ok()?;
                (directory.file_name()?.to_str()? == expected).then_some(document)
            })
            .collect()
    }

    fn save(&self, document: &FusionDocument) -> Result<(), StoreError> {
        let directory = self
            .root
            .join(workspace_directory_name(&document.lead_session_id).map_err(|_| StoreError)?);
        fs::create_dir_all(&directory).map_err(|_| StoreError)?;
        let generation = newest(&directory)
            .map_or(0, |(generation, _)| generation)
            .max(
                fs::read_dir(&directory)
                    .map(|entries| {
                        entries
                            .flatten()
                            .filter_map(|entry| generation_of(&entry.path()))
                            .max()
                            .unwrap_or(0)
                    })
                    .unwrap_or(0),
            )
            .checked_add(1)
            .ok_or(StoreError)?;
        let bytes = serde_json::to_vec(&Envelope {
            version: FUSION_PROTOCOL,
            generation,
            document: document.for_journal(),
        })
        .map_err(|_| StoreError)?;
        let path = directory.join(format!("{PREFIX}{generation:020}{SUFFIX}"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| StoreError)?;
        let written = file
            .write_all(&bytes)
            .and_then(|()| file.flush())
            .and_then(|()| file.sync_all());
        if written.is_err() {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(StoreError);
        }
        if let Ok(entries) = fs::read_dir(&directory) {
            let keep_from = generation.saturating_sub(KEPT_GENERATIONS - 1);
            for entry in entries.flatten() {
                if generation_of(&entry.path()).is_some_and(|old| old < keep_from) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        Ok(())
    }

    fn forget(&self, lead_session_id: &str) -> Result<(), StoreError> {
        let directory = self
            .root
            .join(workspace_directory_name(lead_session_id).map_err(|_| StoreError)?);
        // Only a real directory directly under the store root; a reparse
        // point is never followed.
        let Ok(metadata) = fs::symlink_metadata(&directory) else {
            return Ok(());
        };
        if !metadata.is_dir() {
            return Err(StoreError);
        }
        for entry in fs::read_dir(&directory).map_err(|_| StoreError)?.flatten() {
            let path = entry.path();
            let is_file = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file());
            if is_file && generation_of(&path).is_some() {
                fs::remove_file(&path).map_err(|_| StoreError)?;
            }
        }
        // A folder that still holds something else stays.
        let _ = fs::remove_dir(&directory);
        Ok(())
    }
}

/// In-memory store for tests of any host. Each save goes through the
/// journal's JSON form, so host-private fields survive exactly as they would
/// on disk.
#[derive(Default)]
pub struct MemoryFusionStore {
    pub documents: std::sync::Mutex<std::collections::BTreeMap<String, FusionDocument>>,
    pub fail_writes: std::sync::atomic::AtomicBool,
}

impl FusionStore for MemoryFusionStore {
    fn load_all(&self) -> Vec<FusionDocument> {
        self.documents
            .lock()
            .map(|documents| {
                documents
                    .values()
                    .cloned()
                    .map(|mut document| {
                        document.restore_round_hosts();
                        document
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn save(&self, document: &FusionDocument) -> Result<(), StoreError> {
        if self.fail_writes.load(std::sync::atomic::Ordering::Acquire) {
            return Err(StoreError);
        }
        let stored: FusionDocument = serde_json::to_value(document.for_journal())
            .and_then(serde_json::from_value)
            .map_err(|_| StoreError)?;
        self.documents
            .lock()
            .map_err(|_| StoreError)?
            .insert(document.lead_session_id.clone(), stored);
        Ok(())
    }

    fn forget(&self, lead_session_id: &str) -> Result<(), StoreError> {
        self.documents
            .lock()
            .map_err(|_| StoreError)?
            .remove(lead_session_id);
        Ok(())
    }
}
