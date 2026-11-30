//! The files a `web-send` may carry, and nothing else.
//!
//! A file is named by the person in exactly one of two ways:
//!
//! - `--file <relative>`: a regular file below the session's approved
//!   workspace root (the project directory of a received transfer, or the
//!   verified copy of a Web dialog). The path must be relative, made of plain
//!   names only (no `.`/`..`, no empty part, no backslash or `:`, no control
//!   character, no `.git` part), and every step from the root to the file is
//!   inspected without following a link or reparse point. Nothing is ever
//!   fetched from anywhere else, and no absolute path is accepted.
//! - `--attachment <id>`: one file the receipt itself names (a restored
//!   transfer's checkpoint attachment, or an attachment of the verified Web
//!   dialog manifest), by its exact recorded id. Its name is the recorded one;
//!   a Web dialog's bytes must still match the size and SHA-256 its manifest
//!   recorded.
//!
//! Each accepted file is read **once** into a private staging copy that holds
//! exactly the bytes that are later archived and shown to the person: the copy
//! is measured while it is written and checked against the type its name
//! claims (`policy`). The original is only read.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use super::policy::{self, Refusal};
use super::{Known, SendError};
use crate::is_link;

/// A file named by the person, opened without following a link.
pub(crate) struct Candidate {
    /// How the person named it; the only text an error repeats.
    pub label: String,
    /// The display name that decides its type and its archive name.
    pub name: String,
    file: File,
    /// A Web dialog attachment must still be what its manifest recorded.
    expect: Option<(u64, String)>,
}

/// One file copied into the private staging directory.
#[derive(Debug)]
pub(crate) struct Staged {
    pub name: String,
    pub mime: &'static str,
    pub path: PathBuf,
    pub size: u64,
}

const RESERVED: [&str; 2] = ["messages.jsonl", "manifest.json"];

/// A relative path made of plain names, or why not. Reads nothing.
fn plain_parts(relative: &str) -> Result<Vec<&str>, &'static str> {
    if relative.is_empty() || relative.chars().any(char::is_control) {
        return Err("it is not a usable relative path");
    }
    if relative.starts_with(['/', '\\']) || Path::new(relative).is_absolute() {
        return Err("absolute paths are not accepted; name a file below the workspace");
    }
    if relative.contains(['\\', ':']) {
        return Err("a backslash or a colon is not accepted in a path");
    }
    let mut parts = Vec::new();
    for part in relative.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err("a path may not contain empty, `.` or `..` parts");
        }
        if part.eq_ignore_ascii_case(".git") {
            return Err("files of .git are never sent");
        }
        // Windows drops these silently, so the name would not be the file.
        if part.ends_with([' ', '.']) {
            return Err("a path part may not end with a dot or a blank");
        }
        parts.push(part);
    }
    Ok(parts)
}

/// A path the importer's own copy reserves: its transcript, its manifest and
/// the attachments folder. They are sent only through `--attachment`.
fn reserved(parts: &[&str]) -> bool {
    parts.first().is_some_and(|first| {
        *first == "attachments" || (parts.len() == 1 && RESERVED.iter().any(|name| name == first))
    })
}

fn inspect(path: &Path) -> Result<fs::Metadata, &'static str> {
    let metadata = fs::symlink_metadata(path).map_err(|_| "it was not found")?;
    if is_link(&metadata) {
        return Err("links are not followed");
    }
    Ok(metadata)
}

/// Opens `relative` below `root`, one step at a time, refusing every link.
/// `dialog` marks the copy of a Web dialog, whose own files are not
/// workspace files.
pub(crate) fn open_workspace_file(
    root: &Path,
    relative: &str,
    dialog: bool,
) -> Result<(File, PathBuf), &'static str> {
    let parts = plain_parts(relative)?;
    if dialog && reserved(&parts) {
        return Err("this file belongs to the saved dialog; use --attachment for its files");
    }
    let root = fs::canonicalize(root).map_err(|_| "the workspace is not available")?;
    let mut path = root.clone();
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let metadata = inspect(&path)?;
        let last = index + 1 == parts.len();
        if last && !metadata.is_file() {
            return Err("it is not a regular file");
        }
        if !last && !metadata.is_dir() {
            return Err("a folder on its path is not a plain folder");
        }
    }
    let canonical = fs::canonicalize(&path).map_err(|_| "it was not found")?;
    if !canonical.starts_with(&root) {
        return Err("it is outside the workspace");
    }
    let file = File::open(&canonical).map_err(|_| "it could not be opened")?;
    // The handle is what is read: it must be the plain file inspected above.
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) || inspect(&canonical).is_err() {
        return Err("it changed while it was opened");
    }
    Ok((file, canonical))
}

/// The files the person named, opened and de-duplicated, in the order given:
/// `--file` entries first, then `--attachment` entries.
pub(crate) fn candidates(
    known: &Known,
    files: &[String],
    attachments: &[String],
) -> Result<Vec<Candidate>, SendError> {
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for relative in files {
        let label = format!("--file {relative}");
        let refuse = |reason| SendError::File {
            label: label.clone(),
            reason,
        };
        let (file, canonical) =
            open_workspace_file(&known.project, relative, known.dialog).map_err(refuse)?;
        let name = canonical
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| refuse("its name is not valid text"))?
            .to_owned();
        if !seen.insert(canonical.clone()) {
            return Err(refuse("it is listed twice"));
        }
        found.push(Candidate {
            label,
            name,
            file,
            expect: None,
        });
    }
    for id in attachments {
        let label = format!("--attachment {id}");
        let refuse = |reason| SendError::File {
            label: label.clone(),
            reason,
        };
        let receipt = known
            .receipt
            .iter()
            .find(|attachment| attachment.id == *id)
            .ok_or_else(|| refuse("the receipt of this session names no such attachment"))?;
        let file = (known.open_receipt)(receipt).map_err(refuse)?;
        if !seen.insert(PathBuf::from(&receipt.locator)) {
            return Err(refuse("it is listed twice"));
        }
        found.push(Candidate {
            label,
            name: receipt.name.clone(),
            file,
            expect: receipt.expect.clone(),
        });
    }
    Ok(found)
}

/// The sum of the sizes of the opened files, by their metadata.
pub(crate) fn total(candidates: &[Candidate]) -> Result<u64, SendError> {
    let mut total: u64 = 0;
    for candidate in candidates {
        let size = candidate
            .file
            .metadata()
            .map_err(|_| SendError::File {
                label: candidate.label.clone(),
                reason: Refusal::Unreadable.text(),
            })?
            .len();
        total = total.saturating_add(size);
    }
    Ok(total)
}

/// Refuses an unsupported type before a single byte is read or copied.
pub(crate) fn screen(candidates: &[Candidate]) -> Result<(), SendError> {
    for candidate in candidates {
        policy::kind_of(&candidate.name).map_err(|refusal| SendError::File {
            label: candidate.label.clone(),
            reason: refusal.text(),
        })?;
    }
    Ok(())
}

/// Copies every candidate into `staging`, one private file each. `limit` is
/// the plan's `maxRequestBytes` when it is known: the sum of the files can
/// only be refused here, before the bytes are copied, by their sizes.
pub(crate) fn stage(
    candidates: Vec<Candidate>,
    staging: &Path,
    limit: Option<u64>,
) -> Result<Vec<Staged>, SendError> {
    screen(&candidates)?;
    let total = total(&candidates)?;
    if limit.is_some_and(|limit| total > limit) {
        return Err(SendError::TooLarge);
    }
    let mut staged = Vec::with_capacity(candidates.len());
    for (index, candidate) in candidates.into_iter().enumerate() {
        let refuse = |reason: &'static str| SendError::File {
            label: candidate.label.clone(),
            reason,
        };
        let kind = policy::kind_of(&candidate.name).map_err(|refusal| refuse(refusal.text()))?;
        let path = staging.join(format!("file-{index}"));
        let (size, sha256) = copy_exact(&candidate.file, &path).map_err(|reason| refuse(reason))?;
        if let Some((expected_size, expected_sha)) = &candidate.expect
            && (*expected_size != size || *expected_sha != sha256)
        {
            return Err(refuse(
                "it no longer matches the size and SHA-256 its receipt recorded",
            ));
        }
        let mut copy = File::open(&path).map_err(|_| refuse(Refusal::Unreadable.text()))?;
        let checked =
            policy::check_content(kind, &mut copy).map_err(|refusal| refuse(refusal.text()))?;
        if checked != size {
            return Err(refuse("it changed while it was copied"));
        }
        // The original must still be the same length after the copy.
        if candidate
            .file
            .metadata()
            .map_or(true, |metadata| metadata.len() != size)
        {
            return Err(refuse("it changed while it was copied"));
        }
        staged.push(Staged {
            name: candidate.name.clone(),
            mime: kind.mime,
            path,
            size,
        });
    }
    Ok(staged)
}

/// Reads `source` from its start and writes the same bytes to the new file
/// `target`, returning the byte count and the lowercase hex SHA-256.
fn copy_exact(source: &File, target: &Path) -> Result<(u64, String), &'static str> {
    let mut input = source.try_clone().map_err(|_| Refusal::Unreadable.text())?;
    input
        .seek(SeekFrom::Start(0))
        .map_err(|_| Refusal::Unreadable.text())?;
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|_| "the private staging copy could not be created")?;
    let mut hash = Sha256::new();
    let mut size: u64 = 0;
    let mut chunk = vec![0_u8; 64 * 1024];
    loop {
        let read = input
            .read(&mut chunk)
            .map_err(|_| Refusal::Unreadable.text())?;
        if read == 0 {
            break;
        }
        hash.update(&chunk[..read]);
        out.write_all(&chunk[..read])
            .map_err(|_| "the private staging copy could not be written")?;
        size += read as u64;
    }
    out.sync_all()
        .map_err(|_| "the private staging copy could not be written")?;
    Ok((size, format!("{:x}", hash.finalize())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> tempfile::TempDir {
        let directory = tempfile::tempdir().expect("directory");
        fs::create_dir_all(directory.path().join("reports")).expect("reports");
        fs::write(directory.path().join("reports/data.csv"), "a,b\n1,2\n").expect("csv");
        fs::create_dir_all(directory.path().join(".git")).expect("git");
        fs::write(directory.path().join(".git/config"), "x").expect("config");
        fs::write(directory.path().join("notes.txt"), "hello").expect("notes");
        fs::write(directory.path().join("manifest.json"), "{}").expect("manifest");
        directory
    }

    #[test]
    fn a_plain_relative_file_below_the_root_opens() {
        let root = tree();
        let (mut file, path) =
            open_workspace_file(root.path(), "reports/data.csv", false).expect("open");
        let mut text = String::new();
        file.read_to_string(&mut text).expect("read");
        assert_eq!(text, "a,b\n1,2\n");
        assert!(path.ends_with("data.csv"));
    }

    #[test]
    fn absolute_parent_git_and_odd_paths_are_refused() {
        let root = tree();
        let outside = root.path().join("notes.txt");
        let absolute = outside.to_string_lossy().into_owned();
        for bad in [
            absolute.as_str(),
            "/etc/passwd",
            "\\windows\\win.ini",
            "C:/Windows/win.ini",
            "C:\\Windows\\win.ini",
            "../notes.txt",
            "reports/../notes.txt",
            "./notes.txt",
            "reports//data.csv",
            "reports/",
            "",
            ".git/config",
            ".GIT/config",
            "reports/.git/config",
            "notes.txt:stream",
            "back\\slash.txt",
            "name.\u{7}txt",
            "trailing.",
            "trailing /x",
        ] {
            assert!(
                open_workspace_file(root.path(), bad, false).is_err(),
                "{bad:?} must be refused"
            );
        }
        // Not found, and a folder is not a file.
        assert!(open_workspace_file(root.path(), "missing.txt", false).is_err());
        assert!(open_workspace_file(root.path(), "reports", false).is_err());
    }

    #[test]
    fn the_copy_of_a_web_dialog_reserves_its_own_files() {
        let root = tree();
        for own in [
            "manifest.json",
            "messages.jsonl",
            "attachments/1/file-a.txt",
        ] {
            assert!(
                open_workspace_file(root.path(), own, true).is_err(),
                "{own}"
            );
        }
        // The same name in an ordinary workspace is an ordinary file.
        assert!(open_workspace_file(root.path(), "manifest.json", false).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_followed_at_any_step() {
        use std::os::unix::fs::symlink;

        let root = tree();
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        fs::write(elsewhere.path().join("secret.txt"), "secret").expect("secret");
        symlink(
            elsewhere.path().join("secret.txt"),
            root.path().join("link.txt"),
        )
        .expect("file link");
        symlink(elsewhere.path(), root.path().join("linked")).expect("dir link");
        assert!(open_workspace_file(root.path(), "link.txt", false).is_err());
        assert!(open_workspace_file(root.path(), "linked/secret.txt", false).is_err());
        symlink(
            root.path().join("notes.txt"),
            root.path().join("inside.txt"),
        )
        .expect("inside");
        assert!(
            open_workspace_file(root.path(), "inside.txt", false).is_err(),
            "even a link that stays inside the root"
        );
    }

    #[test]
    fn staging_measures_exact_bytes_and_refuses_what_the_policy_refuses() {
        let root = tree();
        let spool = tempfile::tempdir().expect("spool");
        let known = Known::for_test(root.path());
        let found = candidates(
            &known,
            &["reports/data.csv".into(), "notes.txt".into()],
            &[],
        )
        .expect("candidates");
        let staged = stage(found, spool.path(), None).expect("staged");
        assert_eq!(
            staged
                .iter()
                .map(|file| (file.name.as_str(), file.size, file.mime))
                .collect::<Vec<_>>(),
            [("data.csv", 8, "text/csv"), ("notes.txt", 5, "text/plain")]
        );
        assert_eq!(fs::read(&staged[1].path).expect("copy"), b"hello");
        // The plan limit refuses by the sizes, before copying.
        let again = candidates(&known, &["reports/data.csv".into()], &[]).expect("again");
        let other = tempfile::tempdir().expect("other");
        assert!(matches!(
            stage(again, other.path(), Some(7)),
            Err(SendError::TooLarge)
        ));
        assert_eq!(fs::read_dir(other.path()).expect("dir").count(), 0);
    }

    #[test]
    fn an_unsupported_or_empty_file_stops_before_anything_is_copied() {
        let root = tree();
        fs::write(root.path().join("tool.exe"), "MZ").expect("exe");
        fs::write(root.path().join("empty.txt"), "").expect("empty");
        fs::write(root.path().join("fake.png"), "not a png at all").expect("fake");
        fs::write(root.path().join("noext"), "x").expect("noext");
        let known = Known::for_test(root.path());
        for (name, reason) in [
            ("tool.exe", Refusal::Type),
            ("empty.txt", Refusal::Empty),
            ("fake.png", Refusal::Content),
            ("noext", Refusal::Name),
        ] {
            let spool = tempfile::tempdir().expect("spool");
            let found =
                candidates(&known, &["notes.txt".into(), name.into()], &[]).expect("candidates");
            match stage(found, spool.path(), None) {
                Err(SendError::File {
                    label,
                    reason: text,
                }) => {
                    assert_eq!(label, format!("--file {name}"));
                    assert_eq!(text, reason.text(), "{name}");
                }
                other => panic!("{name}: {other:?}"),
            }
        }
        // The type screen alone, with no byte read, already refuses these.
        let found = candidates(&known, &["tool.exe".into()], &[]).expect("candidates");
        assert!(screen(&found).is_err());
    }

    #[test]
    fn one_file_is_never_listed_twice() {
        let root = tree();
        let known = Known::for_test(root.path());
        assert!(matches!(
            candidates(&known, &["notes.txt".into(), "notes.txt".into()], &[]),
            Err(SendError::File { .. })
        ));
    }
}
