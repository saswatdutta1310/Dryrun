//! Pure byte-level diffing primitives returning structured data for any interface.

mod text;

pub use text::{
    DiffLine, LineChangeKind, TextDiff, TextHunk, diff_text_bytes, diff_text_bytes_with_context,
    is_text_bytes,
};
