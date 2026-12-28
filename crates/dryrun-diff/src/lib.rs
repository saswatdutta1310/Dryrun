//! Pure byte-level diffing primitives returning structured data for any interface.

mod binary;
mod limits;
mod pdf;
mod risk;
mod secrets;
mod summary;
mod text;
mod tree;
mod xlsx;

pub use binary::{
    BinaryFileInfo, BinaryKind, BinarySummary, detect_binary_kind, summarize_binary_change,
    summarize_binary_file,
};
pub use limits::DiffLimits;
pub use pdf::{PdfDiff, PdfSummary, PdfTextStatus, diff_pdf_bytes, diff_pdf_bytes_with_limits};
pub use risk::{
    RiskFlag, RiskKind, RiskThresholds, detect_risk_flags, detect_risk_flags_with_thresholds,
};
pub use secrets::detect_secrets_in_bytes;
pub use summary::{DiffSummary, FileSummaryLine, summarize_tree_diff};
pub use text::{
    DiffLine, LineChangeKind, TextDiff, TextHunk, diff_text_bytes, diff_text_bytes_with_context,
    diff_text_bytes_with_limits, is_text_bytes,
};
pub use tree::{
    FileContentChange, FileInfo, FileKind, RenamedFile, TreeChange, TreeDiff, diff_trees,
    diff_trees_with_limits,
};
pub use xlsx::{
    CellDiff, CellSnapshot, CellValue, SheetChangeKind, SheetDiff, XlsxDiff, diff_xlsx_bytes,
    diff_xlsx_bytes_with_limits,
};
