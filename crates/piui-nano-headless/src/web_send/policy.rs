//! Which files Nano Web takes with an imported dialog, checked here so that an
//! unsupported file is refused **before** any server call.
//!
//! It mirrors the server's own rule (`NanoDesktopContextImport.CheckPolicy`
//! over `HermesChatAttachmentPolicy`): the media type comes from the stored
//! name's extension, never from the bytes or from the person; images must be
//! one of the formats the runtime's append route takes (PNG, JPEG, WebP, GIF;
//! not BMP) and match their signature; a document must match the signature or
//! UTF-8 rule of its format; an empty file, a name without an extension or a
//! name the server cannot store as it is are refused. The server repeats every
//! check, so a mismatch here can only be stricter or equal, never looser.

use std::fs::File;
use std::io::Read as _;

use piui_runtime::web_dialog_export::server_name;

/// Why one file cannot go to Nano Web. Fixed text; no content and no path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The name has no extension or cannot be stored as it is.
    Name,
    /// The extension is not a type Nano Web takes with a dialog.
    Type,
    /// The file has no bytes.
    Empty,
    /// The bytes do not match the type its name claims.
    Content,
    /// The file could not be read.
    Unreadable,
}

impl Refusal {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Name => "its name has no extension or cannot be stored by Nano Web as it is",
            Self::Type => "Nano Web does not accept this file type with a dialog",
            Self::Empty => "it is empty",
            Self::Content => "its bytes do not match the type its name claims",
            Self::Unreadable => "it could not be read",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    Pdf,
    Ole,
    Zip,
    Text,
    IsoMedia,
    Matroska,
    RiffAvi,
    RiffWave,
    Ogg,
    Mp3,
    Aac,
    Flac,
    Asf,
    MpegProgram,
    Flv,
    Amr,
    Aiff,
    Image(&'static str),
}

impl Check {
    fn media(self) -> bool {
        matches!(
            self,
            Self::IsoMedia
                | Self::Matroska
                | Self::RiffAvi
                | Self::RiffWave
                | Self::Ogg
                | Self::Mp3
                | Self::Aac
                | Self::Flac
                | Self::Asf
                | Self::MpegProgram
                | Self::Flv
                | Self::Amr
                | Self::Aiff
        )
    }
}

const MEDIA: [Check; 13] = [
    Check::IsoMedia,
    Check::Matroska,
    Check::RiffAvi,
    Check::RiffWave,
    Check::Ogg,
    Check::Mp3,
    Check::Aac,
    Check::Flac,
    Check::Asf,
    Check::MpegProgram,
    Check::Flv,
    Check::Amr,
    Check::Aiff,
];

/// The server's table (`HermesChatAttachmentPolicy.BuildDocuments` and the
/// runtime's image list), keyed by the lowercase extension with its dot.
fn table(extension: &str) -> Option<(&'static str, Check)> {
    Some(match extension {
        ".png" => ("image/png", Check::Image("image/png")),
        ".jpg" | ".jpeg" => ("image/jpeg", Check::Image("image/jpeg")),
        ".webp" => ("image/webp", Check::Image("image/webp")),
        ".gif" => ("image/gif", Check::Image("image/gif")),
        ".pdf" => ("application/pdf", Check::Pdf),
        ".doc" => ("application/msword", Check::Ole),
        ".xls" => ("application/vnd.ms-excel", Check::Ole),
        ".ppt" => ("application/vnd.ms-powerpoint", Check::Ole),
        ".docx" => (
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            Check::Zip,
        ),
        ".xlsx" => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Check::Zip,
        ),
        ".pptx" => (
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            Check::Zip,
        ),
        ".odt" => ("application/vnd.oasis.opendocument.text", Check::Zip),
        ".ods" => ("application/vnd.oasis.opendocument.spreadsheet", Check::Zip),
        ".odp" => (
            "application/vnd.oasis.opendocument.presentation",
            Check::Zip,
        ),
        ".zip" => ("application/zip", Check::Zip),
        ".md" | ".markdown" => ("text/markdown", Check::Text),
        ".csv" => ("text/csv", Check::Text),
        ".tsv" => ("text/tab-separated-values", Check::Text),
        ".json" => ("application/json", Check::Text),
        ".jsonl" => ("application/jsonl", Check::Text),
        ".xml" => ("application/xml", Check::Text),
        ".svg" => ("text/plain", Check::Text),
        ".yaml" | ".yml" => ("application/yaml", Check::Text),
        ".html" | ".htm" => ("text/html", Check::Text),
        ".rtf" => ("application/rtf", Check::Text),
        ".ipynb" => ("application/x-ipynb+json", Check::Text),
        ".mp4" => ("video/mp4", Check::IsoMedia),
        ".m4v" => ("video/x-m4v", Check::IsoMedia),
        ".mov" => ("video/quicktime", Check::IsoMedia),
        ".3gp" => ("video/3gpp", Check::IsoMedia),
        ".webm" => ("video/webm", Check::Matroska),
        ".mkv" => ("video/x-matroska", Check::Matroska),
        ".avi" => ("video/x-msvideo", Check::RiffAvi),
        ".wmv" => ("video/x-ms-wmv", Check::Asf),
        ".flv" => ("video/x-flv", Check::Flv),
        ".mpg" | ".mpeg" => ("video/mpeg", Check::MpegProgram),
        ".ogv" => ("video/ogg", Check::Ogg),
        ".mp3" => ("audio/mpeg", Check::Mp3),
        ".m4a" => ("audio/mp4", Check::IsoMedia),
        ".aac" => ("audio/aac", Check::Aac),
        ".wav" => ("audio/wav", Check::RiffWave),
        ".ogg" | ".oga" => ("audio/ogg", Check::Ogg),
        ".opus" => ("audio/opus", Check::Ogg),
        ".flac" => ("audio/flac", Check::Flac),
        ".wma" => ("audio/x-ms-wma", Check::Asf),
        ".amr" => ("audio/amr", Check::Amr),
        ".aif" | ".aiff" => ("audio/aiff", Check::Aiff),
        ".mka" => ("audio/x-matroska", Check::Matroska),
        ".txt" | ".toml" | ".ini" | ".cfg" | ".conf" | ".env" | ".log" | ".css" | ".tex"
        | ".srt" | ".vtt" | ".sql" | ".py" | ".js" | ".mjs" | ".ts" | ".tsx" | ".jsx" | ".cs"
        | ".java" | ".kt" | ".go" | ".rs" | ".rb" | ".php" | ".c" | ".h" | ".cpp" | ".hpp"
        | ".swift" | ".sh" | ".ps1" | ".bat" => ("text/plain", Check::Text),
        _ => return None,
    })
}

/// What the name alone settles, before a byte is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Kind {
    pub(crate) mime: &'static str,
    check: Check,
}

/// The type of a file from its display name, or the reason it is refused.
/// Reads nothing.
pub(crate) fn kind_of(name: &str) -> Result<Kind, Refusal> {
    let stored = server_name(name).ok_or(Refusal::Name)?;
    // `Path.GetExtension`: from the last dot, which `server_name` guarantees
    // is not the first character.
    let extension = stored
        .rfind('.')
        .map(|at| stored[at..].to_ascii_lowercase())
        .ok_or(Refusal::Name)?;
    // Only ASCII extensions are in the table, so a lowercase of the ASCII
    // part is the server's own `ToLowerInvariant` for every key.
    let (mime, check) = table(&extension).ok_or(Refusal::Type)?;
    Ok(Kind { mime, check })
}

/// The first bytes are enough for every signature; text is checked whole.
const HEAD: usize = 16;

fn starts(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes.starts_with(prefix)
}

fn at(bytes: &[u8], from: usize, expected: &[u8]) -> bool {
    bytes.get(from..from + expected.len()) == Some(expected)
}

fn signature(check: Check, head: &[u8]) -> bool {
    match check {
        Check::Pdf => starts(head, b"%PDF"),
        Check::Ole => starts(head, &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]),
        Check::Zip => starts(head, b"PK\x03\x04"),
        Check::IsoMedia => ["ftyp", "moov", "mdat", "free", "wide", "skip", "uuid"]
            .iter()
            .any(|word| at(head, 4, word.as_bytes())),
        Check::Matroska => starts(head, &[0x1A, 0x45, 0xDF, 0xA3]),
        Check::RiffAvi => starts(head, b"RIFF") && at(head, 8, b"AVI "),
        Check::RiffWave => starts(head, b"RIFF") && at(head, 8, b"WAVE"),
        Check::Ogg => starts(head, b"OggS"),
        Check::Mp3 => {
            starts(head, b"ID3") || (head.len() >= 2 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0)
        }
        Check::Aac => {
            starts(head, b"ID3") || (head.len() >= 2 && head[0] == 0xFF && head[1] & 0xF6 == 0xF0)
        }
        Check::Flac => starts(head, b"fLaC") || starts(head, b"ID3"),
        Check::Asf => starts(head, &[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11]),
        Check::MpegProgram => {
            starts(head, &[0x00, 0x00, 0x01, 0xBA]) || starts(head, &[0x00, 0x00, 0x01, 0xB3])
        }
        Check::Flv => starts(head, b"FLV"),
        Check::Amr => starts(head, b"#!AMR"),
        Check::Aiff => starts(head, b"FORM") && (at(head, 8, b"AIFF") || at(head, 8, b"AIFC")),
        Check::Image(mime) => image_type(head) == Some(mime),
        Check::Text => true,
    }
}

/// The picture format by its first bytes (`TryDetectImage`).
fn image_type(head: &[u8]) -> Option<&'static str> {
    if starts(head, &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if starts(head, &[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if head.len() >= 12 && starts(head, b"RIFF") && at(head, 8, b"WEBP") {
        Some("image/webp")
    } else if starts(head, b"GIF87a") || starts(head, b"GIF89a") {
        Some("image/gif")
    } else if starts(head, b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

/// Reads `file` from its start once and checks its bytes against `kind`.
/// Audio and video accept any media signature, as the server does: phones put
/// ADTS AAC, AMR or MP3 under `.m4a`.
pub(crate) fn check_content(kind: Kind, file: &mut File) -> Result<u64, Refusal> {
    use std::io::{Seek as _, SeekFrom};

    file.seek(SeekFrom::Start(0))
        .map_err(|_| Refusal::Unreadable)?;
    let mut head = [0_u8; HEAD];
    let mut filled = 0;
    let mut total: u64 = 0;
    let mut text = Utf8Stream::default();
    let mut chunk = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut chunk).map_err(|_| Refusal::Unreadable)?;
        if read == 0 {
            break;
        }
        if filled < HEAD {
            let take = (HEAD - filled).min(read);
            head[filled..filled + take].copy_from_slice(&chunk[..take]);
            filled += take;
        }
        total += read as u64;
        if kind.check == Check::Text && !text.push(&chunk[..read]) {
            return Err(Refusal::Content);
        }
    }
    if total == 0 {
        return Err(Refusal::Empty);
    }
    let head = &head[..filled];
    let matches = if kind.check == Check::Text {
        text.finish()
    } else if kind.check.media() {
        MEDIA.iter().any(|check| signature(*check, head))
    } else {
        signature(kind.check, head)
    };
    if matches {
        Ok(total)
    } else {
        Err(Refusal::Content)
    }
}

/// Incremental "valid UTF-8 without NUL" (`IsUtf8Text`).
#[derive(Default)]
struct Utf8Stream {
    carry: Vec<u8>,
}

impl Utf8Stream {
    fn push(&mut self, bytes: &[u8]) -> bool {
        if bytes.contains(&0) {
            return false;
        }
        self.carry.extend_from_slice(bytes);
        match std::str::from_utf8(&self.carry) {
            Ok(_) => self.carry.clear(),
            Err(error) if error.error_len().is_none() => {
                // Only an incomplete character at the end: keep it.
                let valid = error.valid_up_to();
                self.carry.drain(..valid);
            }
            Err(_) => return false,
        }
        true
    }

    fn finish(&self) -> bool {
        self.carry.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn file(bytes: &[u8]) -> File {
        let mut file = tempfile::tempfile().expect("file");
        file.write_all(bytes).expect("write");
        file
    }

    #[test]
    fn the_type_comes_from_the_name_alone() {
        assert_eq!(kind_of("data.CSV").expect("csv").mime, "text/csv");
        assert_eq!(kind_of("Photo.JPG").expect("jpg").mime, "image/jpeg");
        assert_eq!(kind_of("a b.xlsx").expect("xlsx").mime.len() > 20, true);
        assert_eq!(kind_of("notes: x?.txt").expect("safe").mime, "text/plain");
    }

    #[test]
    fn unsupported_names_are_refused_without_reading_anything() {
        assert_eq!(kind_of("Makefile"), Err(Refusal::Name));
        assert_eq!(kind_of(".env"), Err(Refusal::Name));
        assert_eq!(kind_of("archive.tar.gz"), Err(Refusal::Type));
        assert_eq!(kind_of("tool.exe"), Err(Refusal::Type));
        // BMP is an image extension the runtime's append route does not take.
        assert_eq!(kind_of("old.bmp"), Err(Refusal::Type));
        assert_eq!(kind_of("page.php5"), Err(Refusal::Type));
    }

    #[test]
    fn content_must_match_the_type_its_name_claims() {
        let png = kind_of("a.png").expect("png");
        let mut real = file(b"\x89PNG\r\n\x1a\n rest");
        assert_eq!(check_content(png, &mut real), Ok(13));
        let mut jpeg_in_png = file(b"\xFF\xD8\xFF\xE0 data");
        assert_eq!(check_content(png, &mut jpeg_in_png), Err(Refusal::Content));
        let mut bmp_in_png = file(b"BM 1234567890");
        assert_eq!(check_content(png, &mut bmp_in_png), Err(Refusal::Content));
        let pdf = kind_of("a.pdf").expect("pdf");
        assert_eq!(check_content(pdf, &mut file(b"%PDF-1.7")), Ok(8));
        assert_eq!(
            check_content(pdf, &mut file(b"just text")),
            Err(Refusal::Content)
        );
        let zip = kind_of("a.docx").expect("docx");
        assert_eq!(check_content(zip, &mut file(b"PK\x03\x04..")), Ok(6));
        // Any media signature serves any audio or video extension.
        let m4a = kind_of("voice.m4a").expect("m4a");
        assert_eq!(check_content(m4a, &mut file(b"#!AMR\n....")), Ok(10));
        assert_eq!(
            check_content(m4a, &mut file(b"plain words")),
            Err(Refusal::Content)
        );
    }

    #[test]
    fn text_is_whole_utf8_without_nul() {
        let text = kind_of("a.txt").expect("txt");
        assert_eq!(check_content(text, &mut file("héllo ✓".as_bytes())), Ok(10));
        assert_eq!(
            check_content(text, &mut file(b"bad \xFF byte")),
            Err(Refusal::Content)
        );
        assert_eq!(
            check_content(text, &mut file(b"nul\0inside")),
            Err(Refusal::Content)
        );
        // A character cut at the end of the file is not valid text.
        assert_eq!(
            check_content(text, &mut file(&"✓".as_bytes()[..2])),
            Err(Refusal::Content)
        );
        // A character split across two reads of the stream is.
        let mut stream = Utf8Stream::default();
        assert!(stream.push(&"✓".as_bytes()[..1]) && stream.push(&"✓".as_bytes()[1..]));
        assert!(stream.finish());
        assert_eq!(check_content(text, &mut file(b"")), Err(Refusal::Empty));
    }
}
