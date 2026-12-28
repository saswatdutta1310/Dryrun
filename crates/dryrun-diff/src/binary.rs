//! Binary file type detection and size/type change summaries.

use std::fmt;

use crate::text::is_text_bytes;

/// Detected format of a binary byte slice based on magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryKind {
    /// PDF document (`%PDF-`).
    Pdf,
    /// OpenXML spreadsheet (`.xlsx` ZIP container).
    Xlsx,
    /// Generic ZIP archive (`PK\x03\x04` / `PK\x05\x06`).
    Zip,
    /// PNG image.
    Png,
    /// JPEG image.
    Jpeg,
    /// GIF image.
    Gif,
    /// WebP image.
    Webp,
    /// SQLite 3 database.
    Sqlite,
    /// ELF executable or shared object.
    Elf,
    /// WebAssembly module.
    Wasm,
    /// Unrecognized binary format.
    Unknown,
}

impl BinaryKind {
    /// Returns a stable lowercase identifier for rendering in any interface.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Xlsx => "xlsx",
            Self::Zip => "zip",
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Gif => "gif",
            Self::Webp => "webp",
            Self::Sqlite => "sqlite",
            Self::Elf => "elf",
            Self::Wasm => "wasm",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for BinaryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Size and detected format of a binary file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinaryFileInfo {
    /// Detected binary format.
    pub kind: BinaryKind,
    /// File length in bytes.
    pub size: usize,
}

/// Structured summary of a change involving binary content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinarySummary {
    /// Metadata of the old version.
    pub old: BinaryFileInfo,
    /// Metadata of the new version.
    pub new: BinaryFileInfo,
    /// Signed byte-size delta (`new.size - old.size`).
    pub size_delta: i64,
}

/// Detects the binary format of `bytes` from its header/structure.
pub fn detect_binary_kind(bytes: &[u8]) -> BinaryKind {
    if bytes.starts_with(b"%PDF-") {
        BinaryKind::Pdf
    } else if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        if contains_subslice(bytes, b"xl/workbook.xml") {
            BinaryKind::Xlsx
        } else {
            BinaryKind::Zip
        }
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        BinaryKind::Png
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        BinaryKind::Jpeg
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        BinaryKind::Gif
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        BinaryKind::Webp
    } else if bytes.starts_with(b"SQLite format 3\0") {
        BinaryKind::Sqlite
    } else if bytes.starts_with(b"\x7FELF") {
        BinaryKind::Elf
    } else if bytes.starts_with(b"\0asm") {
        BinaryKind::Wasm
    } else {
        BinaryKind::Unknown
    }
}

/// Returns [`BinaryFileInfo`] for `bytes`.
pub fn summarize_binary_file(bytes: &[u8]) -> BinaryFileInfo {
    BinaryFileInfo {
        kind: detect_binary_kind(bytes),
        size: bytes.len(),
    }
}

/// Summarizes a binary modification between `old` and `new`.
///
/// Returns `None` if both `old` and `new` are valid UTF-8 text.
pub fn summarize_binary_change(old: &[u8], new: &[u8]) -> Option<BinarySummary> {
    if is_text_bytes(old) && is_text_bytes(new) {
        return None;
    }

    let old_info = summarize_binary_file(old);
    let new_info = summarize_binary_file(new);
    let delta = (new_info.size as i128) - (old_info.size as i128);
    let size_delta = i64::try_from(delta).unwrap_or(if delta.is_negative() {
        i64::MIN
    } else {
        i64::MAX
    });

    Some(BinarySummary {
        old: old_info,
        new: new_info,
        size_delta,
    })
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_binary_formats() {
        assert_eq!(detect_binary_kind(b"%PDF-1.4\n..."), BinaryKind::Pdf);
        assert_eq!(
            detect_binary_kind(b"PK\x03\x04...xl/workbook.xml..."),
            BinaryKind::Xlsx
        );
        assert_eq!(detect_binary_kind(b"PK\x03\x04plainzip"), BinaryKind::Zip);
        assert_eq!(
            detect_binary_kind(b"\x89PNG\r\n\x1a\nrest"),
            BinaryKind::Png
        );
        assert_eq!(detect_binary_kind(b"\xFF\xD8\xFF\xE0"), BinaryKind::Jpeg);
        assert_eq!(detect_binary_kind(b"GIF89a..."), BinaryKind::Gif);
        assert_eq!(
            detect_binary_kind(b"RIFF\x24\x00\x00\x00WEBP"),
            BinaryKind::Webp
        );
        assert_eq!(
            detect_binary_kind(b"SQLite format 3\0..."),
            BinaryKind::Sqlite
        );
        assert_eq!(detect_binary_kind(b"\x7FELF\x02\x01"), BinaryKind::Elf);
        assert_eq!(
            detect_binary_kind(b"\0asm\x01\x00\x00\x00"),
            BinaryKind::Wasm
        );
        assert_eq!(detect_binary_kind(&[0x01, 0x02, 0x03]), BinaryKind::Unknown);
    }

    #[test]
    fn summarizes_binary_change_size_and_type() {
        let old = b"%PDF-1.4\nold-body";
        let new = b"%PDF-1.4\nupdated-longer-body";

        let Some(summary) = summarize_binary_change(old, new) else {
            panic!("expected binary summary");
        };

        assert_eq!(
            summary,
            BinarySummary {
                old: BinaryFileInfo {
                    kind: BinaryKind::Pdf,
                    size: 17,
                },
                new: BinaryFileInfo {
                    kind: BinaryKind::Pdf,
                    size: 28,
                },
                size_delta: 11,
            }
        );
    }

    #[test]
    fn returns_none_when_both_sides_are_text() {
        assert!(summarize_binary_change(b"hello", b"world").is_none());
    }
}
