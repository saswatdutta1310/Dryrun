//! Minimal deterministic PDF 1.4 generator for test fixtures.

use std::fmt::Write as _;

/// Generates a minimal, valid, deterministic single-page PDF 1.4 document
/// containing the provided title and body lines.
pub(crate) fn render_pdf(title: &str, lines: &[&str]) -> Vec<u8> {
    let mut content = String::new();
    let _ = writeln!(content, "BT");
    let _ = writeln!(content, "/F1 14 Tf");
    let _ = writeln!(content, "72 740 Td");
    let _ = writeln!(content, "({}) Tj", escape_pdf_string(title));
    let _ = writeln!(content, "/F1 11 Tf");
    let _ = writeln!(content, "0 -24 Td");
    let _ = writeln!(content, "15 TL");
    for line in lines {
        let _ = writeln!(content, "({}) Tj T*", escape_pdf_string(line));
    }
    let _ = write!(content, "ET");

    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");

    let mut offsets = Vec::with_capacity(5);

    offsets.push(out.len());
    out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    offsets.push(out.len());
    out.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");

    offsets.push(out.len());
    out.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n",
    );

    offsets.push(out.len());
    out.extend_from_slice(format!("4 0 obj\n<< /Length {} >>\nstream\n", content.len()).as_bytes());
    out.extend_from_slice(content.as_bytes());
    out.extend_from_slice(b"\nendstream\nendobj\n");

    offsets.push(out.len());
    out.extend_from_slice(
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    );

    let xref_offset = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", offsets.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }

    out.extend_from_slice(
        format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n").as_bytes(),
    );

    out
}

fn escape_pdf_string(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '(' => escaped.push_str("\\("),
            ')' => escaped.push_str("\\)"),
            // Keep PDF Type1 WinAnsi-safe ASCII for deterministic rendering.
            c if c.is_ascii() => escaped.push(c),
            _ => escaped.push('?'),
        }
    }
    escaped
}
