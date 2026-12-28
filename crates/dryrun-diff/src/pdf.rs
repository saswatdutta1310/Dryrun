//! Best-effort PDF text and page-count diffing via `lopdf`.

use lopdf::Document;

use crate::limits::DiffLimits;
use crate::text::{TextDiff, diff_text_bytes_with_limits};

/// Outcome of best-effort text extraction on a PDF document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfTextStatus {
    /// Text was extracted from the PDF content streams.
    Extracted,
    /// PDF parsed, but text could not be extracted or was empty.
    EmptyOrUnextractable { reason: String },
    /// PDF failed to parse.
    Failed { reason: String },
}

/// Summary of a single PDF file's page count and text extraction status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfSummary {
    /// Number of pages if the PDF parsed successfully.
    pub page_count: Option<usize>,
    /// Whether text was extracted or why it could not be extracted.
    pub text_status: PdfTextStatus,
}

/// Structured diff between two PDF byte slices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfDiff {
    /// Summary of the old PDF.
    pub old: PdfSummary,
    /// Summary of the new PDF.
    pub new: PdfSummary,
    /// Line diff of extracted text when both PDFs yielded extractable text.
    pub text_diff: Option<TextDiff>,
    /// `true` when raw bytes differ without a measurable page-count or extracted-text diff.
    pub bytes_differ_without_extracted_diff: bool,
}

impl PdfDiff {
    /// Returns `true` if page count changed, extracted text changed, extraction failed,
    /// or raw bytes differed.
    pub fn has_changes(&self) -> bool {
        self.old.page_count != self.new.page_count
            || self.text_diff.as_ref().is_some_and(|d| !d.is_empty())
            || self.bytes_differ_without_extracted_diff
            || !matches!(self.old.text_status, PdfTextStatus::Extracted)
            || !matches!(self.new.text_status, PdfTextStatus::Extracted)
    }
}

/// Compares two PDF byte slices by page count and best-effort extracted text.
///
/// Clearly reports when text cannot be extracted and never reports "no changes"
/// when `old != new`.
pub fn diff_pdf_bytes(old: &[u8], new: &[u8]) -> PdfDiff {
    diff_pdf_bytes_with_limits(old, new, &DiffLimits::default())
}

/// Compares two PDF byte slices by page count and best-effort extracted text,
/// bounded by `limits`.
pub fn diff_pdf_bytes_with_limits(old: &[u8], new: &[u8], limits: &DiffLimits) -> PdfDiff {
    if old == new {
        let (summary, _) = inspect_pdf(old, limits);
        return PdfDiff {
            old: summary.clone(),
            new: summary,
            text_diff: None,
            bytes_differ_without_extracted_diff: false,
        };
    }

    let (old_summary, old_text) = inspect_pdf(old, limits);
    let (new_summary, new_text) = inspect_pdf(new, limits);

    let text_diff = match (old_text.as_deref(), new_text.as_deref()) {
        (Some(o), Some(n)) => diff_text_bytes_with_limits(o.as_bytes(), n.as_bytes(), 3, limits),
        _ => None,
    };

    let bytes_differ_without_extracted_diff = old_summary.page_count == new_summary.page_count
        && text_diff.as_ref().is_none_or(TextDiff::is_empty);

    PdfDiff {
        old: old_summary,
        new: new_summary,
        text_diff,
        bytes_differ_without_extracted_diff,
    }
}

fn inspect_pdf(bytes: &[u8], limits: &DiffLimits) -> (PdfSummary, Option<String>) {
    if bytes.len() > limits.max_file_bytes {
        return (
            PdfSummary {
                page_count: None,
                text_status: PdfTextStatus::Failed {
                    reason: format!(
                        "PDF exceeds max_file_bytes limit ({} bytes)",
                        limits.max_file_bytes
                    ),
                },
            },
            None,
        );
    }

    let doc = match Document::load_mem(bytes) {
        Ok(doc) => doc,
        Err(err) => {
            return (
                PdfSummary {
                    page_count: None,
                    text_status: PdfTextStatus::Failed {
                        reason: format!("failed to parse PDF: {err}"),
                    },
                },
                None,
            );
        }
    };

    if doc.objects.len() > limits.max_pdf_objects {
        return (
            PdfSummary {
                page_count: None,
                text_status: PdfTextStatus::EmptyOrUnextractable {
                    reason: format!(
                        "skipped text extraction: object count {} exceeds limit {}",
                        doc.objects.len(),
                        limits.max_pdf_objects
                    ),
                },
            },
            None,
        );
    }

    let pages = doc.get_pages();
    let page_count = pages.len();
    if page_count > limits.max_pdf_pages {
        return (
            PdfSummary {
                page_count: Some(page_count),
                text_status: PdfTextStatus::EmptyOrUnextractable {
                    reason: format!(
                        "skipped text extraction: page count {page_count} exceeds limit {}",
                        limits.max_pdf_pages
                    ),
                },
            },
            None,
        );
    }

    let page_numbers: Vec<u32> = pages.keys().copied().collect();

    if page_numbers.is_empty() {
        return (
            PdfSummary {
                page_count: Some(0),
                text_status: PdfTextStatus::EmptyOrUnextractable {
                    reason: "PDF has 0 pages".to_owned(),
                },
            },
            None,
        );
    }

    match doc.extract_text(&page_numbers) {
        Ok(text) if text.trim().is_empty() => (
            PdfSummary {
                page_count: Some(page_count),
                text_status: PdfTextStatus::EmptyOrUnextractable {
                    reason: "no extractable text found (possibly scanned or image-only PDF)"
                        .to_owned(),
                },
            },
            None,
        ),
        Ok(text) => (
            PdfSummary {
                page_count: Some(page_count),
                text_status: PdfTextStatus::Extracted,
            },
            Some(text),
        ),
        Err(err) => (
            PdfSummary {
                page_count: Some(page_count),
                text_status: PdfTextStatus::EmptyOrUnextractable {
                    reason: format!("text extraction failed: {err}"),
                },
            },
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    fn build_pdf(pages: &[&str], extra_comment: Option<&str>) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n");
        if let Some(comment) = extra_comment {
            out.extend_from_slice(format!("% {comment}\n").as_bytes());
        }

        // Objects:
        // 1: Catalog
        // 2: Pages
        // 3: Font
        // For each page i (0..N):
        //   page_obj = 4 + i * 2
        //   content_obj = 5 + i * 2
        let mut offsets = Vec::new();

        offsets.push(out.len());
        out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

        let mut kids = String::new();
        for i in 0..pages.len() {
            let page_id = 4 + i * 2;
            let _ = write!(kids, "{page_id} 0 R ");
        }
        offsets.push(out.len());
        out.extend_from_slice(
            format!(
                "2 0 obj\n<< /Type /Pages /Kids [ {kids}] /Count {} >>\nendobj\n",
                pages.len()
            )
            .as_bytes(),
        );

        offsets.push(out.len());
        out.extend_from_slice(
            b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
        );

        for (i, text) in pages.iter().enumerate() {
            let page_id = 4 + i * 2;
            let content_id = 5 + i * 2;

            offsets.push(out.len());
            out.extend_from_slice(
                format!(
                    "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {content_id} 0 R /Resources << /Font << /F1 3 0 R >> >> >>\nendobj\n"
                )
                .as_bytes(),
            );

            let stream = if text.is_empty() {
                String::new()
            } else {
                format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET")
            };
            offsets.push(out.len());
            out.extend_from_slice(
                format!(
                    "{content_id} 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n",
                    stream.len()
                )
                .as_bytes(),
            );
        }

        let xref_offset = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n", offsets.len() + 1).as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for off in &offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                offsets.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn compares_pdf_text_and_page_counts() {
        let old = build_pdf(&["Hello Invoice"], None);
        let new = build_pdf(&["Updated Invoice", "Second Page"], None);

        let diff = diff_pdf_bytes(&old, &new);
        assert!(diff.has_changes());
        assert_eq!(diff.old.page_count, Some(1));
        assert_eq!(diff.new.page_count, Some(2));
        assert_eq!(diff.old.text_status, PdfTextStatus::Extracted);
        assert_eq!(diff.new.text_status, PdfTextStatus::Extracted);
        let Some(text_diff) = diff.text_diff else {
            panic!("expected extracted text diff");
        };
        assert!(!text_diff.is_empty());
    }

    #[test]
    fn reports_unextractable_text_and_still_flags_byte_changes() {
        let old = build_pdf(&[""], Some("scan-v1"));
        let new = build_pdf(&[""], Some("scan-v2"));

        let diff = diff_pdf_bytes(&old, &new);
        assert!(diff.has_changes());
        assert!(diff.bytes_differ_without_extracted_diff);
        assert!(matches!(
            diff.old.text_status,
            PdfTextStatus::EmptyOrUnextractable { .. }
        ));
        assert!(matches!(
            diff.new.text_status,
            PdfTextStatus::EmptyOrUnextractable { .. }
        ));
    }

    #[test]
    fn never_reports_no_changes_when_pdf_bytes_differ() {
        let old = build_pdf(&["Same Text"], Some("meta-a"));
        let new = build_pdf(&["Same Text"], Some("meta-b"));

        let diff = diff_pdf_bytes(&old, &new);
        assert!(diff.has_changes());
        assert!(diff.bytes_differ_without_extracted_diff);
    }

    #[test]
    fn bounds_oversized_and_malformed_pdf() {
        let old = build_pdf(&["Page 1", "Page 2", "Page 3"], None);
        let new = build_pdf(&["Page 1", "Page 2", "Page 3 Updated"], None);

        let tight_pages = DiffLimits {
            max_pdf_pages: 2,
            ..DiffLimits::default()
        };
        let bounded = diff_pdf_bytes_with_limits(&old, &new, &tight_pages);
        assert!(bounded.has_changes());
        assert_eq!(bounded.old.page_count, Some(3));
        assert!(matches!(
            bounded.old.text_status,
            PdfTextStatus::EmptyOrUnextractable { .. }
        ));

        let malformed = diff_pdf_bytes(b"%PDF-1.4\nbad-1", b"%PDF-1.4\nbad-2");
        assert!(malformed.has_changes());
        assert!(malformed.bytes_differ_without_extracted_diff);
        assert!(matches!(
            malformed.old.text_status,
            PdfTextStatus::Failed { .. }
        ));
    }
}
