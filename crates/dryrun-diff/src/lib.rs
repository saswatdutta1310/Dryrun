//! Pure byte-level diffing primitives returning structured data for any interface.

mod binary;
mod pdf;
mod text;
mod tree;
mod xlsx;

pub use binary::{
    BinaryFileInfo, BinaryKind, BinarySummary, detect_binary_kind, summarize_binary_change,
    summarize_binary_file,
};
pub use pdf::{PdfDiff, PdfSummary, PdfTextStatus, diff_pdf_bytes};
pub use text::{
    DiffLine, LineChangeKind, TextDiff, TextHunk, diff_text_bytes, diff_text_bytes_with_context,
    is_text_bytes,
};
pub use tree::{
    FileContentChange, FileInfo, FileKind, RenamedFile, TreeChange, TreeDiff, diff_trees,
};
pub use xlsx::{
    CellDiff, CellSnapshot, CellValue, SheetChangeKind, SheetDiff, XlsxDiff, diff_xlsx_bytes,
};
