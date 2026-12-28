//! Reading spreadsheets (`.xlsx`, `.xlsm`, `.csv`, `.tsv`), Word (`.docx`), PowerPoint (`.pptx`) and PDFs for the agent, without putting whole files into the conversation.
//!
//! A file is turned once into a [`Document`]: units (sheets or pages) made of numbered lines of plain text, kept in
//! `<agent home>/doc_cache/<sha256 of the file>.json`, so a changed file is read again and an unchanged one never is.
//! The tools built on it (`doc_outline`, `doc_read`, `doc_search`) hand the model a map, a slice or a few hits, always
//! with the sheet, row or page they come from. Nothing here writes outside the cache and nothing deletes.
//!
//! Spreadsheet values are what the file stores: a formula shows its stored result (or `=formula` when there is none),
//! dates are converted from the serial number to ISO text when the cell's number format is a date format, other
//! numbers are exactly as stored. PDFs give the text layer only: a scanned page has none and is reported as such.
//! A CSV is one sheet. A Word file is cut into sections at its headings (headings, paragraphs and tables, not headers,
//! footers, footnotes or comments); a PowerPoint file has one unit per slide (text, tables and speaker notes).

use crate::error::{err, CmdResult};
use crate::model::ErrorCode;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

mod numbers;
use numbers::{Number, Style};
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
const CACHE_VERSION: u32 = 3;
const MAX_MERGES: usize = 20_000;
const MAX_MERGED_CELLS: usize = 1_000_000;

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
    Csv,
    Docx,
    Pptx,
}

impl Kind {
    /// Rows and columns (`R<row> | cell | cell`): the doc can be queried with sheet_query.
    pub fn is_table(self) -> bool {
        matches!(self, Kind::Xlsx | Kind::Csv)
    }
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
    /// Spreadsheets: (row, column) of cells stored as text that hold a digit; their separators need interpreting.
    #[serde(default)]
    pub text_cells: Vec<(u32, u32)>,
    /// Spreadsheets: merged ranges as (first row, first column, last row, last column).
    #[serde(default)]
    pub merged: Vec<(u32, u32, u32, u32)>,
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
        "csv" | "tsv" => Ok(Kind::Csv),
        "docx" | "docm" => Ok(Kind::Docx),
        "pptx" | "pptm" => Ok(Kind::Pptx),
        "xls" => Err(parse_err("old .xls files are not supported; save the workbook as .xlsx first")),
        "doc" | "ppt" => Err(parse_err("old .doc and .ppt files are not supported; save the file as .docx or .pptx first")),
        _ => Err(parse_err("only .xlsx, .xlsm, .csv, .tsv, .docx, .pptx and .pdf files can be read with the doc tools; use read_file for text files")),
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
        Kind::Xlsx | Kind::Docx | Kind::Pptx => bytes.starts_with(b"PK"),
        Kind::Pdf => bytes.windows(5).take(1024).any(|w| w == b"%PDF-"),
        Kind::Csv => !bytes.iter().take(8192).any(|b| *b == 0) || bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]),
    };
    if !magic_ok {
        return Err(parse_err("the content does not match the file extension (not a real Office, CSV or PDF file)"));
    }
    let hash = crate::util::sha256_hex(&bytes);
    let cache = agent_home.join("doc_cache").join(format!("{hash}.json"));
    if let Ok(text) = std::fs::read(&cache) {
        if let Ok(d) = serde_json::from_slice::<Document>(&text) {
            if d.version == CACHE_VERSION && d.kind == kind {
                return Ok(with_ocr(d, agent_home, &hash));
            }
        }
    }
    let doc = match kind {
        Kind::Xlsx => parse_xlsx(&bytes)?,
        Kind::Pdf => parse_pdf(&bytes)?,
        Kind::Csv => parse_csv(&bytes, path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv")))?,
        Kind::Docx => guarded(&bytes, parse_docx)?,
        Kind::Pptx => guarded(&bytes, parse_pptx)?,
    };
    if let Ok(json) = serde_json::to_vec(&doc) {
        if json.len() <= MAX_CACHE_BYTES && std::fs::create_dir_all(cache.parent().unwrap_or(agent_home)).is_ok() {
            let _ = crate::fs_guard::atomic_write(&cache, &json);
        }
    }
    Ok(with_ocr(doc, agent_home, &hash))
}

/// The text of an attached Word, Excel or PowerPoint file: every section, sheet or slide, up to `max_chars`.
/// `name` only picks the parser. Nothing is read from or written to disk.
pub fn attached_text(name: &str, bytes: &[u8], max_chars: usize) -> CmdResult<String> {
    let parse: fn(&[u8]) -> CmdResult<Document> = match kind_of(Path::new(name))? {
        Kind::Xlsx => parse_xlsx,
        Kind::Docx => parse_docx,
        Kind::Pptx => parse_pptx,
        _ => return Err(parse_err("not an Office file")),
    };
    let doc = guarded(bytes, parse)?;
    let word = match doc.kind {
        Kind::Xlsx => "sheet",
        Kind::Pptx => "slide",
        _ => "section",
    };
    let mut out = String::new();
    let mut used = 0;
    for u in &doc.units {
        let head = format!("--- {word} \"{}\"{} ---", u.name, if u.hidden { " (hidden)" } else { "" });
        let lines = std::iter::once(head.as_str()).chain(u.lines.iter().map(|(_, l)| l.as_str()));
        for l in lines {
            used += l.chars().count() + 1;
            if used > max_chars {
                out.push_str("...[the rest of the file is cut off here: it is too long to attach. Tell the user; a file in a workspace folder can be read in full.]\n");
                return Ok(out);
            }
            out.push_str(l);
            out.push('\n');
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ OCR of scanned PDF pages

pub const MAX_OCR_PAGES: usize = 5;
const MAX_OCR_PDF_BYTES: usize = 10 * 1024 * 1024;
pub const OCR_NOTE: &str = "text read by OCR (a model's reading of the scan: check numbers, amounts and codes against the page)";

fn ocr_path(home: &Path, hash: &str) -> std::path::PathBuf {
    home.join("doc_cache").join(format!("{hash}.ocr.json"))
}

fn read_ocr(home: &Path, hash: &str) -> HashMap<String, String> {
    std::fs::read(ocr_path(home, hash)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Puts saved OCR text into the pages that have no text layer.
fn with_ocr(mut doc: Document, home: &Path, hash: &str) -> Document {
    if doc.kind != Kind::Pdf || !doc.units.iter().any(|u| u.lines.is_empty()) {
        return doc;
    }
    let saved = read_ocr(home, hash);
    for u in doc.units.iter_mut().filter(|u| u.lines.is_empty()) {
        if let Some(text) = saved.get(&u.name) {
            u.lines = text_lines(text);
            u.note = Some(OCR_NOTE.to_string());
        }
    }
    doc
}

fn text_lines(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .flat_map(|l| wrap(&l, WRAP_CHARS))
        .enumerate()
        .map(|(i, l)| (i as u32 + 1, l))
        .collect()
}

/// A page range `3`, `2-4` as page numbers; no spec means every page without a text layer.
pub fn ocr_pages(doc: &Document, spec: Option<&str>) -> CmdResult<Vec<usize>> {
    if doc.kind != Kind::Pdf {
        return Err(parse_err("OCR is for PDF files"));
    }
    let pages: Vec<usize> = match spec.map(str::trim).filter(|s| !s.is_empty()) {
        None => doc.units.iter().enumerate().filter(|(_, u)| u.lines.is_empty()).map(|(i, _)| i + 1).collect(),
        Some(s) => {
            let (a, b) = match s.split_once('-') {
                Some((a, b)) => (a.trim().parse::<usize>(), b.trim().parse::<usize>()),
                None => (s.parse::<usize>(), s.parse::<usize>()),
            };
            let (Ok(a), Ok(b)) = (a, b) else { return Err(parse_err("`pages` is a page number or a range like 2-4")) };
            if a == 0 || a > b || b > doc.units.len() {
                return Err(err(ErrorCode::ENotFound, format!("pages must be within 1..{}", doc.units.len())));
            }
            (a..=b).collect()
        }
    };
    if pages.is_empty() {
        return Err(parse_err("every page already has text; nothing to OCR"));
    }
    if pages.len() > MAX_OCR_PAGES {
        return Err(limit(format!("{} pages need OCR; at most {MAX_OCR_PAGES} per call: ask for a range such as {}-{}", pages.len(), pages[0], pages[0] + MAX_OCR_PAGES - 1)));
    }
    Ok(pages)
}

/// What to send for OCR: for each page without saved text, the page alone as a PDF. Pages that already have a text
/// layer or saved OCR text are left out (and named in `skipped`).
pub struct OcrJob {
    pub hash: String,
    pub todo: Vec<(usize, Vec<u8>)>,
    pub skipped: Vec<String>,
}

pub fn ocr_job(path: &Path, home: &Path, pages: &[usize]) -> CmdResult<OcrJob> {
    let bytes = std::fs::read(path).map_err(|e| crate::model::CommandError::io("read file", &e))?;
    let hash = crate::util::sha256_hex(&bytes);
    let base = load(path, home)?;
    let mut job = OcrJob { hash, todo: Vec::new(), skipped: Vec::new() };
    for p in pages {
        let u = base.units.get(p - 1).ok_or_else(|| err(ErrorCode::ENotFound, format!("no page {p}")))?;
        if !u.lines.is_empty() {
            job.skipped.push(format!("page {p} already has {}", if u.note.is_some() { "OCR text" } else { "a text layer" }));
            continue;
        }
        job.todo.push((*p, single_page_pdf(&bytes, *p as u32)?));
    }
    Ok(job)
}

fn single_page_pdf(bytes: &[u8], page: u32) -> CmdResult<Vec<u8>> {
    let owned = bytes.to_vec();
    std::panic::catch_unwind(move || {
        let mut d = lopdf::Document::load_mem(&owned).map_err(|e| parse_err(format!("the PDF could not be read: {e}")))?;
        let others: Vec<u32> = d.get_pages().keys().copied().filter(|p| *p != page).collect();
        d.delete_pages(&others);
        d.prune_objects();
        let mut out = Vec::new();
        d.save_to(&mut out).map_err(|e| parse_err(format!("cannot cut page {page} out of the PDF: {e}")))?;
        if out.len() > MAX_OCR_PDF_BYTES {
            return Err(limit(format!("page {page} alone is {} MiB; the limit for OCR is {} MiB", out.len() / 1024 / 1024, MAX_OCR_PDF_BYTES / 1024 / 1024)));
        }
        Ok(out)
    })
    .unwrap_or_else(|_| Err(parse_err("the PDF could not be read (the parser failed on it)")))
}

/// Saves the text of one page (a new file or the same one extended; nothing is removed).
pub fn save_ocr(home: &Path, hash: &str, page: usize, text: &str) -> CmdResult<()> {
    let mut saved = read_ocr(home, hash);
    saved.insert(page.to_string(), text.trim().to_string());
    let json = serde_json::to_vec(&saved).map_err(|e| parse_err(e.to_string()))?;
    std::fs::create_dir_all(home.join("doc_cache")).map_err(|e| crate::model::CommandError::io("create folder", &e))?;
    crate::fs_guard::atomic_write(&ocr_path(home, hash), &json)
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

/// The `r:id` (relationship id) attribute: unlike a plain `id`, it has a namespace prefix.
fn prefixed_id(e: &BytesStart) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.prefix().is_some() && a.key.local_name().into_inner() == "id").and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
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
    text_cells: Vec<(u32, u32)>,
    merged: Vec<(u32, u32, u32, u32)>,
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
    let mut text_cells: Vec<(u32, u32)> = Vec::new();
    let mut merged: Vec<(u32, u32, u32, u32)> = Vec::new();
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
                    "mergeCell" if merged.len() < MAX_MERGES => {
                        let range = attr(&e, "ref").and_then(|r| r.split_once(':').and_then(|(a, b)| Some((cell_ref(a)?, cell_ref(b)?))));
                        if let Some(((c1, r1), (c2, r2))) = range {
                            merged.push((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)));
                        }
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
                            if matches!(ty.as_str(), "s" | "inlineStr" | "str") && value.bytes().any(|b| b.is_ascii_digit()) {
                                text_cells.push((row_no, col));
                            }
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
    SheetData { rows, truncated, text_cells, merged }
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
        doc.units.push(Unit { name, hidden, lines, first_col: first, last_col: last, note, text_cells: data.text_cells, merged: data.merged });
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
        doc.units.push(Unit { name: no.to_string(), hidden: false, lines, first_col: 0, last_col: 0, note, text_cells: Vec::new(), merged: Vec::new() });
    }
    Ok(doc)
}

// ------------------------------------------------------------------ csv

const MAX_CSV_ROWS: usize = 1_000_000;

/// Text of a CSV/TSV file: UTF-8 (with or without a BOM), UTF-16 with a BOM, else Shift_JIS (Japanese exports from
/// Excel are often that). Returns the text and a warning when a guess was made.
fn decode_text(bytes: &[u8]) -> (String, Option<String>) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return (String::from_utf8_lossy(rest).into_owned(), None);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return (encoding_rs::UTF_16LE.decode_without_bom_handling(&bytes[2..]).0.into_owned(), None);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return (encoding_rs::UTF_16BE.decode_without_bom_handling(&bytes[2..]).0.into_owned(), None);
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => (t.to_string(), None),
        Err(_) => {
            let (japanese, bad) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes);
            match crate::fold::decode_windows_1258(bytes, !bad) {
                Some(t) => (t, Some("the file is not valid UTF-8; it was decoded as Windows-1258 (Vietnamese): if characters look wrong, say so".to_string())),
                None => (japanese.into_owned(), Some("the file is not valid UTF-8; it was decoded as Shift_JIS (common for Japanese files): if characters look wrong, say so".to_string())),
            }
        }
    }
}

/// The delimiter that appears most in the first lines outside quotes: comma, tab or semicolon.
fn sniff_delimiter(text: &str) -> char {
    let mut counts = [0usize; 3];
    let (mut quoted, mut lines) = (false, 0);
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '\n' if !quoted => {
                lines += 1;
                if lines >= 5 {
                    break;
                }
            }
            ',' if !quoted => counts[0] += 1,
            '\t' if !quoted => counts[1] += 1,
            ';' if !quoted => counts[2] += 1,
            _ => {}
        }
    }
    let best = (0..3).max_by_key(|i| (counts[*i], 2 - *i)).unwrap_or(0);
    [',', '\t', ';'][best]
}

/// Records of a delimited text (RFC 4180: quoted fields, `""` for a quote, newlines inside quotes).
fn csv_records(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let (mut row, mut field) = (Vec::<String>::new(), String::new());
    let (mut quoted, mut was_quoted) = (false, false);
    let mut it = text.chars().peekable();
    let end_row = |row: &mut Vec<String>, field: &mut String, rows: &mut Vec<Vec<String>>, was_quoted: &mut bool| {
        row.push(std::mem::take(field));
        *was_quoted = false;
        rows.push(std::mem::take(row));
    };
    while let Some(c) = it.next() {
        if rows.len() >= MAX_CSV_ROWS {
            break;
        }
        if quoted {
            if c == '"' {
                if it.peek() == Some(&'"') {
                    it.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() && !was_quoted => {
                quoted = true;
                was_quoted = true;
            }
            c if c == delim => {
                row.push(std::mem::take(&mut field));
                was_quoted = false;
            }
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
                end_row(&mut row, &mut field, &mut rows, &mut was_quoted);
            }
            '\n' => end_row(&mut row, &mut field, &mut rows, &mut was_quoted),
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn cell_text(s: &str) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "¦");
    clip(&one, CELL_CLIP)
}

fn parse_csv(bytes: &[u8], tsv: bool) -> CmdResult<Document> {
    let (text, warn) = decode_text(bytes);
    let delim = if tsv { '\t' } else { sniff_delimiter(&text) };
    let rows = csv_records(&text, delim);
    let mut doc = Document { version: CACHE_VERSION, kind: Kind::Csv, units: Vec::new(), warnings: Vec::new() };
    doc.warnings.extend(warn);
    if rows.len() >= MAX_CSV_ROWS {
        doc.warnings.push(format!("only the first {MAX_CSV_ROWS} rows were read"));
    }
    doc.warnings.push(format!("delimiter: {}; row numbers count records (a quoted field may span several text lines)", match delim { '\t' => "tab".to_string(), c => format!("'{c}'") }));
    let mut cells_left = MAX_CELLS;
    let mut lines = Vec::new();
    let mut last_col = 1u32;
    for (i, r) in rows.iter().enumerate() {
        let mut cells: Vec<String> = r.iter().map(|c| cell_text(c)).collect();
        while cells.last().is_some_and(|c| c.is_empty()) {
            cells.pop();
        }
        if cells.is_empty() {
            continue;
        }
        if cells.len() > cells_left {
            doc.warnings.push(format!("stopped after {MAX_CELLS} cells"));
            break;
        }
        cells_left -= cells.len();
        last_col = last_col.max(cells.len() as u32);
        lines.push((i as u32 + 1, format!("R{} | {}", i + 1, cells.join(" | "))));
    }
    doc.units.push(Unit { name: "csv".into(), hidden: false, lines, first_col: 1, last_col, note: None, text_cells: Vec::new(), merged: Vec::new() });
    Ok(doc)
}

// ------------------------------------------------------------------ docx and pptx

const MAX_UNIT_LINES: usize = 200;
const MAX_OFFICE_LINES: usize = 300_000;
const MAX_SLIDES: usize = 2000;
pub const READ_MAX_SLIDES: usize = 10;

fn guarded(bytes: &[u8], f: fn(&[u8]) -> CmdResult<Document>) -> CmdResult<Document> {
    let owned = bytes.to_vec();
    std::panic::catch_unwind(move || f(&owned)).unwrap_or_else(|_| Err(parse_err("the file could not be read (the parser failed on it)")))
}

/// A paragraph (with the heading level when it has one) or a table row (its cells), in document order.
#[derive(Debug, PartialEq)]
enum Block {
    Para { text: String, heading: Option<u8> },
    Row(Vec<String>),
}

struct Para {
    text: String,
    style: Option<String>,
    outline: Option<u8>,
}

/// Paragraphs and table rows of a WordprocessingML or DrawingML part (`w:p`/`a:p`, `w:tbl`/`a:tbl`). Text of nested
/// tables and of text boxes flows into the enclosing cell or paragraph list; alternative content (`mc:Fallback`) and
/// deleted text are skipped.
fn xml_blocks(xml: &[u8], heading_styles: &HashMap<String, u8>, skip_slide_numbers: bool) -> Vec<Block> {
    let mut out = Vec::new();
    let mut rd = Reader::from_reader(xml);
    let mut stack: Vec<Para> = Vec::new();
    let (mut in_t, mut in_ppr, mut fallback, mut tbl) = (false, false, 0u32, 0u32);
    let (mut cell, mut row): (Option<String>, Vec<String>) = (None, Vec::new());
    let mut field_skip = false;
    loop {
        let ev = rd.read_event();
        match ev {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let name = local(e);
                let empty = matches!(ev, Ok(Event::Empty(_)));
                match name.as_str() {
                    "Fallback" if !empty => fallback += 1,
                    _ if fallback > 0 => {}
                    "p" if !empty => stack.push(Para { text: String::new(), style: None, outline: None }),
                    "pPr" if !empty => in_ppr = true,
                    "pStyle" => {
                        if let (Some(p), Some(v)) = (stack.last_mut(), attr(e, "val")) {
                            p.style = Some(v);
                        }
                    }
                    "outlineLvl" => {
                        if let (Some(p), Some(v)) = (stack.last_mut(), attr(e, "val").and_then(|v| v.parse::<u8>().ok())) {
                            p.outline = Some(v);
                        }
                    }
                    "t" if !empty => in_t = true,
                    "tab" if !in_ppr => {
                        if let Some(p) = stack.last_mut() {
                            p.text.push('\t');
                        }
                    }
                    "br" | "cr" => {
                        if let Some(p) = stack.last_mut() {
                            p.text.push(' ');
                        }
                    }
                    "fld" if skip_slide_numbers && !empty => field_skip = attr(e, "type").is_some_and(|t| t.starts_with("slidenum")),
                    "tbl" if !empty => tbl += 1,
                    "tc" if !empty && tbl == 1 => cell = Some(String::new()),
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let name = e.local_name().into_inner();
                match name {
                    "Fallback" => fallback = fallback.saturating_sub(1),
                    _ if fallback > 0 => {}
                    "t" => in_t = false,
                    "pPr" => in_ppr = false,
                    "fld" => field_skip = false,
                    "p" => {
                        if let Some(p) = stack.pop() {
                            let text = p.text.split_whitespace().collect::<Vec<_>>().join(" ");
                            if !text.is_empty() {
                                match (&mut cell, tbl) {
                                    (Some(c), t) if t >= 1 => {
                                        if !c.is_empty() {
                                            c.push(' ');
                                        }
                                        c.push_str(&text);
                                    }
                                    _ => {
                                        let heading = p.outline.map(|l| l.saturating_add(1).min(9)).or_else(|| p.style.as_ref().and_then(|s| heading_styles.get(s).copied()));
                                        out.push(Block::Para { text, heading });
                                    }
                                }
                            }
                        }
                    }
                    "tc" if tbl == 1 => row.push(cell.take().unwrap_or_default()),
                    "tr" if tbl == 1 => {
                        let cells: Vec<String> = std::mem::take(&mut row);
                        if cells.iter().any(|c| !c.is_empty()) {
                            out.push(Block::Row(cells));
                        }
                    }
                    "tbl" => tbl = tbl.saturating_sub(1),
                    _ => {}
                }
            }
            Ok(Event::Text(t)) if in_t && fallback == 0 && !field_skip => {
                if let Some(p) = stack.last_mut() {
                    p.text.push_str(&t.xml10_content());
                }
            }
            Ok(Event::CData(t)) if in_t && fallback == 0 && !field_skip => {
                if let Some(p) = stack.last_mut() {
                    p.text.push_str(&t);
                }
            }
            Ok(Event::GeneralRef(r)) if in_t && fallback == 0 && !field_skip => {
                if let Some(p) = stack.last_mut() {
                    p.text.push_str(&ref_text(&r).unwrap_or_default());
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

fn row_text(cells: &[String]) -> String {
    format!("| {} |", cells.iter().map(|c| cell_text(c)).collect::<Vec<_>>().join(" | "))
}

/// Style id -> heading level, from `word/styles.xml` (style names such as "heading 2", "Title", "見出し 1").
fn heading_styles(xml: &[u8]) -> HashMap<String, u8> {
    let mut map = HashMap::new();
    let mut rd = Reader::from_reader(xml);
    let mut cur: Option<String> = None;
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) if local(&e) == "style" => cur = attr(&e, "styleId"),
            Ok(Event::End(e)) if e.local_name().into_inner() == "style" => cur = None,
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if local(&e) == "name" => {
                if let (Some(id), Some(n)) = (&cur, attr(&e, "val")) {
                    let n = n.to_lowercase();
                    let lvl = if n == "title" {
                        Some(1)
                    } else if n.starts_with("heading") || n.starts_with("見出し") {
                        Some(n.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse::<u8>().unwrap_or(1).clamp(1, 9))
                    } else {
                        None
                    };
                    if let Some(l) = lvl {
                        map.insert(id.clone(), l);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    map
}

fn zip_of<'a>(bytes: &'a [u8], what: &str) -> CmdResult<zip::ZipArchive<Cursor<&'a [u8]>>> {
    zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| parse_err(format!("not a readable {what} (zip): {e}")))
}

fn push_chunked(units: &mut Vec<Unit>, name: String, lines: Vec<String>, note: Option<String>) {
    if lines.is_empty() {
        return;
    }
    for (i, chunk) in lines.chunks(MAX_UNIT_LINES).enumerate() {
        let n = if i == 0 { name.clone() } else { format!("{name} (cont. {})", i + 1) };
        let numbered = chunk.iter().enumerate().map(|(j, l)| (j as u32 + 1, l.clone())).collect();
        units.push(Unit { name: n, hidden: false, lines: numbered, first_col: 0, last_col: 0, note: if i == 0 { note.clone() } else { None }, text_cells: Vec::new(), merged: Vec::new() });
    }
}

fn parse_docx(bytes: &[u8]) -> CmdResult<Document> {
    let mut ar = zip_of(bytes, ".docx")?;
    let body = read_entry(&mut ar, "word/document.xml")?.ok_or_else(|| parse_err("not a Word document: word/document.xml is missing"))?;
    let styles = read_entry(&mut ar, "word/styles.xml")?.map(|x| heading_styles(&x)).unwrap_or_default();
    let blocks = xml_blocks(&body, &styles, false);
    let mut doc = Document { version: CACHE_VERSION, kind: Kind::Docx, units: Vec::new(), warnings: Vec::new() };
    let mut name = "(start of document)".to_string();
    let mut lines: Vec<String> = Vec::new();
    let mut total = 0usize;
    for b in blocks {
        total += 1;
        if total > MAX_OFFICE_LINES {
            doc.warnings.push(format!("only the first {MAX_OFFICE_LINES} paragraphs and table rows were read"));
            break;
        }
        match b {
            Block::Para { text, heading: Some(l) } => {
                push_chunked(&mut doc.units, std::mem::take(&mut name), std::mem::take(&mut lines), None);
                name = clip(&text, 80);
                lines.push(format!("{} {}", "#".repeat(l as usize), text));
            }
            Block::Para { text, heading: None } => lines.push(text),
            Block::Row(cells) => lines.push(row_text(&cells)),
        }
    }
    push_chunked(&mut doc.units, name, lines, None);
    if doc.units.is_empty() {
        doc.warnings.push("no text found in the document body".into());
    }
    let mut charts = Vec::new();
    if let Some(rels) = read_entry(&mut ar, "word/_rels/document.xml.rels")? {
        charts = chart_lines(&mut ar, "word", &rels)?;
    }
    push_chunked(&mut doc.units, "(charts)".into(), charts, None);
    let mut parts: Vec<String> = ar.file_names().flatten().map(|n| n.into_owned()).filter(|n| (n.starts_with("word/header") || n.starts_with("word/footer")) && n.ends_with(".xml")).collect();
    parts.sort();
    let mut margins: Vec<String> = Vec::new();
    for name in parts {
        let tag = if name.starts_with("word/header") { "[header]" } else { "[footer]" };
        for line in part_lines(&mut ar, &name)? {
            let line = format!("{tag} {line}");
            if !margins.contains(&line) {
                margins.push(line);
            }
        }
    }
    push_chunked(&mut doc.units, "(headers and footers)".into(), margins, None);
    let mut notes = Vec::new();
    for name in ["word/footnotes.xml", "word/endnotes.xml"] {
        notes.extend(part_lines(&mut ar, name)?.into_iter().map(|l| format!("[footnote] {l}")));
    }
    push_chunked(&mut doc.units, "(footnotes)".into(), notes, None);
    let comments = read_entry(&mut ar, "word/comments.xml")?.map(|x| comment_lines(&x)).unwrap_or_default();
    push_chunked(&mut doc.units, "(comments)".into(), comments, None);
    doc.warnings.push("headers, footers, footnotes, comments and charts are in their own sections at the end; tracked deletions are not read; images and SmartArt are not described".into());
    Ok(doc)
}

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

/// The paragraphs and table rows of one part, or nothing when the file has no such part.
fn part_lines(ar: &mut Zip, name: &str) -> CmdResult<Vec<String>> {
    Ok(read_entry(ar, name)?
        .map(|x| {
            xml_blocks(&x, &HashMap::new(), true)
                .into_iter()
                .map(|b| match b {
                    Block::Para { text, .. } => text,
                    Block::Row(cells) => row_text(&cells),
                })
                .collect()
        })
        .unwrap_or_default())
}

/// `[comment by <author>] text`, one line per comment of `word/comments.xml`.
fn comment_lines(xml: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rd = Reader::from_reader(xml);
    let (mut author, mut text, mut in_t) = (String::new(), String::new(), false);
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) => match local(&e).as_str() {
                "comment" => {
                    author = attr(&e, "author").unwrap_or_default();
                    text.clear();
                }
                "t" => in_t = true,
                _ => {}
            },
            Ok(Event::End(e)) => match e.local_name().into_inner() {
                "t" => in_t = false,
                "p" => text.push(' '),
                "comment" => {
                    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !t.is_empty() {
                        out.push(format!("[comment by {}] {t}", cell_text(&author)));
                    }
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_t => text.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(r)) if in_t => text.push_str(&ref_text(&r).unwrap_or_default()),
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// (type, target) of every relationship of a `.rels` part.
fn relationships(xml: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rd = Reader::from_reader(xml);
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if local(&e) == "Relationship" => {
                if let (Some(t), Some(target)) = (attr(&e, "Type"), attr(&e, "Target")) {
                    out.push((t, target));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

const MAX_CHARTS: usize = 50;
const MAX_SERIES: usize = 50;
const MAX_POINTS: usize = 200;

/// The figures of the charts a part refers to, from the values the file caches for them.
fn chart_lines(ar: &mut Zip, folder: &str, rels: &[u8]) -> CmdResult<Vec<String>> {
    let mut out = Vec::new();
    for (kind, target) in relationships(rels).into_iter().take(500) {
        if kind.ends_with("/chartEx") {
            out.push("[chart] a chart of a newer type (treemap, waterfall...) that is not read".to_string());
        }
        if !kind.ends_with("/chart") || out.len() > MAX_CHARTS * MAX_SERIES {
            continue;
        }
        let file = target.rsplit('/').next().unwrap_or("");
        match read_entry(ar, &format!("{folder}/charts/{file}"))? {
            Some(x) => out.extend(chart_xml(&x)),
            None => out.push("[chart] a chart whose data is not in the file".to_string()),
        }
    }
    Ok(out)
}

/// `[chart] <title>` then one line per series: `[chart] <name>: <category>=<value>; ...`.
fn chart_xml(xml: &[u8]) -> Vec<String> {
    let mut rd = Reader::from_reader(xml);
    let (mut title, mut series) = (String::new(), Vec::new());
    // Where the reader is: inside the chart title, the plot, and which part of a series.
    let (mut in_title, mut in_plot, mut in_v, mut in_t) = (false, false, false, false);
    let mut part = 0u8; // 1 name, 2 categories, 3 values
    let (mut name, mut cats, mut vals) = (String::new(), BTreeMap::new(), BTreeMap::new());
    let mut idx = 0u32;
    let mut text = String::new();
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) => match local(&e).as_str() {
                "title" if !in_plot => in_title = true,
                "plotArea" => in_plot = true,
                "ser" => {
                    name.clear();
                    cats.clear();
                    vals.clear();
                }
                "tx" if in_plot => part = 1,
                "cat" | "xVal" => part = 2,
                "val" | "yVal" => part = 3,
                "pt" => idx = attr(&e, "idx").and_then(|i| i.parse().ok()).unwrap_or(0),
                "v" => {
                    in_v = true;
                    text.clear();
                }
                "t" if in_title => in_t = true,
                _ => {}
            },
            Ok(Event::End(e)) => match e.local_name().into_inner() {
                "title" => in_title = false,
                "plotArea" => in_plot = false,
                "tx" | "cat" | "xVal" | "val" | "yVal" => part = 0,
                "t" => in_t = false,
                "v" => {
                    in_v = false;
                    let t = cell_text(&text);
                    match part {
                        1 => name = t,
                        2 if cats.len() < MAX_POINTS => {
                            cats.insert(idx, t);
                        }
                        3 if vals.len() < MAX_POINTS => {
                            vals.insert(idx, t);
                        }
                        _ => {}
                    }
                }
                "ser" if series.len() < MAX_SERIES => {
                    let points: Vec<String> = vals.iter().map(|(i, v)| format!("{}={v}", cats.get(i).cloned().unwrap_or_else(|| (i + 1).to_string()))).collect();
                    let n = if name.is_empty() { format!("series {}", series.len() + 1) } else { name.clone() };
                    series.push(format!("[chart] {n}: {}", if points.is_empty() { "no cached values".to_string() } else { points.join("; ") }));
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_v => text.push_str(&t.xml10_content()),
            Ok(Event::Text(t)) if in_t => title.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(r)) if in_v => text.push_str(&ref_text(&r).unwrap_or_default()),
            Ok(Event::GeneralRef(r)) if in_t => title.push_str(&ref_text(&r).unwrap_or_default()),
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    let head = cell_text(&title);
    std::iter::once(if head.is_empty() { "[chart]".to_string() } else { format!("[chart] {head}") }).chain(series).collect()
}

fn slide_no(path: &str) -> u32 {
    path.trim_end_matches(".xml").trim_start_matches("ppt/slides/slide").parse().unwrap_or(u32::MAX)
}

fn parse_pptx(bytes: &[u8]) -> CmdResult<Document> {
    let mut ar = zip_of(bytes, ".pptx")?;
    let pres = read_entry(&mut ar, "ppt/presentation.xml")?.ok_or_else(|| parse_err("not a PowerPoint file: ppt/presentation.xml is missing"))?;
    let rels = read_entry(&mut ar, "ppt/_rels/presentation.xml.rels")?.unwrap_or_default();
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
    let mut order: Vec<String> = Vec::new();
    let mut rd = Reader::from_reader(pres.as_slice());
    loop {
        match rd.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if local(&e) == "sldId" => {
                if let Some(t) = prefixed_id(&e).and_then(|id| targets.get(&id)) {
                    order.push(format!("ppt/{}", t.trim_start_matches('/').trim_start_matches("ppt/")));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    if order.is_empty() {
        let mut names: Vec<String> = ar.file_names().flatten().map(|n| n.into_owned()).filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")).collect();
        names.sort_by_key(|n| slide_no(n));
        order = names;
    }
    let mut doc = Document { version: CACHE_VERSION, kind: Kind::Pptx, units: Vec::new(), warnings: Vec::new() };
    if order.len() > MAX_SLIDES {
        doc.warnings.push(format!("the presentation has {} slides; only the first {MAX_SLIDES} were read", order.len()));
        order.truncate(MAX_SLIDES);
    }
    for (i, path) in order.iter().enumerate() {
        let Some(xml) = read_entry(&mut ar, path)? else {
            doc.warnings.push(format!("slide {} ({path}) has no part in the file and was skipped", i + 1));
            continue;
        };
        let hidden = {
            let mut rd = Reader::from_reader(xml.as_slice());
            let mut h = false;
            loop {
                match rd.read_event() {
                    Ok(Event::Start(e)) if local(&e) == "sld" => {
                        h = attr(&e, "show").is_some_and(|v| v == "0" || v == "false");
                        break;
                    }
                    Ok(Event::Eof) | Err(_) => break,
                    _ => {}
                }
            }
            h
        };
        let mut lines: Vec<String> = xml_blocks(&xml, &HashMap::new(), true)
            .into_iter()
            .map(|b| match b {
                Block::Para { text, .. } => text,
                Block::Row(cells) => row_text(&cells),
            })
            .collect();
        // Speaker notes: the slide's relationship file names the notes slide.
        let rels_path = format!("ppt/slides/_rels/{}.rels", path.rsplit('/').next().unwrap_or(""));
        let mut has_notes = false;
        if let Some(r) = read_entry(&mut ar, &rels_path)? {
            lines.extend(chart_lines(&mut ar, "ppt", &r)?);
            let mut rd = Reader::from_reader(r.as_slice());
            let mut notes_target = None;
            loop {
                match rd.read_event() {
                    Ok(Event::Start(e)) | Ok(Event::Empty(e)) if local(&e) == "Relationship" => {
                        if attr(&e, "Type").is_some_and(|t| t.ends_with("/notesSlide")) {
                            notes_target = attr(&e, "Target");
                        }
                    }
                    Ok(Event::Eof) | Err(_) => break,
                    _ => {}
                }
            }
            if let Some(t) = notes_target {
                let np = format!("ppt/notesSlides/{}", t.rsplit('/').next().unwrap_or(""));
                if let Some(nx) = read_entry(&mut ar, &np)? {
                    for b in xml_blocks(&nx, &HashMap::new(), true) {
                        if let Block::Para { text, .. } = b {
                            // The notes page repeats the slide's number and thumbnail text: keep only real notes.
                            if !text.chars().all(|c| c.is_ascii_digit()) {
                                lines.push(format!("[notes] {text}"));
                                has_notes = true;
                            }
                        }
                    }
                }
            }
        }
        let numbered: Vec<(u32, String)> = lines.into_iter().take(MAX_UNIT_LINES).enumerate().map(|(j, l)| (j as u32 + 1, l)).collect();
        let note = if numbered.is_empty() { Some("no text on this slide (pictures or shapes only)".to_string()) } else if has_notes { Some("includes speaker notes (lines starting [notes])".to_string()) } else { None };
        doc.units.push(Unit { name: (i + 1).to_string(), hidden, lines: numbered, first_col: 0, last_col: 0, note, text_cells: Vec::new(), merged: Vec::new() });
    }
    doc.warnings.push("pictures, SmartArt and slide masters are not described; slide text, tables, notes and the figures of charts (lines starting [chart]) are read".into());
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
        Kind::Docx => {
            out.push_str(&format!("{shown}: Word document, {} section(s) (split at headings)\n\n", doc.units.len()));
            for (i, u) in doc.units.iter().take(200).enumerate() {
                out.push_str(&format!("{}. {}: {} lines\n", i + 1, clip(&u.name, 80), u.lines.len()));
            }
            if doc.units.len() > 200 {
                out.push_str(&format!("... {} more sections\n", doc.units.len() - 200));
            }
            out.push_str("\nUse doc_read with a section number, name or range (2-4), or doc_search to find where something is. Lines starting with # are headings; `| a | b |` lines are table rows.\n");
        }
        Kind::Pptx => {
            out.push_str(&format!("{shown}: PowerPoint, {} slide(s)\n\n", doc.units.len()));
            for u in doc.units.iter().take(200) {
                let first = u.lines.first().map(|l| clip(&l.1, 90)).unwrap_or_else(|| "(no text)".into());
                out.push_str(&format!("slide {}{}: {} lines; {}\n", u.name, if u.hidden { " (hidden)" } else { "" }, u.lines.len(), first));
            }
            if doc.units.len() > 200 {
                out.push_str(&format!("... {} more slides\n", doc.units.len() - 200));
            }
            out.push_str("\nUse doc_read with a slide number or a range (3-5), or doc_search to find where something is. Lines starting [notes] are speaker notes.\n");
        }
        Kind::Xlsx | Kind::Csv => {
            if doc.kind == Kind::Csv {
                out.push_str(&format!("{shown}: CSV table\n"));
            } else {
                out.push_str(&format!("{shown}: spreadsheet, {} sheet(s)\n", doc.units.len()));
            }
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
            if empty > 0 {
                out.push_str("Pages without text are scans: doc_ocr can read them (it asks the user first and sends the page to Anthropic).\n");
            }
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
        None => Err(parse_err(format!("name the sheet (`unit` in doc_read, `sheet` in sheet_query): {}", names()))),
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
        Kind::Docx | Kind::Pptx => {
            let pptx = doc.kind == Kind::Pptx;
            let (word, max) = if pptx { ("slide", READ_MAX_SLIDES) } else { ("section", READ_MAX_PAGES) };
            let spec = unit.map(str::trim).filter(|u| !u.is_empty()).unwrap_or("1");
            let range = spec.split_once('-').and_then(|(a, b)| Some((a.trim().parse::<usize>().ok()?, b.trim().parse::<usize>().ok()?)));
            let (a, b) = match range {
                Some(r) => r,
                None => {
                    let u = find_unit(doc, Some(spec))?;
                    let i = doc.units.iter().position(|x| std::ptr::eq(x, u)).unwrap_or(0) + 1;
                    (i, i)
                }
            };
            if a == 0 || a > b {
                return Err(parse_err(format!("{word}s start at 1 and the range must go forward")));
            }
            if a > doc.units.len() {
                return Err(err(ErrorCode::ENotFound, format!("the file has {} {word}s", doc.units.len())));
            }
            let b = b.min(doc.units.len());
            if b - a + 1 > max {
                return Err(limit(format!("at most {max} {word}s per call; ask for {a}-{}", a + max - 1)));
            }
            for (k, u) in doc.units[a - 1..b].iter().enumerate() {
                if pptx {
                    out.push_str(&format!("--- slide {}{} ---\n", u.name, if u.hidden { " (hidden)" } else { "" }));
                } else {
                    out.push_str(&format!("--- section {}: {} ---\n", a + k, clip(&u.name, 80)));
                }
                for (_, l) in &u.lines {
                    out.push_str(l);
                    out.push('\n');
                }
                if let Some(n) = &u.note {
                    out.push_str(&format!("note: {n}\n"));
                }
                if out.chars().count() > READ_CHARS {
                    out = cap_text(out, READ_CHARS);
                    out.push_str(&format!("\n(continue with {word} {})\n", a + k + 1));
                    return Ok(out);
                }
            }
        }
        Kind::Xlsx | Kind::Csv => {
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
            if !u.merged.is_empty() {
                let shown: Vec<String> = u.merged.iter().take(20).map(|m| format!("{}{}:{}{}", col_letters(m.1), m.0, col_letters(m.3), m.2)).collect();
                out.push_str(&format!("merged cells (the value is in the first cell of each): {}{}\n", shown.join(", "), if u.merged.len() > 20 { ", ..." } else { "" }));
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

// ------------------------------------------------------------------ sheet_query: filter, count, sum, group in code

pub const QUERY_DEFAULT_ROWS: usize = 20;
pub const QUERY_MAX_ROWS: usize = 100;
const QUERY_MAX_GROUPS: usize = 50;
const MAX_CONDITIONS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Contains,
    Gt,
    Ge,
    Lt,
    Le,
    Empty,
    NotEmpty,
}

#[derive(Debug, Clone)]
pub struct Cond {
    pub column: String,
    pub op: Op,
    pub value: String,
    /// Set when the value was given as a JSON number (never reinterpreted).
    pub number: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agg {
    Count,
    Sum,
    Avg,
    Min,
    Max,
}

#[derive(Debug, Clone)]
pub struct Query {
    pub sheet: Option<String>,
    pub header_row: Option<u32>,
    pub conds: Vec<Cond>,
    pub select: Vec<String>,
    pub group_by: Option<String>,
    pub agg: Agg,
    pub agg_column: Option<String>,
    pub limit: usize,
    /// Count rows that look like a "Total" line in aggregates (left out by default).
    pub include_total_rows: bool,
}

impl Query {
    pub fn from_json(v: &serde_json::Value) -> CmdResult<Query> {
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty()).map(str::to_string);
        let mut conds = Vec::new();
        if let Some(arr) = v.get("where") {
            let arr = arr.as_array().ok_or_else(|| parse_err("`where` must be a list of {column, op, value}"))?;
            if arr.len() > MAX_CONDITIONS {
                return Err(parse_err(format!("at most {MAX_CONDITIONS} conditions")));
            }
            for c in arr {
                let column = c.get("column").and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty()).ok_or_else(|| parse_err("each condition needs a `column`"))?.to_string();
                let op = match c.get("op").and_then(|x| x.as_str()).unwrap_or("eq") {
                    "eq" | "=" | "==" => Op::Eq,
                    "ne" | "!=" => Op::Ne,
                    "contains" => Op::Contains,
                    "gt" | ">" => Op::Gt,
                    "ge" | ">=" => Op::Ge,
                    "lt" | "<" => Op::Lt,
                    "le" | "<=" => Op::Le,
                    "empty" => Op::Empty,
                    "not_empty" => Op::NotEmpty,
                    o => return Err(parse_err(format!("unknown op '{o}' (eq, ne, contains, gt, ge, lt, le, empty, not_empty)"))),
                };
                let number = c.get("value").and_then(|v| v.as_f64());
                let value = match c.get("value") {
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(serde_json::Value::Number(n)) => n.to_string(),
                    Some(serde_json::Value::Bool(b)) => b.to_string(),
                    _ => String::new(),
                };
                if !matches!(op, Op::Empty | Op::NotEmpty) && c.get("value").is_none() {
                    return Err(parse_err(format!("the condition on '{column}' needs a `value`")));
                }
                conds.push(Cond { column, op, value, number });
            }
        }
        let select = match v.get("select") {
            Some(a) => a.as_array().ok_or_else(|| parse_err("`select` must be a list of column names"))?.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect(),
            None => Vec::new(),
        };
        let agg = match text("aggregate").as_deref().unwrap_or("count") {
            "count" => Agg::Count,
            "sum" => Agg::Sum,
            "avg" | "average" => Agg::Avg,
            "min" => Agg::Min,
            "max" => Agg::Max,
            o => return Err(parse_err(format!("unknown aggregate '{o}' (count, sum, avg, min, max)"))),
        };
        let agg_column = text("aggregate_column");
        if matches!(agg, Agg::Sum | Agg::Avg | Agg::Min | Agg::Max) && agg_column.is_none() {
            return Err(parse_err("sum, avg, min and max need `aggregate_column`"));
        }
        let limit = v.get("limit").and_then(|x| x.as_u64()).map(|x| x as usize).unwrap_or(QUERY_DEFAULT_ROWS);
        if !(1..=QUERY_MAX_ROWS).contains(&limit) {
            return Err(parse_err(format!("limit must be 1..{QUERY_MAX_ROWS}")));
        }
        Ok(Query {
            sheet: text("sheet").or_else(|| v.get("sheet").and_then(|x| x.as_u64()).map(|n| n.to_string())),
            header_row: v.get("header_row").and_then(|x| x.as_u64()).map(|x| x as u32),
            conds,
            select,
            group_by: text("group_by"),
            agg,
            agg_column,
            limit,
            include_total_rows: v.get("include_total_rows").and_then(|x| x.as_bool()).unwrap_or(false),
        })
    }
}

/// The cell texts of a rendered spreadsheet line (`R5 | a | b |  | d`), from the sheet's first column.
fn cells(line: &str) -> Vec<&str> {
    line.split_once(" | ").map(|x| x.1.split(" | ").collect()).unwrap_or_default()
}

/// A cell of a data row: what it holds and whether it was stored as text.
#[derive(Clone, Copy)]
struct CellRef<'a> {
    text: &'a str,
    typed_as_text: bool,
}

/// The cells of one sheet by row and column, with merged ranges resolved on request.
struct Grid<'a> {
    rows: HashMap<u32, Vec<&'a str>>,
    first_col: u32,
    all_text: bool,
    text_cells: HashSet<(u32, u32)>,
    /// Covered cell -> the first cell of its merged range.
    covered: HashMap<(u32, u32), (u32, u32)>,
}

impl<'a> Grid<'a> {
    fn new(u: &'a Unit, all_text: bool) -> Grid<'a> {
        let mut covered = HashMap::new();
        'all: for &(r1, c1, r2, c2) in &u.merged {
            for r in r1..=r2 {
                for c in c1..=c2 {
                    if covered.len() >= MAX_MERGED_CELLS {
                        break 'all;
                    }
                    if (r, c) != (r1, c1) {
                        covered.insert((r, c), (r1, c1));
                    }
                }
            }
        }
        Grid { rows: u.lines.iter().map(|l| (l.0, cells(&l.1))).collect(), first_col: u.first_col.max(1), all_text, text_cells: u.text_cells.iter().copied().collect(), covered }
    }

    /// The cell itself (empty inside a merged range, so an amount is never counted twice).
    fn own(&self, row: u32, i: usize) -> CellRef<'a> {
        let text = self.rows.get(&row).and_then(|c| c.get(i)).copied().unwrap_or("");
        CellRef { text, typed_as_text: self.all_text || self.text_cells.contains(&(row, self.first_col + i as u32)) }
    }

    /// The value that applies to the cell: that of the merged range it belongs to.
    fn shown(&self, row: u32, i: usize) -> CellRef<'a> {
        match self.covered.get(&(row, self.first_col + i as u32)) {
            Some(&(r, c)) if c >= self.first_col => self.own(r, (c - self.first_col) as usize),
            _ => self.own(row, i),
        }
    }

    fn style(&self, rows: &[u32], i: usize) -> Style {
        let mut style = Style::Unknown;
        for r in rows {
            let c = self.own(*r, i);
            if c.typed_as_text {
                style.add(numbers::parse(c.text).and_then(Number::evidence));
            }
        }
        style
    }
}

/// The number a cell holds and whether its reading had to be assumed. A numeric cell is taken as it is; text goes
/// through the separator rules of its column.
fn num(c: CellRef, style: Style) -> Option<(f64, bool)> {
    let t = c.text.trim();
    if !c.typed_as_text {
        if let Ok(n) = t.parse::<f64>() {
            return n.is_finite().then_some((n, false));
        }
    }
    numbers::parse(t).map(|n| n.value(style))
}

const TOTAL_LABELS: [&str; 10] = ["tổng", "cộng", "tổng số", "total", "grand total", "subtotal", "sub total", "合計", "小計", "総計"];

fn is_total_label(s: &str) -> bool {
    let t = s.trim().trim_end_matches(':').trim().to_lowercase();
    TOTAL_LABELS.contains(&t.as_str()) || t.starts_with("tổng cộng") || t.starts_with("cộng nhóm")
}

fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let s = format!("{n:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Column reference: a header name (exact, then unique prefix/substring, ignoring case) or column letters (`C`).
fn find_col(header: &[&str], first_col: u32, r: &str) -> CmdResult<usize> {
    let want = r.trim().to_lowercase();
    if let Some(i) = header.iter().position(|h| h.trim().to_lowercase() == want) {
        return Ok(i);
    }
    // Column letters win over a part of a header name ("D" is column D, not the one header that has a d in it).
    if r.len() <= 3 && r.chars().all(|c| c.is_ascii_alphabetic()) {
        let col = r.to_ascii_uppercase().bytes().fold(0u32, |a, b| a * 26 + (b - b'A') as u32 + 1);
        if col >= first_col && ((col - first_col) as usize) < header.len() {
            return Ok((col - first_col) as usize);
        }
    }
    let part: Vec<usize> = header.iter().enumerate().filter(|(_, h)| h.trim().to_lowercase().contains(&want)).map(|x| x.0).collect();
    if part.len() == 1 {
        return Ok(part[0]);
    }
    let names = header.iter().enumerate().filter(|(_, h)| !h.is_empty()).map(|(i, h)| format!("{} = \"{}\"", col_letters(first_col + i as u32), h)).collect::<Vec<_>>().join(", ");
    if part.len() > 1 {
        return Err(parse_err(format!("column '{r}' matches several headers; use the exact name or the letter. Columns: {names}")));
    }
    Err(err(ErrorCode::ENotFound, format!("no column '{r}'. Columns: {names}")))
}

fn cond_matches(c: &Cond, held: CellRef, style: Style) -> bool {
    let cell = held.text.trim();
    let left = num(held, style).map(|x| x.0);
    // The value of the condition: a JSON number as it is, a string by the same rules as the column.
    let right = c.number.or_else(|| numbers::parse(&c.value).map(|n| n.value(style).0));
    match c.op {
        Op::Empty => cell.is_empty(),
        Op::NotEmpty => !cell.is_empty(),
        Op::Contains => cell.to_lowercase().contains(&c.value.trim().to_lowercase()),
        Op::Eq | Op::Ne => {
            let same = match (left, right) {
                (Some(a), Some(b)) => a == b,
                _ => cell.to_lowercase() == c.value.trim().to_lowercase(),
            };
            same == (c.op == Op::Eq)
        }
        Op::Gt | Op::Ge | Op::Lt | Op::Le => {
            let ord = match (left, right) {
                (Some(a), Some(b)) => a.partial_cmp(&b),
                // A number is never compared with text ("n/a" is not above 4).
                _ if right.is_some() => None,
                // Dates come as ISO text, which orders correctly as text; empty cells never satisfy a comparison.
                _ if !cell.is_empty() => Some(cell.to_lowercase().cmp(&c.value.trim().to_lowercase())),
                _ => None,
            };
            match ord {
                None => false,
                Some(o) => match c.op {
                    Op::Gt => o.is_gt(),
                    Op::Ge => o.is_ge(),
                    Op::Lt => o.is_lt(),
                    _ => o.is_le(),
                },
            }
        }
    }
}

#[derive(Default)]
struct Acc {
    count: usize,
    n: usize,
    sum: f64,
    min: Option<f64>,
    max: Option<f64>,
}

impl Acc {
    fn add(&mut self, v: Option<f64>) {
        self.count += 1;
        if let Some(v) = v {
            self.n += 1;
            self.sum += v;
            self.min = Some(self.min.map_or(v, |m| m.min(v)));
            self.max = Some(self.max.map_or(v, |m| m.max(v)));
        }
    }

    fn value(&self, agg: Agg) -> String {
        match agg {
            Agg::Count => self.count.to_string(),
            Agg::Sum => fmt_num(self.sum),
            Agg::Avg if self.n > 0 => fmt_num(self.sum / self.n as f64),
            Agg::Min => self.min.map(fmt_num).unwrap_or_else(|| "-".into()),
            Agg::Max => self.max.map(fmt_num).unwrap_or_else(|| "-".into()),
            Agg::Avg => "-".into(),
        }
    }
}

/// Filters rows, then lists them, or counts, sums, averages, finds the min or max, optionally per group. Everything is
/// computed here, not by the model; the answer says how many rows matched and which rows could not be used.
pub fn query(doc: &Document, q: &Query) -> CmdResult<String> {
    if !doc.kind.is_table() {
        return Err(parse_err("sheet_query works on spreadsheets and CSV files; for Word, PowerPoint or PDF use doc_search and doc_read"));
    }
    let u = find_unit(doc, q.sheet.as_deref())?;
    let hdr_no = q.header_row.or_else(|| u.lines.first().map(|l| l.0)).ok_or_else(|| parse_err("the sheet is empty"))?;
    let hdr_line = u.lines.iter().find(|l| l.0 == hdr_no).ok_or_else(|| parse_err(format!("row {hdr_no} is empty or missing; pick the header row with `header_row`")))?;
    let header = cells(&hdr_line.1);
    let first = u.first_col.max(1);
    let col = |r: &str| find_col(&header, first, r);
    let conds: Vec<(usize, &Cond)> = q.conds.iter().map(|c| col(&c.column).map(|i| (i, c))).collect::<CmdResult<_>>()?;
    let select: Vec<usize> = q.select.iter().map(|c| col(c)).collect::<CmdResult<_>>()?;
    let group = q.group_by.as_deref().map(col).transpose()?;
    let agg_col = q.agg_column.as_deref().map(col).transpose()?;
    let name_of = |i: usize| if header[i].is_empty() { col_letters(first + i as u32) } else { header[i].to_string() };

    let data: Vec<&(u32, String)> = u.lines.iter().filter(|l| l.0 > hdr_no).collect();
    let grid = Grid::new(u, doc.kind == Kind::Csv);
    let data_rows: Vec<u32> = data.iter().map(|l| l.0).collect();
    let styles: Vec<Style> = conds.iter().map(|(i, _)| grid.style(&data_rows, *i)).collect();
    let mut matched: Vec<&(u32, String)> = Vec::new();
    for l in &data {
        if conds.iter().zip(&styles).all(|((i, cond), st)| cond_matches(cond, grid.shown(l.0, *i), *st)) {
            matched.push(l);
        }
    }
    let mut out = format!("sheet \"{}\", header row {hdr_no}: {} of {} data rows match", u.name, matched.len(), data.len());
    if !q.conds.is_empty() {
        let d: Vec<String> = q
            .conds
            .iter()
            .map(|c| format!("{} {} {}", c.column, format!("{:?}", c.op).to_lowercase(), c.value))
            .collect();
        out.push_str(&format!(" ({})", d.join(" AND ")));
    }
    out.push_str("\nCompletely empty rows are not in the file and not counted.\n");

    let aggregate = q.agg != Agg::Count || q.agg_column.is_some() || group.is_some();
    if !aggregate {
        let cols: Vec<usize> = if select.is_empty() { (0..header.len()).collect() } else { select };
        out.push_str(&format!("columns: {}\n", cols.iter().map(|i| name_of(*i)).collect::<Vec<_>>().join(" | ")));
        for l in matched.iter().take(q.limit) {
            out.push_str(&format!("R{} | {}\n", l.0, cols.iter().map(|i| grid.shown(l.0, *i).text).collect::<Vec<_>>().join(" | ")));
        }
        if matched.len() > q.limit {
            out.push_str(&format!("... {} more matching rows (narrow the conditions, or raise `limit` up to {QUERY_MAX_ROWS})\n", matched.len() - q.limit));
        }
        return Ok(cap_text(out, READ_CHARS));
    }

    // A "Total" line inside the data would be added to the very rows it sums.
    let asked_for_totals = q.conds.iter().any(|c| is_total_label(&c.value));
    let mut total_rows: Vec<u32> = Vec::new();
    if !q.include_total_rows && !asked_for_totals {
        matched.retain(|l| {
            let is = cells(&l.1).iter().any(|c| is_total_label(c));
            if is {
                total_rows.push(l.0);
            }
            !is
        });
    }
    let agg_style = agg_col.map(|i| grid.style(&data_rows, i)).unwrap_or_default();
    let mut groups: Vec<(String, Acc)> = Vec::new();
    let mut total = Acc::default();
    let mut unusable: Vec<u32> = Vec::new();
    let mut merged_rows: Vec<u32> = Vec::new();
    let (mut from_text, mut assumed): (Option<(&str, f64)>, Vec<(&str, f64)>) = (None, Vec::new());
    for l in &matched {
        let v = match agg_col {
            Some(i) => {
                let cell = grid.own(l.0, i);
                let n = num(cell, agg_style);
                if q.agg != Agg::Count {
                    match n {
                        None if grid.covered.contains_key(&(l.0, grid.first_col + i as u32)) => merged_rows.push(l.0),
                        None => unusable.push(l.0),
                        Some((x, guess)) if cell.typed_as_text && cell.text.contains([',', '.']) => {
                            if guess {
                                assumed.push((cell.text, x));
                            } else {
                                from_text.get_or_insert((cell.text, x));
                            }
                        }
                        _ => {}
                    }
                }
                n.map(|x| x.0)
            }
            None => None,
        };
        total.add(v);
        if let Some(g) = group {
            let key = grid.shown(l.0, g).text.trim().to_string();
            let key = if key.is_empty() { "(empty)".to_string() } else { key };
            match groups.iter_mut().find(|x| x.0.to_lowercase() == key.to_lowercase()) {
                Some(x) => x.1.add(v),
                None => {
                    let mut a = Acc::default();
                    a.add(v);
                    groups.push((key, a));
                }
            }
        }
    }
    let what = match (q.agg, agg_col) {
        (Agg::Count, _) => "rows".to_string(),
        (a, Some(i)) => format!("{} of {}", format!("{a:?}").to_lowercase(), name_of(i)),
        _ => "rows".to_string(),
    };
    if group.is_some() {
        groups.sort_by(|a, b| {
            let (x, y) = (a.1.value(q.agg), b.1.value(q.agg));
            y.parse::<f64>().unwrap_or(f64::MIN).partial_cmp(&x.parse::<f64>().unwrap_or(f64::MIN)).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0))
        });
        out.push_str(&format!("{what} per {} ({} groups, largest first):\n", name_of(group.unwrap_or(0)), groups.len()));
        for (k, a) in groups.iter().take(QUERY_MAX_GROUPS) {
            out.push_str(&format!("{k}: {}{}\n", a.value(q.agg), if q.agg == Agg::Count { String::new() } else { format!(" ({} rows)", a.count) }));
        }
        if groups.len() > QUERY_MAX_GROUPS {
            out.push_str(&format!("... {} more groups\n", groups.len() - QUERY_MAX_GROUPS));
        }
    }
    out.push_str(&format!("{} {}: {}", if group.is_some() { "total" } else { "result" }, what, total.value(q.agg)));
    if q.agg != Agg::Count {
        out.push_str(&format!(" (over {} numeric values of {} matching rows)", total.n, total.count));
    }
    out.push('\n');
    let rows = |v: &[u32]| format!("{}{}", v.iter().take(5).map(|r| format!("R{r}")).collect::<Vec<_>>().join(", "), if v.len() > 5 { ", ..." } else { "" });
    if !total_rows.is_empty() {
        out.push_str(&format!("{} row(s) that look like a total line were left out so that nothing is counted twice: {}. Set include_total_rows=true if they are real data.\n", total_rows.len(), rows(&total_rows)));
    }
    if !merged_rows.is_empty() {
        out.push_str(&format!("{} row(s) share a merged amount cell, which is counted once with its first row: {}\n", merged_rows.len(), rows(&merged_rows)));
    }
    let column = agg_col.map(name_of).unwrap_or_default();
    if let Some((t, x)) = from_text {
        let how = match agg_style {
            Style::CommaDecimal => "'.' for thousands and ',' for decimals",
            Style::DotDecimal => "',' for thousands and '.' for decimals",
            _ => "their separators",
        };
        out.push_str(&format!("note: values of \"{column}\" stored as text were read with {how} (for example \"{t}\" = {}).\n", fmt_num(x)));
    }
    if let Some(&(t, x)) = assumed.first() {
        let mixed = if agg_style == Style::Mixed { " The column mixes both styles." } else { "" };
        out.push_str(&format!("warning: {} value(s) of \"{column}\" could be thousands or decimals, and were read as thousands (\"{t}\" = {}).{mixed} Tell the user if this matters.\n", assumed.len(), fmt_num(x)));
    }
    if !unusable.is_empty() {
        let shown: Vec<String> = unusable.iter().take(5).map(|r| format!("R{r}")).collect();
        out.push_str(&format!("{} matching rows have no number in that column and were left out: {}{}\n", unusable.len(), shown.join(", "), if unusable.len() > 5 { ", ..." } else { "" }));
    }
    Ok(cap_text(out, READ_CHARS))
}

pub enum Matcher {
    Plain(crate::fold::Needle),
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
            Ok(Matcher::Plain(crate::fold::Needle::new(query)))
        }
    }

    fn is_match(&self, line: &str) -> bool {
        match self {
            Matcher::Plain(q) => q.is_in(line),
            Matcher::Pattern(r) => r.is_match(line),
        }
    }
}

/// Hits of `m` in one document, appended to `hits` as `file › sheet › R12: text` / `file › p.3: text`.
/// Returns the number of matches found beyond `room` (counted, not listed).
pub fn search_into(doc: &Document, shown: &str, m: &Matcher, hits: &mut Vec<String>, room: usize) -> usize {
    let mut extra = 0usize;
    for (ui, u) in doc.units.iter().enumerate() {
        for (n, line) in &u.lines {
            // A spreadsheet line starts with its row label; the pattern is matched against the cells only, so that
            // `^` and `$` mean the start and the end of the row's values.
            let text = if doc.kind.is_table() { line.split_once(" | ").map(|x| x.1).unwrap_or(line) } else { line.as_str() };
            if !m.is_match(text) {
                continue;
            }
            if hits.len() >= room {
                extra += 1;
                continue;
            }
            let at = match doc.kind {
                Kind::Xlsx => format!("{shown} › \"{}\" › row {n}", u.name),
                Kind::Csv => format!("{shown} › row {n}"),
                Kind::Pdf => format!("{shown} › p.{} line {n}", u.name),
                Kind::Pptx => format!("{shown} › slide {} line {n}", u.name),
                Kind::Docx => format!("{shown} › section {} \"{}\" › line {n}", ui + 1, clip(&u.name, 40)),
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

    fn sales() -> Document {
        let rows: [[&str; 5]; 6] = [
            ["Region", "Item", "Qty", "Price", "Date"],
            ["North", "Pen", "10", "1.5", "2023-01-05"],
            ["South", "Pen", "5", "1.5", "2023-02-10"],
            ["North", "Ink", "3", "1,200", "2023-02-11"],
            ["South", "Ink", "n/a", "20", "2023-03-01"],
            ["north", "Pad", "7", "", "2023-03-09"],
        ];
        let lines = rows.iter().enumerate().map(|(i, r)| (i as u32 + 1, format!("R{} | {}", i + 1, r.join(" | ")))).collect();
        Document { version: CACHE_VERSION, kind: Kind::Xlsx, warnings: vec![], units: vec![Unit { name: "S".into(), hidden: false, lines, first_col: 1, last_col: 5, note: None, text_cells: Vec::new(), merged: Vec::new() }] }
    }

    fn q(json: serde_json::Value) -> String {
        query(&sales(), &Query::from_json(&json).unwrap()).unwrap_or_else(|e| format!("ERR {}", e.message))
    }

    #[test]
    fn sheet_query_filters_counts_sums_and_groups_in_code() {
        let r = q(serde_json::json!({"where": [{"column": "region", "op": "eq", "value": "north"}]}));
        assert!(r.contains("3 of 5 data rows match") && r.contains("R2 | North | Pen | 10") && r.contains("R6 | north | Pad | 7"), "{r}");
        let r = q(serde_json::json!({"where": [{"column": "Qty", "op": "gt", "value": 4}], "select": ["Item", "Qty"]}));
        assert!(r.contains("3 of 5") && r.contains("columns: Item | Qty") && r.contains("R6 | Pad | 7") && !r.contains("n/a"), "text is not above a number: {r}");
        let r = q(serde_json::json!({"aggregate": "sum", "aggregate_column": "Qty"}));
        assert!(r.contains("result sum of Qty: 25 (over 4 numeric values of 5 matching rows)") && r.contains("1 matching rows have no number") && r.contains("R5"), "{r}");
        let r = q(serde_json::json!({"aggregate": "sum", "aggregate_column": "D", "where": [{"column": "Item", "op": "eq", "value": "Pen"}]}));
        assert!(r.contains("sum of Price: 3"), "a column by its letter: {r}");
        let r = q(serde_json::json!({"aggregate": "sum", "aggregate_column": "Price", "where": [{"column": "Item", "op": "eq", "value": "ink"}]}));
        assert!(r.contains("sum of Price: 1220"), "thousands separators are read: {r}");
        let r = q(serde_json::json!({"group_by": "Region", "aggregate": "sum", "aggregate_column": "Qty"}));
        assert!(r.contains("North: 20 (3 rows)") && r.contains("South: 5 (2 rows)") && r.contains("total sum of Qty: 25"), "groups ignore case: {r}");
        let r = q(serde_json::json!({"group_by": "Item"}));
        assert!(r.contains("Pen: 2") && r.contains("Ink: 2") && r.contains("total rows: 5"), "{r}");
        let r = q(serde_json::json!({"where": [{"column": "Date", "op": "ge", "value": "2023-02-10"}, {"column": "Date", "op": "lt", "value": "2023-03-01"}]}));
        assert!(r.contains("2 of 5") && r.contains("R3") && r.contains("R4"), "ISO dates compare as dates: {r}");
        let r = q(serde_json::json!({"where": [{"column": "Price", "op": "empty"}], "aggregate": "max", "aggregate_column": "Qty"}));
        assert!(r.contains("1 of 5") && r.contains("max of Qty: 7"), "{r}");
        let r = q(serde_json::json!({"where": [{"column": "Item", "op": "contains", "value": "n"}], "aggregate": "avg", "aggregate_column": "Qty"}));
        assert!(r.contains("avg of Qty: 6") && r.contains("over 3 numeric values of 4"), "{r}");
    }

    #[test]
    fn sheet_query_reports_bad_requests() {
        assert!(q(serde_json::json!({"where": [{"column": "Nope", "op": "eq", "value": 1}]})).contains("no column 'Nope'. Columns: A = \"Region\""));
        assert!(Query::from_json(&serde_json::json!({"where": [{"column": "x", "op": "eq"}]})).is_err());
        assert!(Query::from_json(&serde_json::json!({"where": [{"column": "x", "op": "like", "value": 1}]})).is_err());
        assert!(Query::from_json(&serde_json::json!({"aggregate": "sum"})).is_err());
        assert!(Query::from_json(&serde_json::json!({"limit": 0})).is_err());
        assert!(q(serde_json::json!({"header_row": 40})).starts_with("ERR"));
        let pdf = Document { version: CACHE_VERSION, kind: Kind::Pdf, units: vec![], warnings: vec![] };
        assert!(query(&pdf, &Query::from_json(&serde_json::json!({})).unwrap()).is_err());
        let r = q(serde_json::json!({"limit": 2}));
        assert!(r.contains("5 of 5") && r.contains("... 3 more matching rows"), "{r}");
        assert_eq!(numbers::parse("1,234.5").map(|n| n.value(Style::Unknown).0), Some(1234.5));
        assert_eq!(numbers::parse("¥5,000").map(|n| n.value(Style::Unknown).0), Some(5000.0));
        assert_eq!(numbers::parse("12%").map(|n| n.value(Style::Unknown).0), Some(12.0));
        assert_eq!(numbers::parse("n/a").map(|n| n.value(Style::Unknown).0), None);
        assert_eq!(numbers::parse("TRUE").map(|n| n.value(Style::Unknown).0), None);
    }

    fn zip_parts(parts: &[(&str, &str)]) -> Vec<u8> {
        xlsx(parts)
    }

    const W_NS: &str = r#"xmlns:w="w" xmlns:mc="mc""#;

    fn docx_bytes() -> Vec<u8> {
        let styles = r#"<w:styles xmlns:w="w"><w:style w:styleId="Heading1"><w:name w:val="heading 1"/></w:style><w:style w:styleId="2"><w:name w:val="見出し 2"/></w:style><w:style w:styleId="Body"><w:name w:val="Normal"/></w:style></w:styles>"#;
        let doc = format!(
            r#"<w:document {W_NS}><w:body>
<w:p><w:r><w:t>Cover text before any heading</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Overview</w:t></w:r></w:p>
<w:p><w:pPr><w:tabs><w:tab w:val="left"/></w:tabs></w:pPr><w:r><w:t>Orders are</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve"> kept for 30 days &amp; then archived.</w:t></w:r><w:del><w:r><w:delText>deleted text</w:delText></w:r></w:del></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Status</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Meaning</w:t></w:r></w:p><w:p><w:r><w:t>of status</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>PAID</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>done | ok</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:p><w:pPr><w:pStyle w:val="2"/></w:pPr><w:r><w:t>Refund rules</w:t></w:r></w:p>
<mc:AlternateContent><mc:Choice><w:p><w:r><w:t>Refund within 14 days</w:t></w:r></w:p></mc:Choice><mc:Fallback><w:p><w:r><w:t>DUPLICATE FALLBACK</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent>
<w:p><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Appendix</w:t></w:r></w:p>
</w:body></w:document>"#
        );
        zip_parts(&[("word/document.xml", &doc), ("word/styles.xml", styles)])
    }

    #[test]
    fn docx_is_cut_at_headings_with_tables_and_without_fallbacks_or_deleted_text() {
        let d = parse_docx(&docx_bytes()).unwrap();
        let names: Vec<&str> = d.units.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["(start of document)", "Overview", "Refund rules", "Appendix"]);
        assert_eq!(d.units[0].lines[0].1, "Cover text before any heading");
        let ov: Vec<&str> = d.units[1].lines.iter().map(|l| l.1.as_str()).collect();
        assert_eq!(ov[0], "# Overview");
        assert_eq!(ov[1], "Orders are kept for 30 days & then archived.", "tab inside a run is a space, pPr tabs are ignored, deleted text is dropped");
        assert_eq!(ov[2], "| Status | Meaning of status |");
        assert_eq!(ov[3], "| PAID | done ¦ ok |", "a pipe inside a cell is replaced");
        let rr: Vec<&str> = d.units[2].lines.iter().map(|l| l.1.as_str()).collect();
        assert_eq!(rr, ["## Refund rules", "Refund within 14 days"], "Japanese style name and no fallback duplicate");
        assert_eq!(d.units[3].lines[0].1, "# Appendix", "outline level makes a heading");
        let out = outline(&d, "spec.docx");
        assert!(out.contains("4 section(s)") && out.contains("2. Overview: 4 lines"), "{out}");
        let r = read(&d, Some("Refund rules"), None, None).unwrap();
        assert!(r.contains("--- section 3: Refund rules ---") && r.contains("Refund within 14 days"), "{r}");
        let r = read(&d, Some("2-3"), None, None).unwrap();
        assert!(r.contains("PAID") && r.contains("Refund within"), "{r}");
        assert!(read(&d, Some("9"), None, None).is_err() && read(&d, Some("1-9"), None, None).is_ok());
        assert!(read(&d, Some("nope"), None, None).is_err());
        let mut hits = vec![];
        let m = Matcher::new("paid", false).unwrap();
        search_into(&d, "spec.docx", &m, &mut hits, 10);
        assert_eq!(hits, ["spec.docx › section 2 \"Overview\" › line 4: | PAID | done ¦ ok |"]);
    }

    #[test]
    fn a_long_docx_section_is_split_in_parts() {
        let mut body = String::from(r#"<w:document xmlns:w="w"><w:body>"#);
        for i in 0..450 {
            body.push_str(&format!("<w:p><w:r><w:t>line {i}</w:t></w:r></w:p>"));
        }
        body.push_str("</w:body></w:document>");
        let d = parse_docx(&zip_parts(&[("word/document.xml", &body)])).unwrap();
        let names: Vec<&str> = d.units.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["(start of document)", "(start of document) (cont. 2)", "(start of document) (cont. 3)"]);
        assert_eq!(d.units[2].lines.len(), 50);
        assert!(parse_docx(&zip_parts(&[("x", "y")])).is_err());
    }

    #[test]
    fn pptx_gives_slides_in_presentation_order_with_tables_notes_and_hidden_flag() {
        let pres = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId1"/></p:sldIdLst></p:presentation>"#;
        let rels = r#"<Relationships><Relationship Id="rId1" Target="slides/slide1.xml"/><Relationship Id="rId2" Target="slides/slide2.xml"/></Relationships>"#;
        let s1 = r#"<p:sld xmlns:p="p" xmlns:a="a" show="0"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Second in order</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
        let s2 = r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Q3 </a:t></a:r><a:r><a:t>results</a:t></a:r></a:p><a:p><a:fld type="slidenum"><a:t>2</a:t></a:fld></a:p></p:txBody></p:sp>
<p:graphicFrame><a:tbl><a:tr><a:tc><a:txBody><a:p><a:r><a:t>Region</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>Sales</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></p:graphicFrame></p:spTree></p:cSld></p:sld>"#;
        let s2rels = r#"<Relationships><Relationship Id="r1" Type="http://x/relationships/notesSlide" Target="../notesSlides/notesSlide2.xml"/></Relationships>"#;
        let notes = r#"<p:notes xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>Mention the refund policy</a:t></a:r></a:p><a:p><a:r><a:t>7</a:t></a:r></a:p></p:notes>"#;
        let bytes = zip_parts(&[("ppt/presentation.xml", pres), ("ppt/_rels/presentation.xml.rels", rels), ("ppt/slides/slide1.xml", s1), ("ppt/slides/slide2.xml", s2), ("ppt/slides/_rels/slide2.xml.rels", s2rels), ("ppt/notesSlides/notesSlide2.xml", notes)]);
        let d = parse_pptx(&bytes).unwrap();
        assert_eq!(d.units.len(), 2);
        let first: Vec<&str> = d.units[0].lines.iter().map(|l| l.1.as_str()).collect();
        assert_eq!(first, ["Q3 results", "| Region | Sales |", "[notes] Mention the refund policy"], "presentation order, slide number field and a bare number in the notes skipped");
        assert!(d.units[1].hidden && d.units[1].lines[0].1 == "Second in order");
        let out = outline(&d, "deck.pptx");
        assert!(out.contains("2 slide(s)") && out.contains("slide 2 (hidden)"), "{out}");
        assert!(read(&d, Some("1"), None, None).unwrap().contains("--- slide 1 ---"));
        let mut hits = vec![];
        search_into(&d, "deck.pptx", &Matcher::new("refund", false).unwrap(), &mut hits, 5);
        assert_eq!(hits, ["deck.pptx › slide 1 line 3: [notes] Mention the refund policy"]);
        // Without a slide list in the presentation the slide files are taken by number.
        let bare = parse_pptx(&zip_parts(&[("ppt/presentation.xml", "<p/>"), ("ppt/slides/slide10.xml", s1), ("ppt/slides/slide2.xml", s2)])).unwrap();
        assert_eq!(bare.units[0].lines[0].1, "Q3 results");
    }

    #[test]
    fn csv_handles_quotes_delimiters_and_encodings_and_can_be_queried() {
        let text = "Name,Amount,Note\r\n\"Acme, Ltd\",\"1,200\",\"said \"\"hi\"\"\"\nGlobex,300,\"two\nlines\"\n\n,,\nlast,5,x|y\n";
        let d = parse_csv(text.as_bytes(), false).unwrap();
        let rows: Vec<&str> = d.units[0].lines.iter().map(|l| l.1.as_str()).collect();
        assert_eq!(rows, ["R1 | Name | Amount | Note", "R2 | Acme, Ltd | 1,200 | said \"hi\"", "R3 | Globex | 300 | two lines", "R6 | last | 5 | x¦y"], "quotes, doubled quotes, a newline inside quotes, a blank record skipped (row numbers kept)");
        assert!(outline(&d, "a.csv").contains("CSV table") && outline(&d, "a.csv").contains("columns A..C"));
        let r = query(&d, &Query { sheet: None, header_row: None, conds: vec![], select: vec![], group_by: None, agg: Agg::Sum, agg_column: Some("Amount".into()), limit: 20, include_total_rows: false });
        assert!(r.is_ok(), "{r:?}");
        assert!(r.unwrap().contains("1505"), "sum of 1,200 + 300 + 5");
        // semicolon and tab
        assert_eq!(sniff_delimiter("a;b;c\n1;2;3\n"), ';');
        assert_eq!(sniff_delimiter("a\tb\n1\t2\n"), '\t');
        assert_eq!(sniff_delimiter("\"a;b\",c\n"), ',');
        let t = parse_csv(b"a\tb\n1\t2\n", true).unwrap();
        assert_eq!(t.units[0].lines[1].1, "R2 | 1 | 2");
        // UTF-8 BOM, UTF-16 and Shift_JIS
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("名前,金額\n山田,100\n".as_bytes());
        assert_eq!(parse_csv(&bom, false).unwrap().units[0].lines[1].1, "R2 | 山田 | 100");
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("名前,金額\n山田,100\n");
        let d = parse_csv(&sjis, false).unwrap();
        assert_eq!(d.units[0].lines[1].1, "R2 | 山田 | 100");
        assert!(d.warnings.iter().any(|w| w.contains("Shift_JIS")));
        let u16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("a,b\n1,2\n".encode_utf16().flat_map(|c| c.to_le_bytes())).collect();
        assert_eq!(parse_csv(&u16, false).unwrap().units[0].lines[1].1, "R2 | 1 | 2");
        assert!(parse_csv(b"", false).unwrap().units[0].lines.is_empty());
    }

    fn cells_xml(rows: &[&[&str]], extra: &str) -> Vec<u8> {
        let mut data = String::new();
        for (i, row) in rows.iter().enumerate() {
            data += &format!("<row r=\"{}\">", i + 1);
            for (j, v) in row.iter().enumerate() {
                let at = format!("{}{}", col_letters(j as u32 + 1), i + 1);
                if let Some(n) = v.strip_prefix('#') {
                    data += &format!("<c r=\"{at}\"><v>{n}</v></c>");
                } else if !v.is_empty() {
                    data += &format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{v}</t></is></c>");
                }
            }
            data += "</row>";
        }
        zip_parts(&[
            ("xl/workbook.xml", "<workbook xmlns:r=\"r\"><sheets><sheet name=\"S\" r:id=\"rId1\"/></sheets></workbook>"),
            ("xl/_rels/workbook.xml.rels", "<Relationships><Relationship Id=\"rId1\" Target=\"s.xml\"/></Relationships>"),
            ("xl/s.xml", &format!("<worksheet><sheetData>{data}</sheetData>{extra}</worksheet>")),
        ])
    }

    fn ask(d: &Document, v: serde_json::Value) -> String {
        query(d, &Query::from_json(&v).unwrap()).unwrap()
    }

    #[test]
    fn amounts_typed_as_text_are_summed_by_their_separators_and_the_reading_is_stated() {
        let d = parse_xlsx(&cells_xml(&[&["Khoản", "Tiền"], &["a", "1.200"], &["b", "1,5"], &["c", "2.500.000"], &["d", "#1.125"]], "")).unwrap();
        let sum = ask(&d, serde_json::json!({"aggregate": "sum", "aggregate_column": "Tiền"}));
        assert!(sum.contains("result sum of Tiền: 2501202.625"), "1200 + 1.5 + 2500000 + the numeric cell 1.125: {sum}");
        assert!(sum.contains("'.' for thousands and ',' for decimals"), "{sum}");
        // Nothing in the column says which mark is the decimal one: the guess is reported.
        let d = parse_xlsx(&cells_xml(&[&["Tiền"], &["1.200"], &["3.400"]], "")).unwrap();
        let sum = ask(&d, serde_json::json!({"aggregate": "sum", "aggregate_column": "Tiền"}));
        assert!(sum.contains("4600") && sum.contains("warning: 2 value(s)") && sum.contains("thousands or decimals"), "{sum}");
        let hit = ask(&d, serde_json::json!({"where": [{"column": "Tiền", "op": "gt", "value": 2000}]}));
        assert!(hit.contains("1 of 2") && hit.contains("3.400"), "{hit}");
    }

    #[test]
    fn merged_cells_belong_to_every_row_of_the_group_and_total_lines_are_not_added_twice() {
        let merge = "<mergeCells><mergeCell ref=\"A2:A3\"/><mergeCell ref=\"C2:C3\"/></mergeCells>";
        let d = parse_xlsx(&cells_xml(&[&["Vùng", "Tiền", "Phí"], &["Bắc", "#10", "#7"], &["", "#20", ""], &["Nam", "#5", "#1"], &["Tổng cộng", "#35", "#8"]], merge)).unwrap();
        let by = ask(&d, serde_json::json!({"group_by": "Vùng", "aggregate": "sum", "aggregate_column": "Tiền"}));
        assert!(by.contains("Bắc: 30") && by.contains("Nam: 5") && by.contains("total sum of Tiền: 35") && !by.contains("(empty)"), "{by}");
        assert!(by.contains("look like a total line") && by.contains("R5"), "{by}");
        let fee = ask(&d, serde_json::json!({"aggregate": "sum", "aggregate_column": "Phí"}));
        assert!(fee.contains("result sum of Phí: 8") && fee.contains("share a merged amount cell"), "a merged amount counts once: {fee}");
        let north = ask(&d, serde_json::json!({"where": [{"column": "Vùng", "op": "eq", "value": "Bắc"}], "aggregate": "count"}));
        assert!(north.contains("2 of 4"), "{north}");
        let all = ask(&d, serde_json::json!({"aggregate": "sum", "aggregate_column": "Tiền", "include_total_rows": true}));
        assert!(all.contains("result sum of Tiền: 70"), "{all}");
        assert!(read(&d, None, None, None).unwrap().contains("merged cells (the value is in the first cell of each): A2:A3, C2:C3"));
    }

    const CHART: &str = r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Doanh thu</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:barChart><c:ser><c:tx><c:strRef><c:f>x</c:f><c:strCache><c:pt idx="0"><c:v>2025</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:strCache><c:pt idx="0"><c:v>Q1</c:v></c:pt><c:pt idx="1"><c:v>Q2</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:pt idx="0"><c:v>410</c:v></c:pt><c:pt idx="1"><c:v>520</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:barChart><c:valAx><c:title><c:tx><c:rich><a:p><a:r><a:t>triệu</a:t></a:r></a:p></c:rich></c:tx></c:title></c:valAx></c:plotArea></c:chart></c:chartSpace>"#;

    #[test]
    fn chart_figures_are_read_from_slides_and_documents() {
        assert_eq!(chart_xml(CHART.as_bytes()), ["[chart] Doanh thu", "[chart] 2025: Q1=410; Q2=520"]);
        let rels = r#"<Relationships><Relationship Id="r1" Type="http://x/relationships/chart" Target="../charts/chart1.xml"/></Relationships>"#;
        let slide = r#"<p:sld xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>Kết quả</a:t></a:r></a:p></p:sld>"#;
        let d = parse_pptx(&zip_parts(&[("ppt/presentation.xml", "<p/>"), ("ppt/slides/slide1.xml", slide), ("ppt/slides/_rels/slide1.xml.rels", rels), ("ppt/charts/chart1.xml", CHART)])).unwrap();
        assert!(read(&d, Some("1"), None, None).unwrap().contains("[chart] 2025: Q1=410; Q2=520"));
        let rels = r#"<Relationships><Relationship Id="r1" Type="http://x/relationships/chart" Target="charts/chart1.xml"/></Relationships>"#;
        let body = r#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>"#;
        let d = parse_docx(&zip_parts(&[("word/document.xml", body), ("word/_rels/document.xml.rels", rels), ("word/charts/chart1.xml", CHART)])).unwrap();
        assert!(d.units.iter().any(|u| u.name == "(charts)" && u.lines.iter().any(|l| l.1.contains("Q2=520"))));
    }

    #[test]
    fn word_headers_footers_footnotes_and_comments_are_read_after_the_body() {
        let w = |root: &str, text: &str| format!(r#"<w:{root} xmlns:w="w"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:{root}>"#);
        let body = r#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>Body text</w:t></w:r></w:p></w:body></w:document>"#;
        let comments = r#"<w:comments xmlns:w="w"><w:comment w:author="Lan"><w:p><w:r><w:t>Fix this &amp; that</w:t></w:r></w:p></w:comment></w:comments>"#;
        let d = parse_docx(&zip_parts(&[("word/document.xml", body), ("word/header1.xml", &w("hdr", "CONFIDENTIAL")), ("word/header2.xml", &w("hdr", "CONFIDENTIAL")), ("word/footer1.xml", &w("ftr", "Version 3")), ("word/footnotes.xml", &w("footnotes", "See annex")), ("word/comments.xml", comments)])).unwrap();
        let names: Vec<&str> = d.units.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["(start of document)", "(headers and footers)", "(footnotes)", "(comments)"]);
        let lines: Vec<&str> = d.units.iter().skip(1).flat_map(|u| u.lines.iter().map(|l| l.1.as_str())).collect();
        assert_eq!(lines, ["[footer] Version 3", "[header] CONFIDENTIAL", "[footnote] See annex", "[comment by Lan] Fix this & that"]);
    }

    #[test]
    fn office_and_csv_files_are_recognised_by_extension() {
        for (f, k) in [("a.docx", Kind::Docx), ("a.PPTX", Kind::Pptx), ("a.csv", Kind::Csv), ("a.tsv", Kind::Csv), ("a.xlsx", Kind::Xlsx)] {
            assert_eq!(kind_of(Path::new(f)).unwrap(), k, "{f}");
        }
        assert!(kind_of(Path::new("a.doc")).unwrap_err().message.contains(".docx"));
        assert!(kind_of(Path::new("a.txt")).is_err());
    }
}
