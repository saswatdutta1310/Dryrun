//! Pure byte-level diffing primitives returning structured data for any interface.

mod binary;
mod text;
mod tree;

pub use binary::{
    BinaryFileInfo, BinaryKind, BinarySummary, detect_binary_kind, summarize_binary_change,
    summarize_binary_file,
};
pub use text::{
    DiffLine, LineChangeKind, TextDiff, TextHunk, diff_text_bytes, diff_text_bytes_with_context,
    is_text_bytes,
};
pub use tree::{
    FileContentChange, FileInfo, FileKind, RenamedFile, TreeChange, TreeDiff, diff_trees,
};
