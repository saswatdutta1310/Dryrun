//! Safety bounds for diffing large or malformed files.

/// Resource bounds applied when parsing and diffing file contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffLimits {
    /// Maximum byte size of a single file for deep text, XLSX, or PDF parsing.
    pub max_file_bytes: usize,
    /// Maximum number of differing lines (after common prefix/suffix trimming) for LCS diffing.
    pub max_text_lines: usize,
    /// Maximum number of worksheets to inspect in an XLSX workbook.
    pub max_xlsx_sheets: usize,
    /// Maximum total cells to inspect across all sheets in an XLSX workbook.
    pub max_xlsx_cells: usize,
    /// Maximum number of pages to extract text from in a PDF document.
    pub max_pdf_pages: usize,
    /// Maximum number of PDF objects allowed before skipping text extraction.
    pub max_pdf_objects: usize,
}

impl Default for DiffLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 16 * 1024 * 1024,
            max_text_lines: 2_000,
            max_xlsx_sheets: 64,
            max_xlsx_cells: 100_000,
            max_pdf_pages: 500,
            max_pdf_objects: 100_000,
        }
    }
}
