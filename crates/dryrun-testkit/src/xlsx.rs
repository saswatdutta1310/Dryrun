//! Minimal deterministic multi-sheet XLSX generator with formula support.

use std::fmt::Write as _;

use crate::zip::build_zip;

pub(crate) struct SheetSpec<'a> {
    pub(crate) name: &'a str,
    pub(crate) rows: &'a [&'a [CellSpec<'a>]],
}

pub(crate) enum CellSpec<'a> {
    Text(&'a str),
    Number(f64),
    Formula { expr: &'a str, cached: f64 },
}

/// Generates a deterministic multi-sheet `.xlsx` archive.
pub(crate) fn render_xlsx(sheets: &[SheetSpec<'_>]) -> Vec<u8> {
    let content_types = render_content_types(sheets.len());
    let root_rels = render_root_rels();
    let workbook = render_workbook(sheets);
    let workbook_rels = render_workbook_rels(sheets.len());
    let styles = render_styles();

    let sheet_xmls: Vec<(String, String)> = sheets
        .iter()
        .enumerate()
        .map(|(idx, sheet)| {
            (
                format!("xl/worksheets/sheet{}.xml", idx + 1),
                render_sheet(sheet),
            )
        })
        .collect();

    let mut entries: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", workbook_rels.as_bytes()),
        ("xl/styles.xml", styles.as_bytes()),
    ];
    for (path, xml) in &sheet_xmls {
        entries.push((path.as_str(), xml.as_bytes()));
    }

    build_zip(&entries)
}

fn render_content_types(sheet_count: usize) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
    );
    for i in 1..=sheet_count {
        let _ = write!(
            xml,
            "<Override PartName=\"/xl/worksheets/sheet{i}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        );
    }
    xml.push_str("</Types>");
    xml
}

fn render_root_rels() -> &'static str {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
     <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
     <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\
     </Relationships>"
}

fn render_workbook(sheets: &[SheetSpec<'_>]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
         <sheets>",
    );
    for (idx, sheet) in sheets.iter().enumerate() {
        let id = idx + 1;
        let _ = write!(
            xml,
            "<sheet name=\"{}\" sheetId=\"{id}\" r:id=\"rId{id}\"/>",
            escape_xml(sheet.name)
        );
    }
    xml.push_str("</sheets></workbook>");
    xml
}

fn render_workbook_rels(sheet_count: usize) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for i in 1..=sheet_count {
        let _ = write!(
            xml,
            "<Relationship Id=\"rId{i}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{i}.xml\"/>"
        );
    }
    let styles_id = sheet_count + 1;
    let _ = write!(
        xml,
        "<Relationship Id=\"rId{styles_id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>"
    );
    xml.push_str("</Relationships>");
    xml
}

fn render_styles() -> &'static str {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
     <styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
     <fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>\
     <fills count=\"1\"><fill><patternFill patternType=\"none\"/></fill></fills>\
     <borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
     <cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
     <cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/></cellXfs>\
     </styleSheet>"
}

fn render_sheet(sheet: &SheetSpec<'_>) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
         <sheetData>",
    );
    for (row_idx, row) in sheet.rows.iter().enumerate() {
        let row_num = row_idx + 1;
        let _ = write!(xml, "<row r=\"{row_num}\">");
        for (col_idx, cell) in row.iter().enumerate() {
            let col_ref = col_name(col_idx);
            let cell_ref = format!("{col_ref}{row_num}");
            match cell {
                CellSpec::Text(text) => {
                    let _ = write!(
                        xml,
                        "<c r=\"{cell_ref}\" t=\"inlineStr\"><is><t>{}</t></is></c>",
                        escape_xml(text)
                    );
                }
                CellSpec::Number(val) => {
                    let _ = write!(xml, "<c r=\"{cell_ref}\" t=\"n\"><v>{val}</v></c>");
                }
                CellSpec::Formula { expr, cached } => {
                    let _ = write!(
                        xml,
                        "<c r=\"{cell_ref}\"><f>{}</f><v>{cached}</v></c>",
                        escape_xml(expr)
                    );
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

fn col_name(mut index: usize) -> String {
    let mut name = Vec::new();
    loop {
        let rem = (index % 26) as u8;
        name.push(b'A' + rem);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    name.reverse();
    String::from_utf8_lossy(&name).into_owned()
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}
