//! Structured diffing for XLSX spreadsheet values and formulas via `calamine`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;

use calamine::{Data, Reader, Xlsx, open_workbook_from_rs};

use crate::limits::DiffLimits;

/// Normalized cell value extracted from a spreadsheet.
#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    Empty,
    Int(i64),
    Float(f64),
    Text(String),
    Bool(bool),
    DateTime(String),
    Error(String),
}

impl CellValue {
    fn from_calamine(data: &Data) -> Self {
        match data {
            Data::Empty => Self::Empty,
            Data::Int(v) => Self::Int(*v),
            Data::Float(v) => Self::Float(*v),
            Data::String(s) => Self::Text(s.clone()),
            Data::Bool(b) => Self::Bool(*b),
            Data::DateTime(dt) => Self::DateTime(dt.to_string()),
            Data::DateTimeIso(s) | Data::DurationIso(s) => Self::DateTime(s.clone()),
            Data::Error(err) => Self::Error(err.to_string()),
        }
    }
}

/// Snapshot of a single cell's cached/literal value and optional formula.
#[derive(Debug, Clone, PartialEq)]
pub struct CellSnapshot {
    /// Cell value (`Empty` if only a formula is present with no cached value).
    pub value: CellValue,
    /// Formula expression without a leading `=`, if present.
    pub formula: Option<String>,
}

/// Difference at a single cell coordinate within a sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct CellDiff {
    /// 0-based row index.
    pub row: u32,
    /// 0-based column index.
    pub col: u32,
    /// A1-style cell address (for example `"B2"`).
    pub address: String,
    /// Old cell state, or `None` if the cell was newly populated.
    pub old: Option<CellSnapshot>,
    /// New cell state, or `None` if the cell was cleared.
    pub new: Option<CellSnapshot>,
}

/// Classification of a sheet-level change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetChangeKind {
    Added,
    Removed,
    Modified,
}

/// Structured diff for a single worksheet.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetDiff {
    /// Worksheet name.
    pub name: String,
    /// Whether the sheet was added, removed, or modified.
    pub kind: SheetChangeKind,
    /// Ordered list of changed cells within this sheet.
    pub cell_diffs: Vec<CellDiff>,
}

/// Structured diff between two XLSX workbooks.
#[derive(Debug, Clone, PartialEq)]
pub struct XlsxDiff {
    /// Changed sheets in deterministic name order.
    pub sheets: Vec<SheetDiff>,
    /// `true` when raw bytes differ even though parsed sheet cells/formulas are identical
    /// (for example styling, metadata, or ZIP packaging changes).
    pub bytes_differ_without_parsed_diff: bool,
    /// Non-fatal parse error message if either workbook could not be parsed.
    pub error: Option<String>,
}

impl XlsxDiff {
    /// Returns `true` if any sheet/cell changed, bytes differed, or parsing failed.
    pub fn has_changes(&self) -> bool {
        !self.sheets.is_empty() || self.bytes_differ_without_parsed_diff || self.error.is_some()
    }
}

type SheetCells = BTreeMap<(u32, u32), CellSnapshot>;
type WorkbookData = BTreeMap<String, SheetCells>;

/// Compares two `.xlsx` byte slices, reporting changed sheets, cell values, and formulas.
///
/// Never reports "no changes" when `old != new`.
pub fn diff_xlsx_bytes(old: &[u8], new: &[u8]) -> XlsxDiff {
    diff_xlsx_bytes_with_limits(old, new, &DiffLimits::default())
}

/// Compares two `.xlsx` byte slices with explicit [`DiffLimits`].
///
/// Never reports "no changes" when `old != new`.
pub fn diff_xlsx_bytes_with_limits(old: &[u8], new: &[u8], limits: &DiffLimits) -> XlsxDiff {
    if old == new {
        return XlsxDiff {
            sheets: Vec::new(),
            bytes_differ_without_parsed_diff: false,
            error: None,
        };
    }

    if old.len() > limits.max_file_bytes || new.len() > limits.max_file_bytes {
        return XlsxDiff {
            sheets: Vec::new(),
            bytes_differ_without_parsed_diff: true,
            error: Some(format!(
                "xlsx exceeds max_file_bytes limit ({} bytes)",
                limits.max_file_bytes
            )),
        };
    }

    let old_wb = match read_workbook(old, limits) {
        Ok(wb) => wb,
        Err(err) => {
            return XlsxDiff {
                sheets: Vec::new(),
                bytes_differ_without_parsed_diff: true,
                error: Some(format!("failed to parse old xlsx: {err}")),
            };
        }
    };

    let new_wb = match read_workbook(new, limits) {
        Ok(wb) => wb,
        Err(err) => {
            return XlsxDiff {
                sheets: Vec::new(),
                bytes_differ_without_parsed_diff: true,
                error: Some(format!("failed to parse new xlsx: {err}")),
            };
        }
    };

    let mut all_names = BTreeSet::new();
    all_names.extend(old_wb.keys().cloned());
    all_names.extend(new_wb.keys().cloned());

    let mut sheets = Vec::new();
    for name in all_names {
        match (old_wb.get(&name), new_wb.get(&name)) {
            (None, Some(new_cells)) => {
                let cell_diffs = new_cells
                    .iter()
                    .map(|(&(row, col), snap)| CellDiff {
                        row,
                        col,
                        address: format_a1(row, col),
                        old: None,
                        new: Some(snap.clone()),
                    })
                    .collect();
                sheets.push(SheetDiff {
                    name,
                    kind: SheetChangeKind::Added,
                    cell_diffs,
                });
            }
            (Some(old_cells), None) => {
                let cell_diffs = old_cells
                    .iter()
                    .map(|(&(row, col), snap)| CellDiff {
                        row,
                        col,
                        address: format_a1(row, col),
                        old: Some(snap.clone()),
                        new: None,
                    })
                    .collect();
                sheets.push(SheetDiff {
                    name,
                    kind: SheetChangeKind::Removed,
                    cell_diffs,
                });
            }
            (Some(old_cells), Some(new_cells)) => {
                let cell_diffs = diff_sheet_cells(old_cells, new_cells);
                if !cell_diffs.is_empty() {
                    sheets.push(SheetDiff {
                        name,
                        kind: SheetChangeKind::Modified,
                        cell_diffs,
                    });
                }
            }
            (None, None) => {}
        }
    }

    let bytes_differ_without_parsed_diff = sheets.is_empty();
    XlsxDiff {
        sheets,
        bytes_differ_without_parsed_diff,
        error: None,
    }
}

fn read_workbook(bytes: &[u8], limits: &DiffLimits) -> Result<WorkbookData, String> {
    let mut wb: Xlsx<Cursor<&[u8]>> = open_workbook_from_rs(Cursor::new(bytes))
        .map_err(|e: calamine::XlsxError| e.to_string())?;
    let sheet_names = wb.sheet_names();
    if sheet_names.len() > limits.max_xlsx_sheets {
        return Err(format!(
            "worksheet count {} exceeds limit {}",
            sheet_names.len(),
            limits.max_xlsx_sheets
        ));
    }

    let mut out = WorkbookData::new();
    let mut total_cells = 0usize;

    for name in sheet_names {
        let mut cells = SheetCells::new();
        let value_range = wb.worksheet_range(&name).map_err(|e| e.to_string())?;
        if let Some((start_row, start_col)) = value_range.start() {
            for (r_off, row) in value_range.rows().enumerate() {
                for (c_off, cell) in row.iter().enumerate() {
                    let val = CellValue::from_calamine(cell);
                    if val != CellValue::Empty {
                        total_cells += 1;
                        if total_cells > limits.max_xlsx_cells {
                            return Err(format!(
                                "cell count exceeds limit {}",
                                limits.max_xlsx_cells
                            ));
                        }
                        let coord = (start_row + r_off as u32, start_col + c_off as u32);
                        cells.insert(
                            coord,
                            CellSnapshot {
                                value: val,
                                formula: None,
                            },
                        );
                    }
                }
            }
        }

        if let Ok(formula_range) = wb.worksheet_formula(&name)
            && let Some((start_row, start_col)) = formula_range.start()
        {
            for (r_off, row) in formula_range.rows().enumerate() {
                for (c_off, formula) in row.iter().enumerate() {
                    if !formula.is_empty() {
                        let coord = (start_row + r_off as u32, start_col + c_off as u32);
                        let normalized = formula.strip_prefix('=').unwrap_or(formula).to_owned();
                        if !cells.contains_key(&coord) {
                            total_cells += 1;
                            if total_cells > limits.max_xlsx_cells {
                                return Err(format!(
                                    "cell count exceeds limit {}",
                                    limits.max_xlsx_cells
                                ));
                            }
                        }
                        cells
                            .entry(coord)
                            .and_modify(|snap| snap.formula = Some(normalized.clone()))
                            .or_insert(CellSnapshot {
                                value: CellValue::Empty,
                                formula: Some(normalized),
                            });
                    }
                }
            }
        }

        out.insert(name, cells);
    }

    Ok(out)
}

fn diff_sheet_cells(old_cells: &SheetCells, new_cells: &SheetCells) -> Vec<CellDiff> {
    let mut coords = BTreeSet::new();
    coords.extend(old_cells.keys().copied());
    coords.extend(new_cells.keys().copied());

    let mut diffs = Vec::new();
    for (row, col) in coords {
        let old_snap = old_cells.get(&(row, col));
        let new_snap = new_cells.get(&(row, col));
        if old_snap != new_snap {
            diffs.push(CellDiff {
                row,
                col,
                address: format_a1(row, col),
                old: old_snap.cloned(),
                new: new_snap.cloned(),
            });
        }
    }
    diffs
}

fn format_a1(row: u32, col: u32) -> String {
    let mut idx = col;
    let mut letters = Vec::new();
    loop {
        let rem = (idx % 26) as u8;
        letters.push(b'A' + rem);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    letters.reverse();
    let col_str = String::from_utf8_lossy(&letters);
    format!("{col_str}{}", row + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_stored_zip(entries: &[(&str, &[u8])], comment: &[u8]) -> Vec<u8> {
        let mut archive = Vec::new();
        let mut central_dir = Vec::new();
        for &(name, data) in entries {
            let local_offset = archive.len() as u32;
            let mut crc = 0xFFFF_FFFFu32;
            for &b in data {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            crc = !crc;
            let size = data.len() as u32;
            let nb = name.as_bytes();
            let nl = nb.len() as u16;
            archive.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
            archive.extend_from_slice(&20u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0x6000u16.to_le_bytes());
            archive.extend_from_slice(&0x5A2Fu16.to_le_bytes());
            archive.extend_from_slice(&crc.to_le_bytes());
            archive.extend_from_slice(&size.to_le_bytes());
            archive.extend_from_slice(&size.to_le_bytes());
            archive.extend_from_slice(&nl.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(nb);
            archive.extend_from_slice(data);

            central_dir.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            central_dir.extend_from_slice(&20u16.to_le_bytes());
            central_dir.extend_from_slice(&20u16.to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes());
            central_dir.extend_from_slice(&0x6000u16.to_le_bytes());
            central_dir.extend_from_slice(&0x5A2Fu16.to_le_bytes());
            central_dir.extend_from_slice(&crc.to_le_bytes());
            central_dir.extend_from_slice(&size.to_le_bytes());
            central_dir.extend_from_slice(&size.to_le_bytes());
            central_dir.extend_from_slice(&nl.to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes());
            central_dir.extend_from_slice(&0u32.to_le_bytes());
            central_dir.extend_from_slice(&local_offset.to_le_bytes());
            central_dir.extend_from_slice(nb);
        }
        let cd_offset = archive.len() as u32;
        let cd_size = central_dir.len() as u32;
        let count = entries.len() as u16;
        archive.extend_from_slice(&central_dir);
        archive.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&count.to_le_bytes());
        archive.extend_from_slice(&count.to_le_bytes());
        archive.extend_from_slice(&cd_size.to_le_bytes());
        archive.extend_from_slice(&cd_offset.to_le_bytes());
        archive.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        archive.extend_from_slice(comment);
        archive
    }

    fn build_test_xlsx(sheets: &[(&str, &str)], extra_comment: Option<&str>) -> Vec<u8> {
        let mut ct = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
             <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
             <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
             <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>",
        );
        for i in 1..=sheets.len() {
            ct.push_str(&format!(
                "<Override PartName=\"/xl/worksheets/sheet{i}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
            ));
        }
        ct.push_str("</Types>");

        let root_rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\
             </Relationships>";

        let mut wb = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
             xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>",
        );
        let mut rels = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
        );
        for (i, (name, _)) in sheets.iter().enumerate() {
            let id = i + 1;
            wb.push_str(&format!(
                "<sheet name=\"{name}\" sheetId=\"{id}\" r:id=\"rId{id}\"/>"
            ));
            rels.push_str(&format!(
                "<Relationship Id=\"rId{id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{id}.xml\"/>"
            ));
        }
        wb.push_str("</sheets></workbook>");
        rels.push_str("</Relationships>");

        let sheet_paths: Vec<(String, &[u8])> = sheets
            .iter()
            .enumerate()
            .map(|(i, (_, xml))| (format!("xl/worksheets/sheet{}.xml", i + 1), xml.as_bytes()))
            .collect();

        let mut entries: Vec<(&str, &[u8])> = vec![
            ("[Content_Types].xml", ct.as_bytes()),
            ("_rels/.rels", root_rels.as_bytes()),
            ("xl/workbook.xml", wb.as_bytes()),
            ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ];
        for (path, xml) in &sheet_paths {
            entries.push((path.as_str(), xml));
        }

        build_stored_zip(&entries, extra_comment.unwrap_or("").as_bytes())
    }

    #[test]
    fn detects_changed_cells_formulas_and_sheets() {
        let old_sheet1 = "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>\
            <row r=\"1\"><c r=\"A1\" t=\"n\"><v>10</v></c><c r=\"B1\"><f>A1*2</f><v>20</v></c></row>\
            </sheetData></worksheet>";
        let new_sheet1 = "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>\
            <row r=\"1\"><c r=\"A1\" t=\"n\"><v>15</v></c><c r=\"B1\"><f>A1*3</f><v>45</v></c></row>\
            </sheetData></worksheet>";
        let added_sheet2 = "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>\
            <row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>New</t></is></c></row>\
            </sheetData></worksheet>";

        let old_bytes = build_test_xlsx(&[("Summary", old_sheet1)], None);
        let new_bytes = build_test_xlsx(&[("Summary", new_sheet1), ("Notes", added_sheet2)], None);

        let diff = diff_xlsx_bytes(&old_bytes, &new_bytes);
        assert!(diff.has_changes());
        assert!(!diff.bytes_differ_without_parsed_diff);
        assert_eq!(diff.sheets.len(), 2);

        assert_eq!(diff.sheets[0].name, "Notes");
        assert_eq!(diff.sheets[0].kind, SheetChangeKind::Added);
        assert_eq!(diff.sheets[0].cell_diffs[0].address, "A1");

        assert_eq!(diff.sheets[1].name, "Summary");
        assert_eq!(diff.sheets[1].kind, SheetChangeKind::Modified);
        assert_eq!(diff.sheets[1].cell_diffs.len(), 2);
        assert_eq!(diff.sheets[1].cell_diffs[0].address, "A1");
        assert_eq!(diff.sheets[1].cell_diffs[1].address, "B1");
        assert_eq!(
            diff.sheets[1].cell_diffs[1]
                .new
                .as_ref()
                .and_then(|c| c.formula.as_deref()),
            Some("A1*3")
        );
    }

    #[test]
    fn never_reports_no_changes_when_bytes_differ() {
        let sheet = "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>\
            <row r=\"1\"><c r=\"A1\" t=\"n\"><v>42</v></c></row>\
            </sheetData></worksheet>";
        let old_bytes = build_test_xlsx(&[("Sheet1", sheet)], Some("v1"));
        let new_bytes = build_test_xlsx(&[("Sheet1", sheet)], Some("v2"));

        assert_ne!(old_bytes, new_bytes);
        let diff = diff_xlsx_bytes(&old_bytes, &new_bytes);
        assert!(diff.has_changes());
        assert!(diff.bytes_differ_without_parsed_diff);
        assert!(diff.sheets.is_empty());
    }

    #[test]
    fn bounds_oversized_and_malformed_xlsx() {
        let sheet = "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>\
            <row r=\"1\"><c r=\"A1\" t=\"n\"><v>1</v></c><c r=\"B1\" t=\"n\"><v>2</v></c></row>\
            </sheetData></worksheet>";
        let a = build_test_xlsx(&[("Sheet1", sheet)], Some("a"));
        let b = build_test_xlsx(&[("Sheet1", sheet)], Some("b"));

        let tight = DiffLimits {
            max_xlsx_cells: 1,
            ..DiffLimits::default()
        };
        let cell_limited = diff_xlsx_bytes_with_limits(&a, &b, &tight);
        assert!(cell_limited.has_changes());
        assert!(cell_limited.error.is_some());

        let malformed = diff_xlsx_bytes(b"PK\x03\x04corrupt-zip", b"PK\x03\x04corrupt-zip-2");
        assert!(malformed.has_changes());
        assert!(malformed.bytes_differ_without_parsed_diff);
        assert!(malformed.error.is_some());
    }
}
