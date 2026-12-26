//! Reading spreadsheets (`.xlsx`, `.xlsm`) and PDFs for the agent, without putting whole files into the conversation.
//!
//! A file is turned once into a [`Document`]: units (sheets or pages) made of numbered lines of plain text, kept in
//! `<agent home>/doc_cache/<sha256 of the file>.json`, so a changed file is read again and an unchanged one never is.
//! The tools built on it (`doc_outline`, `doc_read`, `doc_search`) hand the model a map, a slice or a few hits, always
//! with the sheet, row or page they come from. Nothing here writes outside the cache and nothing deletes.
//!
//! Spreadsheet values are what the file stores: a formula shows its stored result (or `=formula` when there is none),
//! dates are converted from the serial number to ISO text when the cell's number format is a date format, other
//! numbers are exactly as stored. PDFs give the text layer only: a scanned page has none and is reported as such.

use crate::error::{err, CmdResult};
use crate::model::ErrorCode;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::Path;

pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_ENTRY_BYTES: u64 = 200 * 1024 * 1024;
const MAX_CELLS: usize = 1_000_000;
const MAX_SHEETS: usize = 200;
const MAX_PDF_PAGES: usize = 2000;
const CELL_CLIP: usize = 300;
/// A cache entry larger than this is not written (the file is simply read again next time).
const MAX_CACHE_BYTES: usize = 30 * 1024 * 1024;
const CACHE_VERSION: u32 = 1;

pub const OUTLINE_CHARS: usize = 8_000;
pub const READ_CHARS: usize = 20_000;
pub const READ_MAX_LINES: usize = 300;
pub const READ_MAX_PAGES: usize = 5;
pub const SEARCH_DEFAULT_HITS: usize = 20;
pub const SEARCH_MAX_HITS: usize = 50;
const HIT_CLIP: usize = 240;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Kind {
    Xlsx,
    Pdf,
}

/// One sheet or page. `lines` are `(number, text)`: the spreadsheet row number, or the line number within the page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Unit {
    pub name: String,
    pub hidden: bool,
    pub lines: Vec<(u32, String)>,
    /// Spreadsheets: the column letters of the first and last rendered column (every row is rendered from the first).
    pub first_col: u32,
    pub last_col: u32,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Document {
    pub version: u32,
    pub kind: Kind,
    pub units: Vec<Unit>,
    pub warnings: Vec<String>,
}

fn limit(msg: impl Into<String>) -> crate::model::CommandError {
    err(ErrorCode::ELimit, msg)
}

fn parse_err(msg: impl Into<String>) -> crate::model::CommandError {
    err(ErrorCode::EParse, msg)
}

// ------------------------------------------------------------------ loading and cache

pub fn kind_of(path: &Path) -> CmdResult<Kind> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "xlsx" | "xlsm" => Ok(Kind::Xlsx),
        "pdf" => Ok(Kind::Pdf),
        "xls" => Err(parse_err("old .xls files are not supported; save the workbook as .xlsx first")),
        _ => Err(parse_err("only .xlsx, .xlsm and .pdf files can be read with the doc tools; use read_file for text files")),
    }
}

/// The file's content as a [`Document`], from the cache when the same bytes were read before. Blocking: call it from
/// a blocking thread.
pub fn load(path: &Path, agent_home: &Path) -> CmdResult<Document> {
    let kind = kind_of(path)?;
    let meta = std::fs::metadata(path).map_err(|e| crate::model::CommandError::io("read file", &e))?;
    if !meta.is_file() {
        return Err(parse_err("not a regular file"));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(limit(format!("the file is {} MiB; the limit is {} MiB", meta.len() / 1024 / 1024, MAX_FILE_BYTES / 1024 / 1024)));
    }
    let bytes = std::fs::read(path).map_err(|e| crate::model::CommandError::io("read file", &e))?;
    let magic_ok = match kind {
        Kind::Xlsx => bytes.starts_with(b"PK"),
        Kind::Pdf => bytes.windows(5).take(1024).any(|w| w == b"%PDF-"),
    };
    if !magic_ok {
        return Err(parse_err("the content does not match the file extension (not a real .xlsx or .pdf)"));
    }
    let hash = crate::util::sha256_hex(&bytes);
    let cache = agent_home.join("doc_cache").join(format!("{hash}.json"));
    if let Ok(text) = std::fs::read(&cache) {
        if let Ok(d) = serde_json::from_slice::<Document>(&text) {
            if d.version == CACHE_VERSION && d.kind == kind {
                return Ok(d);
            }
        }
    }
    let doc = match kind {
        Kind::Xlsx => parse_xlsx(&bytes)?,
        Kind::Pdf => parse_pdf(&bytes)?,
    };
    if let Ok(json) = serde_json::to_vec(&doc) {
        if json.len() <= MAX_CACHE_BYTES && std::fs::create_dir_all(cache.parent().unwrap_or(agent_home)).is_ok() {
            let _ = crate::fs_guard::atomic_write(&cache, &json);
        }
    }
    Ok(doc)
}

// ------------------------------------------------------------------ xlsx

fn read_entry(ar: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> CmdResult<Option<Vec<u8>>> {
    let Ok(f) = ar.by_name(name) else { return Ok(None) };
    let mut buf = Vec::new();
    f.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut buf).map_err(|e| parse_err(format!("cannot unpack '{name}': {e}")))?;
    if buf.len() as u64 > MAX_ENTRY_BYTES {
        return Err(limit(format!("'{name}' is larger than {} MiB unpacked", MAX_ENTRY_BYTES / 1024 / 1024)));
    }
    Ok(Some(buf))
}

fn attr(e: &BytesStart, name: &str) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.local_name().into_inner() == name).and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
}

fn local(e: &BytesStart) -> String {
    e.local_name().into_inner().to_string()
}

/// The text of a general reference (`&amp;`, `&#x41;`) inside an element, if it is one the XML spec predefines or a
/// character reference.
fn ref_text(r: &quick_xml::events::BytesRef) -> Option<String> {
    if r.is_char_ref() {
        return r.resolve_char_ref().ok().flatten().map(|c| c.to_string());
    }
    quick_xml::escape::resolve_predefined_entity(&r).map(|s| s.to_string())
}

fn shared_strings(xml: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rd = Reader::from_reader(xml);
    let (mut cur, mut in_t, mut in_rph) = (String::new(), false, false);
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) => match local(&e).as_str() {
                "si" => cur.clear(),
                "rPh" => in_rph = true,
                "t" => in_t = true,
                _ => {}
            },
            Ok(Event::Empty(e)) if local(&e) == "si" => out.push(String::new()),
            Ok(Event::End(e)) => match e.local_name().into_inner() {
                "si" => out.push(std::mem::take(&mut cur)),
                "rPh" => in_rph = false,
                "t" => in_t = false,
                _ => {}
            },
            Ok(Event::Text(t)) if in_t && !in_rph => cur.push_str(&t.xml10_content()),
            Ok(Event::CData(t)) if in_t && !in_rph => cur.push_str(&t),
            Ok(Event::GeneralRef(r)) if in_t && !in_rph => cur.push_str(&ref_text(&r).unwrap_or_default()),
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// Number format ids of the cell formats (`cellXfs`, in order) and which of them are date formats.
fn date_styles(xml: &[u8]) -> Vec<bool> {
    let mut custom: HashMap<u32, String> = HashMap::new();
    let mut xfs: Vec<u32> = Vec::new();
    let mut in_xfs = false;
    let mut rd = Reader::from_reader(xml);
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match local(&e).as_str() {
                "numFmt" => {
                    if let (Some(id), Some(code)) = (attr(&e, "numFmtId").and_then(|v| v.parse().ok()), attr(&e, "formatCode")) {
                        custom.insert(id, code);
                    }
                }
                "cellXfs" => in_xfs = true,
                "xf" if in_xfs => xfs.push(attr(&e, "numFmtId").and_then(|v| v.parse().ok()).unwrap_or(0)),
                _ => {}
            },
            Ok(Event::End(e)) if e.local_name().into_inner() == "cellXfs" => in_xfs = false,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    xfs.iter().map(|id| is_date_format(*id, custom.get(id).map(|s| s.as_str()))).collect()
}

fn is_date_format(id: u32, code: Option<&str>) -> bool {
    match code {
        None => matches!(id, 14..=22 | 27..=36 | 45..=47 | 50..=58),
        Some(c) => {
            // Without quoted text, bracketed parts (colours, conditions, locale) and escaped characters.
            let mut plain = String::new();
            let (mut quoted, mut bracket, mut esc) = (false, false, false);
            for ch in c.chars() {
                if esc {
                    esc = false;
                } else if ch == '\\' || ch == '_' || ch == '*' {
                    esc = true;
                } else if ch == '"' {
                    quoted = !quoted;
                } else if quoted {
                } else if ch == '[' {
                    bracket = true;
                } else if ch == ']' {
                    bracket = false;
                } else if !bracket {
                    plain.push(ch.to_ascii_lowercase());
                }
            }
            plain.contains(['y', 'd', 'h', 's']) || (plain.contains('m') && !plain.contains(['0', '#']))
        }
    }
}

/// Excel serial number to text: a date, a date and time, or a time of day.
fn serial_to_text(serial: f64, date1904: bool) -> Option<String> {
    if !serial.is_finite() || serial < 0.0 || serial > 2_958_465.0 {
        return None;
    }
    let days = serial.floor() as i64;
    let secs = ((serial - serial.floor()) * 86_400.0).round() as i64;
    let (days, secs) = if secs >= 86_400 { (days + 1, 0) } else { (days, secs) };
    let time = format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60);
    if days == 0 && !date1904 {
        return Some(time);
    }
    let base = if date1904 {
        chrono::NaiveDate::from_ymd_opt(1904, 1, 1)?
    } else if days < 61 {
        chrono::NaiveDate::from_ymd_opt(1899, 12, 31)?
    } else {
        chrono::NaiveDate::from_ymd_opt(1899, 12, 30)?
    };
    let offset = if !date1904 && days < 61 { days - 1 } else { days };
    let d = base.checked_add_days(chrono::Days::new(offset.max(0) as u64))?;
    Some(if secs == 0 { d.format("%Y-%m-%d").to_string() } else { format!("{} {time}", d.format("%Y-%m-%d")) })
}

/// `B12` -> (column index from 1, row).
fn cell_ref(r: &str) -> Option<(u32, u32)> {
    let letters: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits = &r[letters.len()..];
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let col = letters.to_ascii_uppercase().bytes().fold(0u32, |a, b| a * 26 + (b - b'A') as u32 + 1);
    Some((col, digits.parse().ok()?))
}

pub fn col_letters(mut n: u32) -> String {
    let mut s = Vec::new();
    while n > 0 {
        n -= 1;
        s.push(b'A' + (n % 26) as u8);
        n /= 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn clean_cell(s: &str) -> String {
    let one: String = s.replace("\r\n", " ⏎ ").replace(['\n', '\r'], " ⏎ ").replace('\t', " ").replace('|', "¦");
    let t = one.trim();
    if t.chars().count() > CELL_CLIP {
        format!("{}…", t.chars().take(CELL_CLIP).collect::<String>())
    } else {
        t.to_string()
    }
}

struct SheetData {
    rows: Vec<(u32, Vec<(u32, String)>)>,
    truncated: bool,
}

fn parse_sheet(xml: &[u8], shared: &[String], dates: &[bool], date1904: bool, cells_left: &mut usize) -> SheetData {
    let mut rows: Vec<(u32, Vec<(u32, String)>)> = Vec::new();
    let mut truncated = false;
    let mut rd = Reader::from_reader(xml);
    let mut row_no = 0u32;
    let mut cells: Vec<(u32, String)> = Vec::new();
    // Current cell.
    let (mut col, mut ty, mut style) = (0u32, String::new(), 0usize);
    let (mut v, mut f, mut is) = (String::new(), String::new(), String::new());
    let (mut in_c, mut in_v, mut in_f, mut in_is_t, mut in_rph) = (false, false, false, false, false);
    let mut next_col = 1u32;
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let empty = false;
                let _ = empty;
                match local(&e).as_str() {
                    "row" => {
                        row_no = attr(&e, "r").and_then(|r| r.parse().ok()).unwrap_or(row_no + 1);
                        cells.clear();
                        next_col = 1;
                    }
                    "c" => {
                        in_c = true;
                        let r = attr(&e, "r").and_then(|r| cell_ref(&r));
                        col = r.map(|x| x.0).unwrap_or(next_col);
                        next_col = col + 1;
                        ty = attr(&e, "t").unwrap_or_default();
                        style = attr(&e, "s").and_then(|s| s.parse().ok()).unwrap_or(0);
                        v.clear();
                        f.clear();
                        is.clear();
                    }
                    "v" if in_c => in_v = true,
                    "f" if in_c => in_f = true,
                    "t" if in_c => in_is_t = true,
                    "rPh" if in_c => in_rph = true,
                    _ => {}
                }
            }
            Ok(Event::End(e)) => match e.local_name().into_inner() {
                "v" => in_v = false,
                "f" => in_f = false,
                "t" => in_is_t = false,
                "rPh" => in_rph = false,
                "c" => {
                    in_c = false;
                    let value = cell_value(&ty, &v, &f, &is, style, shared, dates, date1904);
                    if !value.is_empty() {
                        if *cells_left == 0 {
                            truncated = true;
                        } else {
                            *cells_left -= 1;
                            cells.push((col, clean_cell(&value)));
                        }
                    }
                }
                "row" => {
                    if !cells.is_empty() {
                        rows.push((row_no, std::mem::take(&mut cells)));
                    }
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_c => {
                let s = t.xml10_content();
                if in_v {
                    v.push_str(&s);
                } else if in_f {
                    f.push_str(&s);
                } else if in_is_t && !in_rph {
                    is.push_str(&s);
                }
            }
            Ok(Event::GeneralRef(r)) if in_c => {
                let s = ref_text(&r).unwrap_or_default();
                if in_v {
                    v.push_str(&s);
                } else if in_f {
                    f.push_str(&s);
                } else if in_is_t && !in_rph {
                    is.push_str(&s);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    SheetData { rows, truncated }
}

#[allow(clippy::too_many_arguments)]
fn cell_value(ty: &str, v: &str, f: &str, is: &str, style: usize, shared: &[String], dates: &[bool], date1904: bool) -> String {
    let v = v.trim();
    match ty {
        "s" => v.parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or_default(),
        "inlineStr" => is.to_string(),
        "str" => v.to_string(),
        "b" => if v == "1" { "TRUE".into() } else { "FALSE".into() },
        "e" | "d" => v.to_string(),
        _ => {
            if v.is_empty() {
                return if f.trim().is_empty() { String::new() } else { format!("={}", f.trim()) };
            }
            if dates.get(style).copied().unwrap_or(false) {
                if let Some(t) = v.parse::<f64>().ok().and_then(|n| serial_to_text(n, date1904)) {
                    return t;
                }
            }
            v.to_string()
        }
    }
}

fn parse_xlsx(bytes: &[u8]) -> CmdResult<Document> {
    let mut ar = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| parse_err(format!("not a readable .xlsx (zip): {e}")))?;
    let workbook = read_entry(&mut ar, "xl/workbook.xml")?.ok_or_else(|| parse_err("not a spreadsheet: xl/workbook.xml is missing"))?;
    let rels = read_entry(&mut ar, "xl/_rels/workbook.xml.rels")?.unwrap_or_default();
    let shared = read_entry(&mut ar, "xl/sharedStrings.xml")?.map(|x| shared_strings(&x)).unwrap_or_default();
    let dates = read_entry(&mut ar, "xl/styles.xml")?.map(|x| date_styles(&x)).unwrap_or_default();

    // relationship id -> target
    let mut targets: HashMap<String, String> = HashMap::new();
    let mut rd = Reader::from_reader(rels.as_slice());
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if local(&e) == "Relationship" => {
                if let (Some(id), Some(t)) = (attr(&e, "Id"), attr(&e, "Target")) {
                    targets.insert(id, t);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    // sheets of the workbook, in order
    let mut sheets: Vec<(String, String, bool)> = Vec::new();
    let mut date1904 = false;
    let mut rd = Reader::from_reader(workbook.as_slice());
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match local(&e).as_str() {
                "sheet" => {
                    let name = attr(&e, "name").unwrap_or_default();
                    let rid = attr(&e, "id").unwrap_or_default();
                    let hidden = attr(&e, "state").is_some_and(|s| s != "visible");
                    sheets.push((name, rid, hidden));
                }
                "workbookPr" => date1904 = attr(&e, "date1904").is_some_and(|v| v == "1" || v == "true"),
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    if sheets.len() > MAX_SHEETS {
        return Err(limit(format!("the workbook has {} sheets; the limit is {MAX_SHEETS}", sheets.len())));
    }
    let mut doc = Document { version: CACHE_VERSION, kind: Kind::Xlsx, units: Vec::new(), warnings: Vec::new() };
    if date1904 {
        doc.warnings.push("the workbook uses the 1904 date system; date cells were converted with it".into());
    }
    let mut cells_left = MAX_CELLS;
    for (name, rid, hidden) in sheets {
        let Some(target) = targets.get(&rid) else {
            doc.warnings.push(format!("sheet '{name}' has no part in the file and was skipped"));
            continue;
        };
        let path = match target.strip_prefix('/') {
            Some(abs) => abs.to_string(),
            None => format!("xl/{target}"),
        };
        let Some(xml) = read_entry(&mut ar, &path)? else {
            doc.warnings.push(format!("sheet '{name}' (a chart or another kind of sheet) has no cells and was skipped"));
            continue;
        };
        let data = parse_sheet(&xml, &shared, &dates, date1904, &mut cells_left);
        let first = data.rows.iter().flat_map(|(_, c)| c.iter().map(|x| x.0)).min().unwrap_or(1);
        let last = data.rows.iter().flat_map(|(_, c)| c.iter().map(|x| x.0)).max().unwrap_or(1);
        let lines = data
            .rows
            .iter()
            .map(|(r, cells)| {
                let mut row = vec![String::new(); (last - first + 1) as usize];
                for (c, text) in cells {
                    row[(c - first) as usize] = text.clone();
                }
                (*r, format!("R{r} | {}", row.join(" | ")))
            })
            .collect();
        let note = data.truncated.then(|| format!("cut at {MAX_CELLS} cells for the whole workbook; the rest of this sheet is missing"));
        if note.is_some() {
            doc.warnings.push(format!("sheet '{name}' was cut: the workbook has more than {MAX_CELLS} non-empty cells"));
        }
        doc.units.push(Unit { name, hidden, lines, first_col: first, last_col: last, note });
    }
    if doc.units.is_empty() {
        doc.warnings.push("the workbook has no sheet with cells".into());
    }
    Ok(doc)
}

// ------------------------------------------------------------------ pdf

fn parse_pdf(bytes: &[u8]) -> CmdResult<Document> {
    let owned = bytes.to_vec();
    // A hostile or broken file must not take the app down: a panic inside the parser becomes an error.
    std::panic::catch_unwind(move || parse_pdf_inner(&owned)).unwrap_or_else(|_| Err(parse_err("the PDF could not be read (the parser failed on it)")))
}

const WRAP_CHARS: usize = 160;

/// Cuts `line` into pieces of about `width` characters, at spaces when there is one.
fn wrap(line: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in line.split(' ') {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > width {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
        while cur.chars().count() > width * 2 {
            let head: String = cur.chars().take(width).collect();
            cur = cur.chars().skip(width).collect();
            out.push(head);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_pdf_inner(bytes: &[u8]) -> CmdResult<Document> {
    let pdf = lopdf::Document::load_mem(bytes).map_err(|e| parse_err(format!("the PDF could not be read: {e}")))?;
    if pdf.is_encrypted() {
        return Err(parse_err("the PDF is encrypted; remove the password first"));
    }
    let pages = pdf.get_pages();
    let mut doc = Document { version: CACHE_VERSION, kind: Kind::Pdf, units: Vec::new(), warnings: Vec::new() };
    if pages.len() > MAX_PDF_PAGES {
        doc.warnings.push(format!("the PDF has {} pages; only the first {MAX_PDF_PAGES} were read", pages.len()));
    }
    for (no, _) in pages.iter().take(MAX_PDF_PAGES) {
        let (text, note) = match pdf.extract_text(&[*no]) {
            Ok(t) => (t, None),
            Err(e) => (String::new(), Some(format!("the text of this page could not be extracted ({e})"))),
        };
        // The extractor only breaks lines at `T*` and at the end of a text object, so a page can come out as one long
        // line: cut those at spaces so that a hit and a slice stay short.
        let lines: Vec<(u32, String)> = text
            .lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| !l.is_empty())
            .flat_map(|l| wrap(&l, WRAP_CHARS))
            .enumerate()
            .map(|(i, l)| (i as u32 + 1, l))
            .collect();
        let note = note.or_else(|| lines.is_empty().then(|| "no text on this page (a scan or an image? it needs OCR)".to_string()));
        doc.units.push(Unit { name: no.to_string(), hidden: false, lines, first_col: 0, last_col: 0, note });
    }
    Ok(doc)
}

// ------------------------------------------------------------------ what the tools show

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s.to_string() }
}

fn cap_text(mut s: String, max: usize) -> String {
    if s.chars().count() > max {
        s = s.chars().take(max).collect();
        s.push_str("\n...[cut]");
    }
    s
}

/// The map of a file: its sheets (size, columns, header row) or its pages (first line, empty pages).
pub fn outline(doc: &Document, shown: &str) -> String {
    let mut out = String::new();
    match doc.kind {
        Kind::Xlsx => {
            out.push_str(&format!("{shown}: spreadsheet, {} sheet(s)\n", doc.units.len()));
            for (i, u) in doc.units.iter().enumerate() {
                let (first, last) = (u.lines.first().map(|l| l.0), u.lines.last().map(|l| l.0));
                out.push_str(&format!(
                    "\n{}. \"{}\"{}: {} non-empty rows{}, columns {}..{}\n",
                    i + 1,
                    u.name,
                    if u.hidden { " (hidden)" } else { "" },
                    u.lines.len(),
                    match (first, last) {
                        (Some(a), Some(b)) => format!(" (rows {a}..{b})"),
                        _ => String::new(),
                    },
                    col_letters(u.first_col.max(1)),
                    col_letters(u.last_col.max(1))
                ));
                if let Some((_, l)) = u.lines.first() {
                    out.push_str(&format!("   first row: {}\n", clip(l, 400)));
                }
                if let Some(n) = &u.note {
                    out.push_str(&format!("   note: {n}\n"));
                }
            }
            out.push_str("\nEach line is `R<row> | <column values from the first column>`; use doc_read with the sheet name and a row range, or doc_search to find values.\n");
        }
        Kind::Pdf => {
            let empty = doc.units.iter().filter(|u| u.lines.is_empty()).count();
            out.push_str(&format!("{shown}: PDF, {} page(s), {} without text\n\n", doc.units.len(), empty));
            for u in doc.units.iter().take(150) {
                match u.lines.first() {
                    Some((_, l)) => out.push_str(&format!("p.{}: {} lines; {}\n", u.name, u.lines.len(), clip(l, 90))),
                    None => out.push_str(&format!("p.{}: no text\n", u.name)),
                }
            }
            if doc.units.len() > 150 {
                out.push_str(&format!("... {} more pages\n", doc.units.len() - 150));
            }
            out.push_str("\nUse doc_read with a page or a page range, or doc_search to find where something is.\n");
        }
    }
    for w in &doc.warnings {
        out.push_str(&format!("warning: {w}\n"));
    }
    cap_text(out, OUTLINE_CHARS)
}

fn find_unit<'a>(doc: &'a Document, unit: Option<&str>) -> CmdResult<&'a Unit> {
    let names = || doc.units.iter().map(|u| format!("\"{}\"", u.name)).collect::<Vec<_>>().join(", ");
    match unit.map(str::trim).filter(|u| !u.is_empty()) {
        None if doc.units.len() == 1 => Ok(&doc.units[0]),
        None => Err(parse_err(format!("name the sheet with `unit`: {}", names()))),
        Some(u) => doc
            .units
            .iter()
            .find(|x| x.name == u)
            .or_else(|| doc.units.iter().find(|x| x.name.eq_ignore_ascii_case(u)))
            .or_else(|| u.parse::<usize>().ok().and_then(|i| i.checked_sub(1)).and_then(|i| doc.units.get(i)))
            .ok_or_else(|| err(ErrorCode::ENotFound, format!("no sheet '{u}'; sheets: {}", names()))),
    }
}

/// A slice. Spreadsheet: rows `from..=to` of one sheet (the sheet's first row is repeated as `header:` when it is not
/// in the slice). PDF: `unit` is a page or a range `3-5`.
pub fn read(doc: &Document, unit: Option<&str>, from: Option<u32>, to: Option<u32>) -> CmdResult<String> {
    let mut out = String::new();
    match doc.kind {
        Kind::Xlsx => {
            let u = find_unit(doc, unit)?;
            let lo = from.unwrap_or(0);
            let hi = to.unwrap_or(u32::MAX);
            if lo > hi {
                return Err(parse_err("from must not be after to"));
            }
            out.push_str(&format!(
                "# sheet \"{}\"{} — values start at column {} (rows are `R<row> | A | B | ...` from there)\n",
                u.name,
                if u.hidden { " (hidden)" } else { "" },
                col_letters(u.first_col.max(1))
            ));
            let in_range: Vec<&(u32, String)> = u.lines.iter().filter(|(r, _)| *r >= lo && *r <= hi).collect();
            if let (Some(first), Some(h)) = (in_range.first(), u.lines.first()) {
                if first.0 != h.0 {
                    out.push_str(&format!("header: {}\n", h.1));
                }
            }
            let mut shown = 0usize;
            for (r, l) in &in_range {
                if shown >= READ_MAX_LINES || out.chars().count() + l.chars().count() > READ_CHARS {
                    out.push_str(&format!("...[more rows: continue with from={r}]\n"));
                    return Ok(out);
                }
                out.push_str(l);
                out.push('\n');
                shown += 1;
            }
            if in_range.is_empty() {
                out.push_str("(no non-empty rows in that range)\n");
            }
            if let Some(n) = &u.note {
                out.push_str(&format!("note: {n}\n"));
            }
        }
        Kind::Pdf => {
            let spec = unit.map(str::trim).filter(|u| !u.is_empty()).unwrap_or("1");
            let (a, b) = match spec.split_once('-') {
                Some((a, b)) => (a.trim().parse::<usize>(), b.trim().parse::<usize>()),
                None => (spec.parse::<usize>(), spec.parse::<usize>()),
            };
            let (Ok(a), Ok(b)) = (a, b) else { return Err(parse_err("`unit` for a PDF is a page number or a range like 3-5")) };
            if a == 0 || a > b {
                return Err(parse_err("pages start at 1 and the range must go forward"));
            }
            if a > doc.units.len() {
                return Err(err(ErrorCode::ENotFound, format!("the PDF has {} pages", doc.units.len())));
            }
            let b = b.min(doc.units.len());
            if b - a + 1 > READ_MAX_PAGES {
                return Err(limit(format!("at most {READ_MAX_PAGES} pages per call; ask for {a}-{}", a + READ_MAX_PAGES - 1)));
            }
            for u in &doc.units[a - 1..b] {
                out.push_str(&format!("--- page {} ---\n", u.name));
                for (_, l) in &u.lines {
                    out.push_str(l);
                    out.push('\n');
                }
                if let Some(n) = &u.note {
                    out.push_str(&format!("note: {n}\n"));
                }
                if out.chars().count() > READ_CHARS {
                    out = cap_text(out, READ_CHARS);
                    out.push_str(&format!("\n(continue with the next page after {})\n", u.name));
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

pub enum Matcher {
    Plain(String),
    Pattern(regex::Regex),
}

impl Matcher {
    pub fn new(query: &str, regex: bool) -> CmdResult<Matcher> {
        if query.trim().is_empty() {
            return Err(parse_err("query must not be empty"));
        }
        if regex {
            let r = regex::RegexBuilder::new(query).case_insensitive(true).size_limit(1 << 20).build().map_err(|e| parse_err(format!("bad regular expression: {e}")))?;
            Ok(Matcher::Pattern(r))
        } else {
            Ok(Matcher::Plain(query.to_lowercase()))
        }
    }

    fn is_match(&self, line: &str) -> bool {
        match self {
            Matcher::Plain(q) => line.to_lowercase().contains(q.as_str()),
            Matcher::Pattern(r) => r.is_match(line),
        }
    }
}

/// Hits of `m` in one document, appended to `hits` as `file › sheet › R12: text` / `file › p.3: text`.
/// Returns the number of matches found beyond `room` (counted, not listed).
pub fn search_into(doc: &Document, shown: &str, m: &Matcher, hits: &mut Vec<String>, room: usize) -> usize {
    let mut extra = 0usize;
    for u in &doc.units {
        for (n, line) in &u.lines {
            // A spreadsheet line starts with its row label; the pattern is matched against the cells only, so that
            // `^` and `$` mean the start and the end of the row's values.
            let text = match doc.kind {
                Kind::Xlsx => line.split_once(" | ").map(|x| x.1).unwrap_or(line),
                Kind::Pdf => line.as_str(),
            };
            if !m.is_match(text) {
                continue;
            }
            if hits.len() >= room {
                extra += 1;
                continue;
            }
            let at = match doc.kind {
                Kind::Xlsx => format!("{shown} › \"{}\" › row {n}", u.name),
                Kind::Pdf => format!("{shown} › p.{} line {n}", u.name),
            };
            hits.push(format!("{at}: {}", clip(text, HIT_CLIP)));
        }
    }
    extra
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn xlsx(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in parts {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    const WB: &str = r#"<workbook xmlns="x" xmlns:r="r"><workbookPr/><sheets><sheet name="Sales" sheetId="1" r:id="rId1"/><sheet name="Old" sheetId="2" state="hidden" r:id="rId2"/></sheets></workbook>"#;
    const RELS: &str = r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#;
    const SST: &str = r#"<sst><si><t>Khách</t></si><si><r><t>Tổng </t></r><r><t>tiền</t></r><rPh><t>ふりがな</t></rPh></si><si><t>A &amp; B</t></si></sst>"#;
    const STYLES: &str = r#"<styleSheet><numFmts><numFmt numFmtId="164" formatCode="yyyy\-mm\-dd"/><numFmt numFmtId="165" formatCode="0.00&quot;m&quot;"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/><xf numFmtId="165"/></cellXfs></styleSheet>"#;
    const SHEET1: &str = r#"<worksheet><sheetData>
<row r="1"><c r="B1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c><c r="D1" t="inlineStr"><is><t>Ngày</t></is></c></row>
<row r="2"><c r="B2" t="s"><v>2</v></c><c r="C2"><f>SUM(C3:C4)</f><v>1234.5</v></c><c r="D2" s="1"><v>45000</v></c></row>
<row r="3"><c r="B3" t="str"><v>x|y</v></c><c r="C3" s="3"><v>7.25</v></c><c r="D3" s="2"><v>45000.5</v></c></row>
<row r="5"><c r="B5" t="b"><v>1</v></c><c r="C5"><f>1+1</f></c><c r="D5" t="e"><v>#DIV/0!</v></c></row>
</sheetData></worksheet>"#;
    const SHEET2: &str = r#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>ẩn</t></is></c></row></sheetData></worksheet>"#;

    fn sample() -> Vec<u8> {
        xlsx(&[
            ("xl/workbook.xml", WB),
            ("xl/_rels/workbook.xml.rels", RELS),
            ("xl/sharedStrings.xml", SST),
            ("xl/styles.xml", STYLES),
            ("xl/worksheets/sheet1.xml", SHEET1),
            ("xl/worksheets/sheet2.xml", SHEET2),
        ])
    }

    #[test]
    fn a_workbook_is_read_with_strings_formulas_dates_and_hidden_sheets() {
        let d = parse_xlsx(&sample()).unwrap();
        assert_eq!(d.units.len(), 2);
        let s = &d.units[0];
        assert_eq!((s.name.as_str(), s.hidden, s.first_col, s.last_col), ("Sales", false, 2, 4));
        let rows: Vec<&str> = s.lines.iter().map(|l| l.1.as_str()).collect();
        assert_eq!(rows[0], "R1 | Khách | Tổng tiền | Ngày", "shared strings, runs joined, furigana skipped");
        assert_eq!(rows[1], "R2 | A & B | 1234.5 | 2023-03-15", "entity, stored formula result, date style 14");
        assert_eq!(rows[2], "R3 | x¦y | 7.25 | 2023-03-15 12:00", "pipe in a value is escaped, number with a text format stays a number, custom date format");
        assert_eq!(rows[3], "R5 | TRUE | =1+1 | #DIV/0!", "rows without cells (4) are skipped; a formula with no stored value shows the formula");
        assert!(d.units[1].hidden);
        assert_eq!(d.units[1].lines[0].1, "R1 | ẩn", "absolute relationship target");
    }

    #[test]
    fn date_formats_and_serials() {
        assert!(is_date_format(14, None) && is_date_format(22, None) && !is_date_format(0, None) && !is_date_format(2, None));
        assert!(is_date_format(200, Some("dd/mm/yyyy")) && is_date_format(201, Some("[$-409]h:mm AM/PM")) && is_date_format(202, Some("mmm d")));
        assert!(!is_date_format(203, Some("0.00\"m\"")) && !is_date_format(204, Some("#,##0.00")) && !is_date_format(205, Some("General")));
        assert!(!is_date_format(206, Some("[Red]0.0")) && !is_date_format(207, Some("0.0E+00")));
        assert_eq!(serial_to_text(45000.0, false).unwrap(), "2023-03-15");
        assert_eq!(serial_to_text(61.0, false).unwrap(), "1900-03-01");
        assert_eq!(serial_to_text(0.75, false).unwrap(), "18:00");
        assert_eq!(serial_to_text(1.0, true).unwrap(), "1904-01-02");
        assert!(serial_to_text(-1.0, false).is_none() && serial_to_text(f64::NAN, false).is_none());
    }

    #[test]
    fn column_letters_round_trip() {
        for (n, s) in [(1, "A"), (26, "Z"), (27, "AA"), (702, "ZZ"), (703, "AAA")] {
            assert_eq!(col_letters(n), s);
            assert_eq!(cell_ref(&format!("{s}7")), Some((n, 7)));
        }
    }

    #[test]
    fn outline_read_and_search_of_a_sheet() {
        let d = parse_xlsx(&sample()).unwrap();
        let o = outline(&d, "sales.xlsx");
        assert!(o.contains("2 sheet(s)") && o.contains("\"Old\" (hidden)") && o.contains("columns B..D") && o.contains("first row: R1 | Khách"), "{o}");
        let r = read(&d, Some("sales"), Some(3), Some(3)).unwrap();
        assert!(r.contains("header: R1 | Khách") && r.contains("R3 | x¦y") && !r.contains("R2 |"), "{r}");
        assert!(read(&d, None, None, None).unwrap_err().message.contains("name the sheet"));
        assert_eq!(read(&d, Some("2"), None, None).unwrap().lines().last().unwrap(), "R1 | ẩn");
        assert!(read(&d, Some("nope"), None, None).unwrap_err().message.contains("sheets:"));
        assert!(read(&d, Some("Sales"), Some(9), Some(2)).is_err());
        let mut hits = Vec::new();
        let extra = search_into(&d, "sales.xlsx", &Matcher::new("A & b", false).unwrap(), &mut hits, 10);
        assert_eq!((hits.len(), extra), (1, 0));
        assert_eq!(hits[0], "sales.xlsx › \"Sales\" › row 2: A & B | 1234.5 | 2023-03-15");
        let mut hits = Vec::new();
        let extra = search_into(&d, "s.xlsx", &Matcher::new(r"\|", true).unwrap(), &mut hits, 2);
        assert_eq!((hits.len(), extra), (2, 2), "capped hits are counted");
        let mut hits = Vec::new();
        search_into(&d, "s.xlsx", &Matcher::new(r"^x¦y \| 7\.25", true).unwrap(), &mut hits, 5);
        assert_eq!(hits.len(), 1, "anchors apply to the cells, not to the row label");
    }

    #[test]
    fn broken_workbooks_are_errors_not_panics() {
        assert!(parse_xlsx(b"PK\x03\x04junk").is_err());
        assert!(parse_xlsx(&xlsx(&[("a.txt", "x")])).unwrap_err().message.contains("workbook.xml"));
        let d = parse_xlsx(&xlsx(&[("xl/workbook.xml", WB), ("xl/_rels/workbook.xml.rels", RELS), ("xl/worksheets/sheet1.xml", "<worksheet><sheetData><row r=\"1\"><c r=\"A1\"")])).unwrap();
        assert!(d.units.iter().all(|u| u.lines.is_empty()) || !d.units.is_empty());
    }

    fn pdf(pages: &[&str]) -> Vec<u8> {
        use lopdf::content::{Content, Operation};
        use lopdf::{dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font = doc.add_object(dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier"});
        let res = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
        let mut kids = Vec::new();
        for text in pages {
            let mut ops = vec![Operation::new("BT", vec![]), Operation::new("Tf", vec!["F1".into(), 12.into()]), Operation::new("TL", vec![20.into()]), Operation::new("Td", vec![50.into(), 700.into()])];
            for (i, line) in text.lines().enumerate() {
                if i > 0 {
                    ops.push(Operation::new("T*", vec![]));
                }
                ops.push(Operation::new("Tj", vec![Object::string_literal(line)]));
            }
            ops.push(Operation::new("ET", vec![]));
            let content = doc.add_object(Stream::new(dictionary! {}, Content { operations: ops }.encode().unwrap()));
            let page = doc.add_object(dictionary! {"Type" => "Page", "Parent" => pages_id, "Contents" => content});
            kids.push(Object::Reference(page));
        }
        let n = kids.len() as i64;
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {"Type" => "Pages", "Kids" => kids, "Count" => n, "Resources" => res, "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()]}));
        let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
        doc.trailer.set("Root", catalog);
        let mut buf = Vec::new();
        doc.save_to(&mut buf).unwrap();
        buf
    }

    #[test]
    fn a_pdf_gives_its_text_by_page_and_marks_pages_without_text() {
        let d = parse_pdf(&pdf(&["Hop dong so 42\nDieu 1: Pham vi", "", "Dieu 7: Boi thuong 500 USD"])).unwrap();
        assert_eq!(d.units.len(), 3);
        assert_eq!(d.units[0].lines[1].1, "Dieu 1: Pham vi");
        assert!(d.units[1].lines.is_empty() && d.units[1].note.as_deref().unwrap().contains("OCR"));
        let o = outline(&d, "c.pdf");
        assert!(o.contains("3 page(s), 1 without text") && o.contains("p.2: no text") && o.contains("p.1: 2 lines; Hop dong so 42"), "{o}");
        let r = read(&d, Some("1-3"), None, None).unwrap();
        assert!(r.contains("--- page 1 ---") && r.contains("Dieu 7: Boi thuong 500 USD") && r.contains("note: no text on this page"), "{r}");
        assert!(read(&d, Some("4"), None, None).is_err() && read(&d, Some("0"), None, None).is_err() && read(&d, Some("x"), None, None).is_err());
        assert_eq!(read(&d, None, None, None).unwrap().lines().next().unwrap(), "--- page 1 ---");
        let mut hits = Vec::new();
        search_into(&d, "c.pdf", &Matcher::new("boi thuong", false).unwrap(), &mut hits, 5);
        assert_eq!(hits, ["c.pdf › p.3 line 1: Dieu 7: Boi thuong 500 USD"]);
    }

    #[test]
    fn long_lines_are_wrapped_at_spaces() {
        let text = "abcdefghij ".repeat(40).trim_end().to_string();
        let w = wrap(&text, 160);
        assert!(w.len() >= 3 && w.iter().all(|l| l.chars().count() <= 160), "{w:?}");
        assert_eq!(w.join(" "), text);
        assert_eq!(wrap(&"x".repeat(1000), 160).iter().map(|l| l.len()).sum::<usize>(), 1000);
        assert_eq!(wrap("short", 160), ["short"]);
    }

    #[test]
    fn garbage_pdf_is_an_error() {
        assert!(parse_pdf(b"%PDF-1.4\nnot really").is_err());
    }

    #[test]
    fn load_checks_type_size_and_uses_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let f = tmp.path().join("a.xlsx");
        std::fs::write(&f, sample()).unwrap();
        let d1 = load(&f, &home).unwrap();
        let cached: Vec<_> = std::fs::read_dir(home.join("doc_cache")).unwrap().flatten().collect();
        assert_eq!(cached.len(), 1);
        // A damaged cache entry is ignored and rewritten.
        std::fs::write(cached[0].path(), "{").unwrap();
        assert_eq!(load(&f, &home).unwrap(), d1);
        // A changed file is another entry.
        std::fs::write(&f, xlsx(&[("xl/workbook.xml", WB), ("xl/_rels/workbook.xml.rels", RELS), ("xl/worksheets/sheet1.xml", SHEET1)])).unwrap();
        load(&f, &home).unwrap();
        assert_eq!(std::fs::read_dir(home.join("doc_cache")).unwrap().count(), 2);
        let txt = tmp.path().join("a.txt");
        std::fs::write(&txt, "x").unwrap();
        assert!(load(&txt, &home).unwrap_err().message.contains("read_file"));
        let old = tmp.path().join("a.xls");
        std::fs::write(&old, "x").unwrap();
        assert!(load(&old, &home).unwrap_err().message.contains(".xlsx"));
        let fake = tmp.path().join("fake.pdf");
        std::fs::write(&fake, "hello").unwrap();
        assert!(load(&fake, &home).unwrap_err().message.contains("does not match"));
    }
}
