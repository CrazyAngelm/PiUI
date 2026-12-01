//! The `nano-web-dialog-transfer-v1` ZIP of one concrete snapshot, written to
//! a private spool file, and the one rule that turns a typed native history
//! plus the person's approved files into the rows of that archive.
//!
//! Both Nano Desktop ("Continue in Nano Web") and the headless host
//! (`web-send`) use this module, so the two cannot drift: the same snapshot
//! gives the same bytes and the same SHA-256 whichever host writes it.
//!
//! # Rows and files ([`export_messages`])
//!
//! The server (`NanoDesktopContextImport`) takes files only from **user**
//! rows, at most [`MAX_FILES_PER_MESSAGE`] per row (the web chat's
//! `HermesChatAttachmentPolicy.MaxCount`), and never the same file name twice
//! in one row (compared the way the server stores it, ignoring case). A file
//! that has no exported user row of its own (written by the assistant, or
//! unlinked from any history block) therefore travels in an extra user row
//! with empty text; so does every file beyond those limits. Nothing is
//! dropped and no row is ever an assistant row with files.
//!
//! # Archive
//!
//! The format is the one Nano Web writes for its own export and the one
//! `nano/import-web-dialog.js` (Nano Harness) and the Web reader accept; this
//! module adds no variant:
//!
//! - entries, in order: `messages.jsonl`, `attachments/<n>/file-<name>` (n
//!   counts from 1, one folder per file) and, last, `manifest.json` with the
//!   `schema`, `mode`, `sourceSessionId` and `files[{path,size,sha256}]` of
//!   everything before it;
//! - a line of the transcript is a JSON object with `role`, `content` and an
//!   `attachments` array; a file is referenced as
//!   `{"kind":"workspace-file","archivePath":…,"mimeType":…}` and never by a
//!   source path;
//! - names follow the importer's own rule (`file-` plus 1..=60 UTF-16 units,
//!   no separators, controls or bidi controls, no trailing space or dot), and
//!   a message is at most 20 000 UTF-16 units, the Web append limit.
//!
//! The ZIP is plain "stored" (no compression, so no inflate code and no new
//! dependency), without ZIP64, extra fields or data descriptors, with a fixed
//! timestamp and attribute bits. The same snapshot therefore always yields the
//! same bytes and the same SHA-256, which is what makes the idempotency key
//! stable. Entry sizes and CRCs are known before an entry is written: each
//! file is read once to measure it, then streamed, and the second read must
//! reproduce the first SHA-256 or the build fails.

use std::fs::File;
use std::io::{BufWriter, Read as _, Write as _};
use std::path::Path;

use serde::Serialize;
use sha2::{Digest as _, Sha256};

use crate::workspace_runtime::{BlockKind, BlockStatus, NativeBlock};

pub const SCHEMA: &str = "nano-web-dialog-transfer-v1";
pub const MODE: &str = "continuation-copy";
pub const TRANSCRIPT: &str = "messages.jsonl";
pub const MANIFEST: &str = "manifest.json";
/// The longest path segment after `file-` (`HermesExportEntryNames.Segment`).
const SEGMENT_UNITS: usize = 60;
/// The longest extension kept when a long name is shortened.
const EXTENSION_UNITS: usize = 16;
/// `HermesSessionAppendLimits.MaxMessageChars`, in UTF-16 code units.
pub const MESSAGE_UNITS: usize = 20_000;
/// `HermesChatAttachmentPolicy.MaxCount`: the files one user message may carry.
pub const MAX_FILES_PER_MESSAGE: usize = 10;
const COPY_CHUNK: usize = 64 * 1024;

/// 1980-01-01 in MS-DOS date format; time 0.
const DOS_DATE: u16 = 0x0021;
/// Bit 11: names are UTF-8.
const UTF8_NAMES: u16 = 0x0800;
const VERSION: u16 = 20;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const END_SIGNATURE: u32 = 0x0605_4b50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// An offset, size or count does not fit plain ZIP, or the file changed
    /// while it was read.
    TooLarge,
    /// A staged file changed between the two reads.
    Changed,
    Io,
}

impl From<std::io::Error> for BuildError {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}

/// One exported message: a user or assistant turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub role: &'static str,
    pub content: String,
    /// Indexes into the file list given to [`build`].
    pub files: Vec<usize>,
}

/// One staged file to carry, already copied by the host.
pub struct Attachment<'a> {
    pub name: &'a str,
    pub mime: &'a str,
    pub path: &'a Path,
    pub size: u64,
}

/// What a finished archive proves.
#[derive(Debug, PartialEq, Eq)]
pub struct Built {
    pub bytes: u64,
    /// Lowercase hex SHA-256 of exactly the bytes written.
    pub sha256: String,
}

#[derive(Serialize)]
struct Line<'a> {
    role: &'a str,
    content: &'a str,
    attachments: Vec<Reference<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Reference<'a> {
    kind: &'static str,
    name: &'a str,
    mime_type: &'a str,
    archive_path: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest<'a> {
    schema: &'static str,
    mode: &'static str,
    source_session_id: &'a str,
    files: Vec<ManifestFile<'a>>,
}

#[derive(Serialize)]
struct ManifestFile<'a> {
    path: &'a str,
    size: u64,
    sha256: &'a str,
}

/// The archive path of file number `index` (from 0).
pub fn archive_path(index: usize, name: &str) -> String {
    format!("attachments/{}/file-{}", index + 1, segment(name))
}

/// Writes the archive of `messages` and `files` into `out`, an empty file the
/// caller owns. `source_session_id` is the local session id, only a label.
pub fn build(
    out: &File,
    source_session_id: &str,
    messages: &[Message],
    files: &[Attachment<'_>],
) -> Result<Built, BuildError> {
    let segments: Vec<String> = files.iter().map(|file| segment(file.name)).collect();
    let paths: Vec<String> = files
        .iter()
        .enumerate()
        .map(|(index, file)| archive_path(index, file.name))
        .collect();

    let mut transcript = Vec::new();
    for message in messages {
        let mut references = Vec::with_capacity(message.files.len());
        for &index in &message.files {
            let (Some(file), Some(name), Some(path)) =
                (files.get(index), segments.get(index), paths.get(index))
            else {
                return Err(BuildError::Io);
            };
            references.push(Reference {
                kind: "workspace-file",
                name,
                mime_type: file.mime,
                archive_path: path,
            });
        }
        let line = serde_json::to_string(&Line {
            role: message.role,
            content: &message.content,
            attachments: references,
        })
        .map_err(|_| BuildError::Io)?;
        // Node's readline also splits on these two; JSON permits them raw
        // inside a string, so escape them to keep one object per line.
        transcript.extend_from_slice(
            line.replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029")
                .as_bytes(),
        );
        transcript.push(b'\n');
    }

    // First read: size, CRC and SHA-256 of every file.
    let mut measured = Vec::with_capacity(files.len());
    for file in files {
        measured.push(measure(file)?);
    }

    let transcript_sha = hex(&Sha256::digest(&transcript));
    let mut listing = vec![ManifestFile {
        path: TRANSCRIPT,
        size: transcript.len() as u64,
        sha256: &transcript_sha,
    }];
    for (path, entry) in paths.iter().zip(&measured) {
        listing.push(ManifestFile {
            path,
            size: entry.size,
            sha256: &entry.sha256,
        });
    }
    let manifest = serde_json::to_vec(&Manifest {
        schema: SCHEMA,
        mode: MODE,
        source_session_id,
        files: listing,
    })
    .map_err(|_| BuildError::Io)?;

    let mut zip = Zip::new(BufWriter::new(out.try_clone()?));
    zip.entry(TRANSCRIPT, crc32(&transcript), &transcript)?;
    for ((file, path), entry) in files.iter().zip(&paths).zip(&measured) {
        zip.stream(path, file, entry)?;
    }
    zip.entry(MANIFEST, crc32(&manifest), &manifest)?;
    zip.finish()
}

struct Measured {
    size: u64,
    crc: u32,
    sha256: String,
}

fn measure(file: &Attachment<'_>) -> Result<Measured, BuildError> {
    let mut input = File::open(file.path)?;
    let mut sha = Sha256::new();
    let mut crc = Crc::new();
    let mut size: u64 = 0;
    let mut chunk = vec![0_u8; COPY_CHUNK];
    loop {
        let read = input.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        sha.update(&chunk[..read]);
        crc.update(&chunk[..read]);
        size += read as u64;
    }
    if size != file.size {
        return Err(BuildError::Changed);
    }
    Ok(Measured {
        size,
        crc: crc.finish(),
        sha256: hex(&sha.finalize()),
    })
}

struct Entry {
    name: String,
    crc: u32,
    size: u32,
    offset: u32,
}

/// A sequential "stored" ZIP writer that hashes what it writes.
struct Zip {
    out: BufWriter<File>,
    sha: Sha256,
    written: u64,
    entries: Vec<Entry>,
}

impl Zip {
    fn new(out: BufWriter<File>) -> Self {
        Self {
            out,
            sha: Sha256::new(),
            written: 0,
            entries: Vec::new(),
        }
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), BuildError> {
        self.out.write_all(bytes)?;
        self.sha.update(bytes);
        self.written += bytes.len() as u64;
        Ok(())
    }

    fn header(&mut self, name: &str, crc: u32, size: u64) -> Result<(), BuildError> {
        let offset = u32::try_from(self.written).map_err(|_| BuildError::TooLarge)?;
        let size = u32::try_from(size).map_err(|_| BuildError::TooLarge)?;
        let length = u16::try_from(name.len()).map_err(|_| BuildError::TooLarge)?;
        if self.entries.len() >= usize::from(u16::MAX) {
            return Err(BuildError::TooLarge);
        }
        let mut header = Vec::with_capacity(30 + name.len());
        header.extend_from_slice(&LOCAL_SIGNATURE.to_le_bytes());
        header.extend_from_slice(&VERSION.to_le_bytes());
        header.extend_from_slice(&UTF8_NAMES.to_le_bytes());
        header.extend_from_slice(&0_u16.to_le_bytes()); // stored
        header.extend_from_slice(&0_u16.to_le_bytes()); // time
        header.extend_from_slice(&DOS_DATE.to_le_bytes());
        header.extend_from_slice(&crc.to_le_bytes());
        header.extend_from_slice(&size.to_le_bytes()); // compressed
        header.extend_from_slice(&size.to_le_bytes()); // uncompressed
        header.extend_from_slice(&length.to_le_bytes());
        header.extend_from_slice(&0_u16.to_le_bytes()); // extra
        header.extend_from_slice(name.as_bytes());
        self.put(&header)?;
        self.entries.push(Entry {
            name: name.to_owned(),
            crc,
            size,
            offset,
        });
        Ok(())
    }

    fn entry(&mut self, name: &str, crc: u32, data: &[u8]) -> Result<(), BuildError> {
        self.header(name, crc, data.len() as u64)?;
        self.put(data)
    }

    /// Streams a file whose size and CRC were measured; the bytes must match
    /// the measurement again.
    fn stream(
        &mut self,
        name: &str,
        file: &Attachment<'_>,
        measured: &Measured,
    ) -> Result<(), BuildError> {
        self.header(name, measured.crc, measured.size)?;
        let mut input = File::open(file.path)?;
        let mut sha = Sha256::new();
        let mut size: u64 = 0;
        let mut chunk = vec![0_u8; COPY_CHUNK];
        loop {
            let read = input.read(&mut chunk)?;
            if read == 0 {
                break;
            }
            sha.update(&chunk[..read]);
            size += read as u64;
            if size > measured.size {
                return Err(BuildError::Changed);
            }
            self.put(&chunk[..read])?;
        }
        if size != measured.size || hex(&sha.finalize()) != measured.sha256 {
            return Err(BuildError::Changed);
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Built, BuildError> {
        let directory = u32::try_from(self.written).map_err(|_| BuildError::TooLarge)?;
        let entries = std::mem::take(&mut self.entries);
        let mut central = Vec::new();
        for entry in &entries {
            central.extend_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
            central.extend_from_slice(&VERSION.to_le_bytes()); // made by (MS-DOS)
            central.extend_from_slice(&VERSION.to_le_bytes()); // needed
            central.extend_from_slice(&UTF8_NAMES.to_le_bytes());
            central.extend_from_slice(&0_u16.to_le_bytes()); // stored
            central.extend_from_slice(&0_u16.to_le_bytes()); // time
            central.extend_from_slice(&DOS_DATE.to_le_bytes());
            central.extend_from_slice(&entry.crc.to_le_bytes());
            central.extend_from_slice(&entry.size.to_le_bytes());
            central.extend_from_slice(&entry.size.to_le_bytes());
            central.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0_u16.to_le_bytes()); // extra
            central.extend_from_slice(&0_u16.to_le_bytes()); // comment
            central.extend_from_slice(&0_u16.to_le_bytes()); // disk
            central.extend_from_slice(&0_u16.to_le_bytes()); // internal attributes
            central.extend_from_slice(&0_u32.to_le_bytes()); // external attributes
            central.extend_from_slice(&entry.offset.to_le_bytes());
            central.extend_from_slice(entry.name.as_bytes());
        }
        let size = u32::try_from(central.len()).map_err(|_| BuildError::TooLarge)?;
        let count = u16::try_from(entries.len()).map_err(|_| BuildError::TooLarge)?;
        self.put(&central)?;
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&END_SIGNATURE.to_le_bytes());
        end.extend_from_slice(&0_u16.to_le_bytes());
        end.extend_from_slice(&0_u16.to_le_bytes());
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(&size.to_le_bytes());
        end.extend_from_slice(&directory.to_le_bytes());
        end.extend_from_slice(&0_u16.to_le_bytes());
        self.put(&end)?;
        self.out.flush()?;
        // The offsets of the whole archive must also fit plain ZIP.
        u32::try_from(self.written).map_err(|_| BuildError::TooLarge)?;
        Ok(Built {
            bytes: self.written,
            sha256: hex(&self.sha.finalize()),
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

// ---------------------------------------------------------------------------
// CRC-32 (IEEE, the ZIP one)
// ---------------------------------------------------------------------------

const fn crc_table() -> [u32; 256] {
    let mut table = [0_u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 1 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

static CRC_TABLE: [u32; 256] = crc_table();

struct Crc(u32);

impl Crc {
    fn new() -> Self {
        Self(0xFFFF_FFFF)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = CRC_TABLE[((self.0 ^ u32::from(byte)) & 0xFF) as usize] ^ (self.0 >> 8);
        }
    }

    fn finish(self) -> u32 {
        !self.0
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = Crc::new();
    crc.update(bytes);
    crc.finish()
}

// ---------------------------------------------------------------------------
// Names and messages
// ---------------------------------------------------------------------------

fn utf16(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Characters the importer's `attachmentPath` refuses inside a segment.
fn forbidden(character: char) -> bool {
    character.is_control()
        || "/\\:*?\"<>|".contains(character)
        || ('\u{2028}'..='\u{202e}').contains(&character)
        || ('\u{2066}'..='\u{2069}').contains(&character)
}

/// One safe path segment of a display name: no separators, controls or bidi
/// controls, no trailing space or dot, at most 60 UTF-16 units, never empty.
/// A long name keeps its extension (up to 16 units).
pub fn segment(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .map(|character| if forbidden(character) { '_' } else { character })
        .collect();
    let cleaned = cleaned.trim_end_matches([' ', '.']);
    if cleaned.is_empty() {
        return "_".to_owned();
    }
    if utf16(cleaned) <= SEGMENT_UNITS {
        return cleaned.to_owned();
    }
    let (stem, extension) = match cleaned.rfind('.') {
        Some(at) if at > 0 && utf16(&cleaned[at..]) <= EXTENSION_UNITS => {
            (&cleaned[..at], &cleaned[at..])
        }
        _ => (cleaned, ""),
    };
    let room = SEGMENT_UNITS - utf16(extension);
    let mut shortened = String::new();
    let mut used = 0;
    for character in stem.chars() {
        let width = character.len_utf16();
        if used + width > room {
            break;
        }
        shortened.push(character);
        used += width;
    }
    let shortened = shortened.trim_end_matches([' ', '.']);
    let name = format!("{shortened}{extension}");
    if name.is_empty() {
        "_".to_owned()
    } else {
        name
    }
}

/// Splits a message that exceeds the Web append limit into consecutive parts
/// of at most [`MESSAGE_UNITS`] UTF-16 units, preferring a line break in the
/// second half of the window. Nothing is dropped; parts with no visible text
/// are omitted (the server would skip them).
pub fn split_message(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while utf16(rest) > MESSAGE_UNITS {
        let mut used = 0;
        let mut cut = 0;
        for (at, character) in rest.char_indices() {
            let width = character.len_utf16();
            if used + width > MESSAGE_UNITS {
                break;
            }
            used += width;
            cut = at + character.len_utf8();
        }
        let window = &rest[..cut];
        let cut = window
            .rfind('\n')
            .filter(|&at| at >= cut / 2)
            .map_or(cut, |at| at + 1);
        parts.push(rest[..cut].to_owned());
        rest = &rest[cut..];
    }
    parts.push(rest.to_owned());
    parts.retain(|part| !part.trim().is_empty());
    parts
}

/// The archive segment of `name` after the server's own cleaning
/// (`NanoDesktopContextImport.SafeName`'s first steps): separators, controls,
/// quotes and the backtick become one `_` per run, and no dot or blank stays
/// at either end.
fn server_cleaned(name: &str) -> String {
    let segment = segment(name);
    let mut cleaned = String::with_capacity(segment.len());
    let mut in_run = false;
    for character in segment.trim().chars() {
        if character.is_control() || matches!(character, '/' | '\\' | '`' | '"' | '\'') {
            if !in_run {
                cleaned.push('_');
            }
            in_run = true;
        } else {
            cleaned.push(character);
            in_run = false;
        }
    }
    cleaned.trim_matches([' ', '.']).to_owned()
}

/// The name Nano Web would store for `name`, or `None` when it refuses to
/// store it as it is: nothing is left, there is no extension (a dot after the
/// first character), the name is longer than 180 UTF-8 bytes or the extension
/// longer than 32 (`SafeName`). Its media type is chosen from this name.
pub fn server_name(name: &str) -> Option<String> {
    let cleaned = server_cleaned(name);
    let dot = cleaned.rfind('.').filter(|&at| at > 0)?;
    (cleaned.len() <= 180 && cleaned.len() - dot <= 32).then_some(cleaned)
}

/// One character through .NET's invariant case mapping, which is simple (one
/// character to one): `ß` stays `ß`, unlike Rust's full mapping to `SS`.
fn simple_fold(character: char) -> char {
    let mut upper = character.to_uppercase();
    let upper = match (upper.next(), upper.next()) {
        (Some(only), None) => only,
        _ => character,
    };
    let mut lower = upper.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(only), None) => only,
        _ => upper,
    }
}

/// The name as the server compares it inside one message: its cleaned
/// segment, case-folded the way `ToUpperInvariant().ToLowerInvariant()` does.
pub fn name_key(name: &str) -> String {
    server_cleaned(name).chars().map(simple_fold).collect()
}

/// A refusal to export: nothing is shortened or skipped silently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportError {
    /// A complete history block was cut short by the reader.
    Truncated,
}

/// One approved file, as far as the rows are concerned.
#[derive(Clone, Copy, Debug)]
pub struct FileOrigin<'a> {
    /// The display name; its archive segment and server key come from it.
    pub name: &'a str,
    /// The history blocks the file belongs to, if any.
    pub block_ids: &'a [String],
}

struct Turn<'a> {
    id: &'a str,
    role: &'static str,
    parts: Vec<String>,
    /// Files of a user turn: they ride on its first part.
    own: Vec<usize>,
    /// Files of an assistant turn: they follow it in rows of their own.
    after: Vec<usize>,
}

/// First-fit packing of `files` into rows of at most
/// [`MAX_FILES_PER_MESSAGE`] files with distinct [`name_key`]s, in order.
fn pack(files: &[usize], origins: &[FileOrigin<'_>]) -> Vec<Vec<usize>> {
    let mut rows: Vec<(Vec<usize>, std::collections::HashSet<String>)> = Vec::new();
    for &file in files {
        let key = origins
            .get(file)
            .map(|origin| name_key(origin.name))
            .unwrap_or_default();
        match rows
            .iter_mut()
            .find(|(row, keys)| row.len() < MAX_FILES_PER_MESSAGE && !keys.contains(&key))
        {
            Some((row, keys)) => {
                row.push(file);
                keys.insert(key);
            }
            None => rows.push((vec![file], std::iter::once(key).collect())),
        }
    }
    rows.into_iter().map(|(row, _)| row).collect()
}

fn attachment_row(files: Vec<usize>) -> Message {
    Message {
        role: "user",
        content: String::new(),
        files,
    }
}

/// The complete user and assistant turns of a typed history, in order, each
/// within the Web message limit, with every approved file attached to the
/// **user** turn it belongs to (the first of its history blocks that was
/// exported). A file whose first exported block is an assistant turn follows
/// that turn in an empty-text user row; a file with no exported block goes in
/// such rows at the end. Rows are packed to the server's limits (see the
/// module notes). Each index of `files` appears in exactly one row. A
/// truncated block is refused.
///
/// # Errors
/// [`ExportError::Truncated`] when a complete block was cut short.
pub fn export_messages(
    blocks: &[NativeBlock],
    files: &[FileOrigin<'_>],
) -> Result<Vec<Message>, ExportError> {
    let mut turns: Vec<Turn<'_>> = Vec::new();
    for block in blocks {
        let role = match block.kind {
            BlockKind::User => "user",
            BlockKind::Assistant => "assistant",
            _ => continue,
        };
        if block.status != BlockStatus::Complete {
            continue;
        }
        let Some(text) = block.text.as_deref().filter(|text| !text.trim().is_empty()) else {
            continue;
        };
        if block.truncated == Some(true) {
            return Err(ExportError::Truncated);
        }
        let parts = split_message(text);
        if !parts.is_empty() {
            turns.push(Turn {
                id: block.id.as_str(),
                role,
                parts,
                own: Vec::new(),
                after: Vec::new(),
            });
        }
    }
    let mut tail = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let owner = file
            .block_ids
            .iter()
            .find_map(|id| turns.iter().position(|turn| turn.id == id.as_str()));
        match owner {
            Some(turn) if turns[turn].role == "user" => turns[turn].own.push(index),
            Some(turn) => turns[turn].after.push(index),
            None => tail.push(index),
        }
    }
    let mut messages = Vec::new();
    for turn in turns {
        let mut own = pack(&turn.own, files).into_iter();
        let first_files = own.next().unwrap_or_default();
        for (at, part) in turn.parts.into_iter().enumerate() {
            messages.push(Message {
                role: turn.role,
                content: part,
                files: if at == 0 {
                    first_files.clone()
                } else {
                    Vec::new()
                },
            });
        }
        messages.extend(own.map(attachment_row));
        messages.extend(pack(&turn.after, files).into_iter().map(attachment_row));
    }
    messages.extend(pack(&tail, files).into_iter().map(attachment_row));
    Ok(messages)
}

/// Reader-side checks of the archive, for the tests of this module and of the
/// hosts that write it. Not part of any production path.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod test_support {
    use super::*;
    use std::collections::HashMap;

    /// One entry as a reader sees it.
    #[derive(Debug)]
    pub struct Read {
        pub name: String,
        pub data: Vec<u8>,
        pub flags: u16,
        pub method: u16,
        pub external: u32,
    }

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([bytes[at], bytes[at + 1]])
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }

    /// An independent reader: end record, central directory, then each local
    /// header. It trusts nothing it has not cross-checked.
    pub fn read_zip(bytes: &[u8]) -> Vec<Read> {
        let end = bytes.len() - 22;
        assert_eq!(u32_at(bytes, end), END_SIGNATURE, "no trailing comment");
        let count = usize::from(u16_at(bytes, end + 10));
        assert_eq!(usize::from(u16_at(bytes, end + 8)), count);
        let size = u32_at(bytes, end + 12) as usize;
        let mut at = u32_at(bytes, end + 16) as usize;
        assert_eq!(at + size, end, "the directory ends at the end record");
        let mut entries = Vec::new();
        for _ in 0..count {
            assert_eq!(u32_at(bytes, at), CENTRAL_SIGNATURE);
            let flags = u16_at(bytes, at + 8);
            let method = u16_at(bytes, at + 10);
            let crc = u32_at(bytes, at + 16);
            let compressed = u32_at(bytes, at + 20) as usize;
            let plain = u32_at(bytes, at + 24) as usize;
            assert_eq!(compressed, plain);
            let name_length = usize::from(u16_at(bytes, at + 28));
            assert_eq!(u16_at(bytes, at + 30), 0, "no extra field");
            assert_eq!(u16_at(bytes, at + 32), 0, "no comment");
            let external = u32_at(bytes, at + 38);
            let local = u32_at(bytes, at + 42) as usize;
            let name = std::str::from_utf8(&bytes[at + 46..at + 46 + name_length])
                .expect("utf-8 name")
                .to_owned();
            // The local header repeats the same facts.
            assert_eq!(u32_at(bytes, local), LOCAL_SIGNATURE);
            assert_eq!(u16_at(bytes, local + 6), flags);
            assert_eq!(u32_at(bytes, local + 14), crc);
            assert_eq!(u32_at(bytes, local + 22) as usize, plain);
            assert_eq!(usize::from(u16_at(bytes, local + 26)), name_length);
            assert_eq!(u16_at(bytes, local + 28), 0);
            let start = local + 30 + name_length;
            let data = bytes[start..start + plain].to_vec();
            assert_eq!(crc32(&data), crc, "{name}: CRC-32");
            entries.push(Read {
                name,
                data,
                flags,
                method,
                external,
            });
            at += 46 + name_length;
        }
        assert_eq!(at, end);
        entries
    }

    /// The importer's checks (`import-web-dialog.js`), applied to the entries.
    pub fn importer_accepts(entries: &[Read]) -> (usize, usize) {
        let mut folders = std::collections::HashSet::new();
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names.last(), Some(&MANIFEST), "the manifest is last");
        assert_eq!(names[0], TRANSCRIPT);
        for entry in entries {
            assert_eq!(entry.method, 0);
            assert_eq!(entry.flags, UTF8_NAMES);
            assert_eq!(entry.external, 0, "a regular file, no directory bit");
            if entry.name != TRANSCRIPT && entry.name != MANIFEST {
                let rest = entry.name.strip_prefix("attachments/").expect("prefix");
                let (folder, file) = rest.split_once('/').expect("folder");
                assert!(
                    !folder.starts_with('0')
                        && !folder.is_empty()
                        && folder.bytes().all(|byte| byte.is_ascii_digit()),
                    "{folder}"
                );
                assert!(folders.insert(folder.to_owned()), "one file per folder");
                let name = file.strip_prefix("file-").expect("file- prefix");
                assert!(!name.is_empty() && utf16(name) <= 60, "{name}");
                assert!(!name.chars().any(forbidden), "{name}");
                assert!(!name.ends_with([' ', '.']), "{name}");
            }
        }
        let unique: std::collections::HashSet<&&str> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "no repeated entry");

        let manifest: serde_json::Value =
            serde_json::from_slice(&entries.last().expect("manifest").data).expect("json");
        assert_eq!(manifest["schema"], SCHEMA);
        assert_eq!(manifest["mode"], MODE);
        let source = manifest["sourceSessionId"].as_str().expect("source");
        assert!(!source.trim().is_empty() && source.len() <= 200);
        let listed = manifest["files"].as_array().expect("files");
        assert_eq!(listed.len(), entries.len() - 1);
        let by_name: HashMap<&str, &Read> = entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry))
            .collect();
        for file in listed {
            let path = file["path"].as_str().expect("path");
            let entry = by_name.get(path).expect("listed entry exists");
            assert_eq!(file["size"].as_u64(), Some(entry.data.len() as u64));
            assert_eq!(
                file["sha256"].as_str(),
                Some(hex(&Sha256::digest(&entry.data)).as_str())
            );
        }
        // The transcript: every line has role, content and an attachments
        // array; every non-transcript file is referenced exactly once.
        let mut remaining: std::collections::HashSet<&str> =
            names[1..names.len() - 1].iter().copied().collect();
        let text = std::str::from_utf8(&entries[0].data).expect("utf-8");
        assert!(
            !text.contains(['\u{2028}', '\u{2029}', '\r']),
            "one object per line for readline"
        );
        let mut lines = 0;
        for line in text.lines() {
            let row: serde_json::Value = serde_json::from_str(line).expect("line");
            assert!(row["role"].is_string() && row["content"].is_string());
            for attachment in row["attachments"].as_array().expect("attachments") {
                assert_eq!(attachment["kind"], "workspace-file");
                assert!(attachment.get("sourcePath").is_none());
                let path = attachment["archivePath"].as_str().expect("path");
                assert!(by_name.contains_key(path) && path != TRANSCRIPT);
                assert!(
                    attachment["mimeType"].is_string(),
                    "a media type or null for the importer"
                );
                remaining.remove(path);
            }
            lines += 1;
        }
        assert!(lines > 0 && remaining.is_empty(), "{remaining:?}");
        (lines, folders.len())
    }

    /// Every byte value, so a text-mode or lossy copy would show.
    pub fn binary(length: usize, seed: u8) -> Vec<u8> {
        (0..length)
            .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{binary, importer_accepts, read_zip};
    use super::*;
    use std::io::{Seek as _, SeekFrom};

    struct Staged {
        directory: std::path::PathBuf,
    }

    impl Staged {
        fn new(purpose: &str) -> Self {
            Self {
                directory: tempfile::Builder::new()
                    .prefix(purpose)
                    .tempdir()
                    .expect("dir")
                    .keep(),
            }
        }

        fn file(&self, name: &str, bytes: &[u8]) -> std::path::PathBuf {
            let path = self.directory.join(name);
            std::fs::write(&path, bytes).expect("write staged file");
            path
        }
    }

    impl Drop for Staged {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    fn output() -> File {
        tempfile::tempfile().expect("spool")
    }

    fn contents(file: &File) -> Vec<u8> {
        let mut reader = file.try_clone().expect("clone");
        reader.seek(SeekFrom::Start(0)).expect("seek");
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).expect("read");
        bytes
    }

    fn message(role: &'static str, content: &str, files: &[usize]) -> Message {
        Message {
            role,
            content: content.to_owned(),
            files: files.to_vec(),
        }
    }

    #[test]
    fn the_crc_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn a_binary_fixture_round_trips_byte_for_byte_through_the_importer_rules() {
        let staged = Staged::new("web-send-archive");
        let png = binary(70_000, 3); // crosses several copy chunks
        let odd = binary(1, 9);
        let first = staged.file("one.bin", &png);
        let second = staged.file("two.bin", &odd);
        let files = [
            Attachment {
                name: "chart.png",
                mime: "image/png",
                path: &first,
                size: png.len() as u64,
            },
            Attachment {
                name: "x",
                mime: "application/octet-stream",
                path: &second,
                size: 1,
            },
        ];
        let messages = [
            message("user", "Look at \"this\"\nplease \u{2028} \u{1F600}", &[0]),
            message("assistant", "Done.", &[1]),
        ];
        let out = output();
        let built = build(
            &out,
            "11111111-2222-3333-4444-555555555555",
            &messages,
            &files,
        )
        .expect("archive");
        let bytes = contents(&out);
        assert_eq!(built.bytes, bytes.len() as u64);
        assert_eq!(built.sha256, hex(&Sha256::digest(&bytes)));

        let entries = read_zip(&bytes);
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            [
                "messages.jsonl",
                "attachments/1/file-chart.png",
                "attachments/2/file-x",
                "manifest.json"
            ]
        );
        assert_eq!(importer_accepts(&entries), (2, 2));
        assert_eq!(entries[1].data, png, "bytes are untouched");
        assert_eq!(entries[2].data, odd);
        let transcript = std::str::from_utf8(&entries[0].data).expect("utf-8");
        let first_line: serde_json::Value =
            serde_json::from_str(transcript.lines().next().expect("line")).expect("json");
        assert_eq!(
            first_line["content"], "Look at \"this\"\nplease \u{2028} \u{1F600}",
            "the escaped separator still decodes to the same text"
        );
    }

    #[test]
    fn the_same_snapshot_gives_the_same_bytes_and_a_change_gives_others() {
        let staged = Staged::new("web-send-determinism");
        let bytes = binary(5_000, 1);
        let path = staged.file("a.bin", &bytes);
        let files = [Attachment {
            name: "a.bin",
            mime: "application/octet-stream",
            path: &path,
            size: bytes.len() as u64,
        }];
        let messages = [message("user", "Hello", &[0])];
        let one = build(&output(), "s", &messages, &files).expect("one");
        let two = build(&output(), "s", &messages, &files).expect("two");
        assert_eq!(one, two, "identical bytes and SHA-256");
        let changed = [message("user", "Hello!", &[0])];
        assert_ne!(
            build(&output(), "s", &changed, &files)
                .expect("changed")
                .sha256,
            one.sha256
        );
        std::fs::write(&path, binary(5_000, 2)).expect("rewrite");
        assert_ne!(
            build(&output(), "s", &messages, &files)
                .expect("bytes")
                .sha256,
            one.sha256
        );
    }

    #[test]
    fn a_text_only_dialog_is_just_the_transcript_and_the_manifest() {
        let out = output();
        build(
            &out,
            "s",
            &[
                message("user", "Hi", &[]),
                message("assistant", "Hello", &[]),
            ],
            &[],
        )
        .expect("archive");
        let entries = read_zip(&contents(&out));
        assert_eq!(entries.len(), 2);
        assert_eq!(importer_accepts(&entries), (2, 0));
    }

    #[test]
    fn a_file_that_changes_size_or_disappears_stops_the_build() {
        let staged = Staged::new("web-send-changed");
        let path = staged.file("a.bin", &binary(100, 1));
        let lying = [Attachment {
            name: "a.bin",
            mime: "application/octet-stream",
            path: &path,
            size: 101,
        }];
        assert_eq!(
            build(&output(), "s", &[message("user", "x", &[0])], &lying),
            Err(BuildError::Changed)
        );
        let gone = [Attachment {
            name: "gone.bin",
            mime: "application/octet-stream",
            path: &staged.directory.join("gone.bin"),
            size: 1,
        }];
        assert_eq!(
            build(&output(), "s", &[message("user", "x", &[0])], &gone),
            Err(BuildError::Io)
        );
    }

    #[test]
    fn names_are_safe_segments_the_importer_accepts() {
        assert_eq!(segment("report.pdf"), "report.pdf");
        // Only the part after the last separator is a name.
        assert_eq!(segment("a/b\\c:d*e?f\"g<h>i|j.txt"), "c_d_e_f_g_h_i_j.txt");
        assert_eq!(segment("dir/inner/report.pdf"), "report.pdf");
        assert_eq!(segment("a:b*c?d.txt"), "a_b_c_d.txt");
        assert_eq!(segment("line\nbreak\u{202e}.txt"), "line_break_.txt");
        assert_eq!(segment("trailing. . "), "trailing");
        assert_eq!(segment("..."), "_");
        assert_eq!(segment(""), "_");
        assert_eq!(
            segment("CON"),
            "CON",
            "the file- prefix is not a device name"
        );
        let long = format!("{}.markdown", "n".repeat(100));
        let short = segment(&long);
        assert!(
            utf16(&short) <= 60 && short.ends_with(".markdown"),
            "{short}"
        );
        // Surrogate pairs count as two units and are never cut in half.
        let emoji = "\u{1F600}".repeat(40);
        let cut = segment(&emoji);
        assert!(utf16(&cut) <= 60 && cut.chars().all(|c| c == '\u{1F600}'));
        // A long extension is not kept whole.
        let odd = format!("a.{}", "e".repeat(80));
        assert!(utf16(&segment(&odd)) <= 60);
        assert_eq!(archive_path(0, "a b.txt"), "attachments/1/file-a b.txt");
        assert_eq!(archive_path(11, "x"), "attachments/12/file-x");
    }

    #[test]
    fn a_long_message_is_split_without_losing_a_character() {
        assert_eq!(split_message("short"), ["short"]);
        let exact = "a".repeat(MESSAGE_UNITS);
        assert_eq!(split_message(&exact), std::slice::from_ref(&exact));
        let line = format!("{}\n", "b".repeat(9_999));
        let text = line.repeat(5);
        let parts = split_message(&text);
        assert!(parts.len() >= 3);
        assert!(parts.iter().all(|part| utf16(part) <= MESSAGE_UNITS));
        assert_eq!(parts.concat(), text, "split at line breaks, nothing lost");
        // Two-unit characters, no line breaks: cut on a character boundary.
        let emoji = "\u{1F600}".repeat(MESSAGE_UNITS);
        let parts = split_message(&emoji);
        assert!(parts.iter().all(|part| utf16(part) <= MESSAGE_UNITS));
        assert_eq!(parts.concat(), emoji);
        // A part that is only blank is dropped, as the server would skip it.
        let blank = format!("{}{}", "c".repeat(MESSAGE_UNITS), " ".repeat(10));
        assert_eq!(split_message(&blank), ["c".repeat(MESSAGE_UNITS)]);
    }

    fn block(id: &str, kind: BlockKind, text: Option<&str>) -> NativeBlock {
        NativeBlock {
            id: id.to_owned(),
            kind,
            label: String::new(),
            status: BlockStatus::Complete,
            text: text.map(str::to_owned),
            created_at: None,
            parent_id: None,
            safe_summary: None,
            title: None,
            tool_name: None,
            collapsible: None,
            truncated: None,
            fallback: None,
        }
    }

    fn history() -> Vec<NativeBlock> {
        vec![
            block("u1", BlockKind::User, Some("Review the data.")),
            block("t1", BlockKind::Thinking, Some("private")),
            block("a1", BlockKind::Assistant, Some("Reviewed.")),
        ]
    }

    fn origin<'a>(name: &'a str, blocks: &'a [String]) -> FileOrigin<'a> {
        FileOrigin {
            name,
            block_ids: blocks,
        }
    }

    fn shape(messages: &[Message]) -> Vec<(&'static str, bool, Vec<usize>)> {
        messages
            .iter()
            .map(|message| {
                (
                    message.role,
                    message.content.is_empty(),
                    message.files.clone(),
                )
            })
            .collect()
    }

    #[test]
    fn a_user_file_rides_on_its_own_user_row() {
        let owners = [vec!["u1".to_owned()]];
        let files = [origin("data.csv", &owners[0])];
        let messages = export_messages(&history(), &files).expect("rows");
        assert_eq!(
            shape(&messages),
            [("user", false, vec![0]), ("assistant", false, vec![])]
        );
    }

    #[test]
    fn an_assistant_file_follows_its_turn_in_an_empty_user_row() {
        let owners = [vec!["a1".to_owned()]];
        let files = [origin("report.pdf", &owners[0])];
        let messages = export_messages(&history(), &files).expect("rows");
        assert_eq!(
            shape(&messages),
            [
                ("user", false, vec![]),
                ("assistant", false, vec![]),
                ("user", true, vec![0])
            ]
        );
        assert!(
            messages
                .iter()
                .all(|message| message.role == "user" || message.files.is_empty()),
            "an assistant row never carries files"
        );
    }

    #[test]
    fn an_unlinked_file_goes_in_an_empty_user_row_at_the_end() {
        let none: [String; 0] = [];
        let unknown = ["not-an-exported-block".to_owned(), "t1".to_owned()];
        let files = [origin("a.txt", &none), origin("b.txt", &unknown)];
        let messages = export_messages(&history(), &files).expect("rows");
        assert_eq!(
            shape(&messages),
            [
                ("user", false, vec![]),
                ("assistant", false, vec![]),
                ("user", true, vec![0, 1])
            ]
        );
        // With no text at all the files still travel, in their own user row.
        let only = export_messages(&[], &files).expect("rows");
        assert_eq!(shape(&only), [("user", true, vec![0, 1])]);
    }

    #[test]
    fn at_most_ten_files_ride_on_one_row() {
        let owners = [vec!["u1".to_owned()]];
        let names: Vec<String> = (0..23).map(|index| format!("f{index}.txt")).collect();
        let files: Vec<FileOrigin<'_>> =
            names.iter().map(|name| origin(name, &owners[0])).collect();
        let messages = export_messages(&history(), &files).expect("rows");
        assert_eq!(
            shape(&messages),
            [
                ("user", false, (0..10).collect::<Vec<_>>()),
                ("user", true, (10..20).collect::<Vec<_>>()),
                ("user", true, (20..23).collect::<Vec<_>>()),
                ("assistant", false, vec![]),
            ]
        );
    }

    #[test]
    fn a_name_is_never_repeated_in_one_row_whatever_its_case() {
        let owners = [vec!["u1".to_owned()]];
        let files = [
            origin("Report.TXT", &owners[0]),
            origin("report.txt", &owners[0]),
            origin("other.txt", &owners[0]),
            // The server stores a quote as `_`: these two are the same name.
            origin("a'b.txt", &owners[0]),
            origin("a_b.txt", &owners[0]),
        ];
        let messages = export_messages(&history(), &files).expect("rows");
        assert_eq!(
            shape(&messages),
            [
                ("user", false, vec![0, 2, 3]),
                ("user", true, vec![1, 4]),
                ("assistant", false, vec![]),
            ]
        );
        // The server's case mapping is per character: no `ß` -> `SS`.
        assert_eq!(name_key("Straße.TXT"), "straße.txt");
        assert_ne!(name_key("Straße.txt"), name_key("STRASSE.txt"));
        assert_eq!(server_name("a b.txt").as_deref(), Some("a b.txt"));
        assert_eq!(server_name("a'b`c.txt").as_deref(), Some("a_b_c.txt"));
        // No extension (or only a leading dot) is not stored by the server.
        for refused in ["x", ".env", "noext.", "..."] {
            assert_eq!(server_name(refused), None, "{refused}");
        }
    }

    #[test]
    fn every_file_is_in_exactly_one_row_and_nothing_is_dropped() {
        let user = ["u1".to_owned()];
        let assistant = ["a1".to_owned()];
        let none: [String; 0] = [];
        let names: Vec<String> = (0..37).map(|index| format!("n{index}.bin")).collect();
        let files: Vec<FileOrigin<'_>> = names
            .iter()
            .enumerate()
            .map(|(index, name)| match index % 3 {
                0 => origin(name, &user),
                1 => origin(name, &assistant),
                _ => origin(name, &none),
            })
            .collect();
        let messages = export_messages(&history(), &files).expect("rows");
        let mut seen: Vec<usize> = messages
            .iter()
            .flat_map(|message| message.files.iter().copied())
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..37).collect::<Vec<_>>());
        for message in &messages {
            assert!(message.files.len() <= MAX_FILES_PER_MESSAGE);
            assert!(message.role == "user" || message.files.is_empty());
        }
    }

    #[test]
    fn a_truncated_block_is_refused_not_shortened() {
        let mut cut = history();
        cut[2].truncated = Some(true);
        assert_eq!(export_messages(&cut, &[]), Err(ExportError::Truncated));
    }

    #[test]
    fn a_row_with_only_files_is_an_archive_the_importer_accepts() {
        let staged = Staged::new("web-export-rows");
        let bytes = binary(300, 4);
        let one = staged.file("one.bin", &bytes);
        let owners = [vec!["a1".to_owned()]];
        let files = [origin("report.pdf", &owners[0])];
        let messages = export_messages(&history(), &files).expect("rows");
        let attachments = [Attachment {
            name: "report.pdf",
            mime: "application/pdf",
            path: &one,
            size: bytes.len() as u64,
        }];
        let out = output();
        build(&out, "s", &messages, &attachments).expect("archive");
        let entries = read_zip(&contents(&out));
        assert_eq!(importer_accepts(&entries), (3, 1));
        let transcript = std::str::from_utf8(&entries[0].data).expect("utf-8");
        let last: serde_json::Value =
            serde_json::from_str(transcript.lines().last().expect("line")).expect("json");
        assert_eq!(
            (last["role"].as_str(), last["content"].as_str()),
            (Some("user"), Some(""))
        );
        assert_eq!(last["attachments"].as_array().map(Vec::len), Some(1));
    }
}
