//! Changing text in a `.docx` or `.pptx` and cells in a `.xlsx` in place. Only the XML of the part that changes is rewritten,
//! byte for byte around the edit; every other part of the package is copied as it is, so images and styling stay.
//! After building the new file it is read again and compared: only the approved places may differ.

use crate::docs::col_letters;
use crate::error::{err, CmdResult};
use crate::model::ErrorCode;
use chrono::NaiveDate;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read, Write};
use std::ops::Range;

/// Largest document that is edited: what a checkpoint can still copy.
pub const MAX_OFFICE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PART_BYTES: u64 = 100 * 1024 * 1024;

/// One place that changes, for the approval card.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub place: String,
    pub before: String,
    pub after: String,
}

pub struct Edited {
    pub bytes: Vec<u8>,
    pub changes: Vec<Change>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    Empty,
    Bool(bool),
    Number(String),
    Text(String),
    Formula(String),
}

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

fn bad(msg: impl Into<String>) -> crate::model::CommandError {
    err(ErrorCode::EParse, msg.into())
}

fn open(bytes: &[u8]) -> CmdResult<Zip<'_>> {
    let ar = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| bad(format!("not a readable Office file (protected with a password?): {e}")))?;
    if ar.file_names().flatten().any(|n| n.starts_with("_xmlsignatures/")) {
        return Err(bad("the file is digitally signed; editing it would break the signature"));
    }
    Ok(ar)
}

fn part(ar: &mut Zip, name: &str) -> CmdResult<Option<String>> {
    let Ok(f) = ar.by_name(name) else { return Ok(None) };
    let mut buf = Vec::new();
    f.take(MAX_PART_BYTES + 1).read_to_end(&mut buf).map_err(|e| bad(format!("cannot unpack '{name}': {e}")))?;
    if buf.len() as u64 > MAX_PART_BYTES {
        return Err(err(ErrorCode::ELimit, format!("'{name}' is too large to edit")));
    }
    String::from_utf8(buf).map(Some).map_err(|_| bad(format!("'{name}' is not UTF-8")))
}

/// A new package: the parts in `changed` replaced (or dropped, for `None`), all others copied without recompression.
fn repack(bytes: &[u8], changed: &HashMap<String, Option<String>>) -> CmdResult<Vec<u8>> {
    let mut ar = open(bytes)?;
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let wr = |e: zip::result::ZipError| err(ErrorCode::EIo, format!("cannot write the new file: {e}"));
    for i in 0..ar.len() {
        let f = ar.by_index_raw(i).map_err(wr)?;
        let name = f.name().map_err(wr)?.into_owned();
        match changed.get(&name) {
            None => out.raw_copy_file(f).map_err(wr)?,
            Some(None) => {}
            Some(Some(text)) => {
                out.start_file(name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).map_err(wr)?;
                out.write_all(text.as_bytes()).map_err(|e| err(ErrorCode::EIo, format!("cannot write the new file: {e}")))?;
            }
        }
    }
    let bytes = out.finish().map_err(wr)?.into_inner();
    if bytes.len() as u64 > MAX_OFFICE_BYTES {
        return Err(err(ErrorCode::ELimit, "the edited file would be larger than 16 MiB"));
    }
    Ok(bytes)
}

// ------------------------------------------------------------------ XML with byte positions

/// An element and where it sits in its part.
#[derive(Debug, Clone)]
struct Node {
    /// Full name, with its prefix.
    name: String,
    attrs: Vec<(String, String)>,
    /// From `<` of the start tag to `>` of the end tag.
    span: Range<usize>,
    /// Between the two tags; empty for `<x/>`.
    inner: Range<usize>,
    text: String,
    children: Vec<Node>,
}

impl Node {
    fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or("")
    }
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.0 == name).map(|a| a.1.as_str())
    }
    fn child(&self, local: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.local() == local)
    }
    /// `x:` of this element's name, or nothing.
    fn prefix(&self) -> &str {
        &self.name[..self.name.len() - self.local().len()]
    }
}

const MAX_NODES: usize = 3_000_000;
const MAX_DEPTH: usize = 200;

fn start_node(e: &BytesStart, at: usize) -> CmdResult<Node> {
    let mut attrs = Vec::new();
    for a in e.attributes() {
        let a = a.map_err(|x| bad(format!("broken XML attribute: {x}")))?;
        let v = a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map_err(|x| bad(format!("broken XML attribute: {x}")))?;
        attrs.push((a.key.into_inner().to_string(), v.into_owned()));
    }
    Ok(Node { name: e.name().into_inner().to_string(), attrs, span: at..at, inner: at..at, text: String::new(), children: Vec::new() })
}

/// The root element of a part.
fn tree(xml: &str) -> CmdResult<Node> {
    let mut rd = Reader::from_reader(xml.as_bytes());
    // The reader does not count a byte order mark it skips.
    let skip = if xml.starts_with('\u{feff}') { 3 } else { 0 };
    let mut stack = vec![Node { name: String::new(), attrs: vec![], span: 0..0, inner: 0..0, text: String::new(), children: vec![] }];
    let mut count = 0usize;
    loop {
        let at = rd.buffer_position() as usize + skip;
        let ev = rd.read_event().map_err(|e| bad(format!("broken XML: {e}")))?;
        let end = rd.buffer_position() as usize + skip;
        match ev {
            Event::Start(e) => {
                count += 1;
                if count > MAX_NODES || stack.len() > MAX_DEPTH {
                    return Err(err(ErrorCode::ELimit, "the document is too large or too deeply nested to edit"));
                }
                let mut n = start_node(&e, at)?;
                n.inner = end..end;
                stack.push(n);
            }
            Event::Empty(e) => {
                count += 1;
                let mut n = start_node(&e, at)?;
                n.span = at..end;
                n.inner = end..end;
                stack.last_mut().ok_or_else(|| bad("broken XML"))?.children.push(n);
            }
            Event::End(_) => {
                let mut n = stack.pop().ok_or_else(|| bad("broken XML"))?;
                n.span.end = end;
                n.inner.end = at;
                stack.last_mut().ok_or_else(|| bad("broken XML"))?.children.push(n);
            }
            Event::Text(t) => stack.last_mut().ok_or_else(|| bad("broken XML"))?.text.push_str(&t.xml10_content()),
            Event::CData(t) => stack.last_mut().ok_or_else(|| bad("broken XML"))?.text.push_str(&t),
            Event::GeneralRef(r) => {
                let s = if r.is_char_ref() { r.resolve_char_ref().ok().flatten().map(|c| c.to_string()) } else { quick_xml::escape::resolve_predefined_entity(&r).map(str::to_string) };
                stack.last_mut().ok_or_else(|| bad("broken XML"))?.text.push_str(&s.ok_or_else(|| bad("unknown XML entity"))?);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut top = stack.pop().filter(|_| stack.is_empty()).ok_or_else(|| bad("broken XML"))?;
    top.children.pop().ok_or_else(|| bad("empty XML part"))
}

/// Replaces byte ranges, which must not overlap. An empty range inserts.
fn splice(xml: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    let mut out = String::with_capacity(xml.len());
    let mut at = 0;
    for (r, text) in edits {
        out.push_str(&xml[at..r.start]);
        out.push_str(&text);
        at = r.end;
    }
    out.push_str(&xml[at..]);
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn check_chars(s: &str, what: &str) -> CmdResult<()> {
    if s.chars().any(|c| (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')) {
        return Err(bad(format!("{what} holds a control character a document cannot store")));
    }
    Ok(())
}

// ------------------------------------------------------------------ docx

#[derive(Default)]
struct Para {
    /// The text as read: tabs and line breaks are `\t` and `\n`.
    text: String,
    /// The `w:t` elements: where their text lies in `text`, and their place in the XML.
    runs: Vec<(Range<usize>, Range<usize>, String)>,
    /// Why nothing in this paragraph may be changed.
    locked: Option<&'static str>,
}

fn paragraphs(node: &Node, cur: Option<usize>, tracked: bool, out: &mut Vec<Para>) {
    let mut cur = cur;
    let mut tracked = tracked;
    if node.name == "w:p" {
        out.push(Para::default());
        cur = Some(out.len() - 1);
    }
    let change = matches!(node.name.as_str(), "w:ins" | "w:del" | "w:moveFrom" | "w:moveTo");
    tracked |= change;
    if let Some(i) = cur {
        if tracked {
            out[i].locked = Some("it has tracked changes (accept or reject them in Word first)");
        }
        match node.name.as_str() {
            "w:fldChar" | "w:fldSimple" | "w:instrText" => {
                out[i].locked.get_or_insert("it holds a field (a date, page number or reference that Word fills in)");
            }
            "w:t" => {
                let p = &mut out[i];
                let from = p.text.len();
                p.text.push_str(&node.text);
                p.runs.push((from..p.text.len(), node.span.clone(), node.name.clone()));
            }
            "w:tab" if !node.attrs.iter().any(|a| a.0 == "w:pos") => out[i].text.push('\t'),
            "w:br" | "w:cr" => out[i].text.push('\n'),
            _ => {}
        }
    }
    for c in &node.children {
        paragraphs(c, cur, tracked, out);
    }
}

fn docx_paragraphs(xml: &str) -> CmdResult<Vec<Para>> {
    let mut out = Vec::new();
    paragraphs(&tree(xml)?, None, false, &mut out);
    Ok(out)
}

/// Byte ranges of a part and the XML that goes there.
type XmlEdits = Vec<(Range<usize>, String)>;

/// The XML changes that put `new` where `old` starts (at byte `start` of this paragraph), and the paragraph's new text.
/// The new text stays in the run where `old` started, so it takes that run's formatting.
fn replace_at(p: &Para, start: usize, old: &str, new: &str, attrs: &str) -> Result<(XmlEdits, String), String> {
    if let Some(why) = p.locked {
        return Err(format!("this paragraph cannot be changed: {why}"));
    }
    let end = start + old.len();
    let touched: Vec<_> = p.runs.iter().filter(|(r, _, _)| r.start < end && r.end > start).collect();
    let (Some(first), Some(last)) = (touched.first(), touched.last()) else {
        return Err("'old' is not ordinary text".into());
    };
    let mut changes = Vec::new();
    for (k, (_, span, name)) in touched.iter().enumerate() {
        let mut text = String::new();
        if k == 0 {
            text.push_str(&p.text[first.0.start..start]);
            text.push_str(new);
        }
        if k + 1 == touched.len() {
            text.push_str(&p.text[end..last.0.end.max(end)]);
        }
        changes.push((span.clone(), format!("<{name}{attrs}>{}</{name}>", escape(&text))));
    }
    Ok((changes, format!("{}{new}{}", &p.text[..start], &p.text[end..])))
}

/// Replaces each `old` by `new` inside one paragraph or table cell of the body. `old` must occur exactly once in the
/// document as left by the edits before it. The new text takes the formatting of where `old` starts.
pub fn docx_replace(bytes: &[u8], edits: &[(String, String)]) -> CmdResult<Edited> {
    const DOC: &str = "word/document.xml";
    let mut ar = open(bytes)?;
    let mut xml = part(&mut ar, DOC)?.ok_or_else(|| bad("not a Word document: word/document.xml is missing"))?;
    drop(ar);
    let original: Vec<String> = docx_paragraphs(&xml)?.into_iter().map(|p| p.text).collect();
    let mut expected = original.clone();
    for (n, (old, new)) in edits.iter().enumerate() {
        let at = |m: String| bad(format!("edit #{} of {}: {m}", n + 1, edits.len()));
        if old.is_empty() {
            return Err(at("'old' must not be empty".into()));
        }
        check_chars(new, "'new'")?;
        if old.contains(['\n', '\t']) || new.contains(['\n', '\t', '\r']) {
            return Err(at("an edit stays inside one paragraph or table cell: no line breaks or tabs".into()));
        }
        let paras = docx_paragraphs(&xml)?;
        let hits: Vec<(usize, usize)> = paras.iter().enumerate().flat_map(|(i, p)| p.text.match_indices(old.as_str()).map(move |(at, _)| (i, at))).collect();
        let (pi, start) = match hits[..] {
            [] => return Err(err(ErrorCode::EOldNotFound, format!("edit #{}: 'old' was not found in the body text (copy it from doc_read, within one paragraph or table cell; headers, footers, notes and comments cannot be edited)", n + 1))),
            [one] => one,
            _ => return Err(err(ErrorCode::EOldNotUnique, format!("edit #{}: 'old' matches {} places; include more of the sentence", n + 1, hits.len()))),
        };
        let (changes, after) = replace_at(&paras[pi], start, old, new, " xml:space=\"preserve\"").map_err(at)?;
        expected[pi] = after;
        xml = splice(&xml, changes);
    }
    // Read back: exactly the planned paragraphs differ.
    let after: Vec<String> = docx_paragraphs(&xml)?.into_iter().map(|p| p.text).collect();
    if after != expected {
        return Err(bad("the edited document did not come out as planned; nothing was changed"));
    }
    let changes = original.iter().zip(&after).enumerate().filter(|(_, (a, b))| a != b).map(|(i, (a, b))| Change { place: format!("paragraph {}", i + 1), before: a.clone(), after: b.clone() }).collect();
    let bytes = repack(bytes, &HashMap::from([(DOC.to_string(), Some(xml))]))?;
    Ok(Edited { bytes, changes, notes: Vec::new() })
}

// ------------------------------------------------------------------ pptx

/// One replacement on a presentation: on the given slide (1-based, hidden slides counted), or anywhere.
pub type SlideEdit = (Option<u32>, String, String);

/// Paragraphs of a slide or notes page. A newer-format block holds the same text twice (`mc:Choice` and
/// `mc:Fallback`); only one copy is read, and it is not changed, because the other copy would keep the old text.
fn slide_paragraphs(node: &Node, cur: Option<usize>, alternate: bool, out: &mut Vec<Para>) {
    let mut cur = cur;
    if node.name == "mc:Fallback" {
        return;
    }
    let alternate = alternate || node.name == "mc:AlternateContent";
    if node.name == "a:p" {
        out.push(Para { locked: alternate.then_some("it is in a block that PowerPoint stores twice; change it in PowerPoint"), ..Para::default() });
        cur = Some(out.len() - 1);
    }
    if let Some(i) = cur {
        match node.name.as_str() {
            "a:fld" => {
                out[i].locked.get_or_insert("it holds a field (a date or slide number that PowerPoint fills in)");
            }
            "a:t" => {
                let p = &mut out[i];
                let from = p.text.len();
                p.text.push_str(&node.text);
                p.runs.push((from..p.text.len(), node.span.clone(), node.name.clone()));
            }
            "a:br" => out[i].text.push('\n'),
            _ => {}
        }
    }
    for c in &node.children {
        slide_paragraphs(c, cur, alternate, out);
    }
}

/// A slide or its notes page.
struct Page {
    slide: u32,
    notes: bool,
    path: String,
    xml: String,
    paras: Vec<Para>,
    original: Vec<String>,
}

impl Page {
    fn place(&self) -> String {
        format!("slide {}{}", self.slide, if self.notes { " notes" } else { "" })
    }
}

fn read_paragraphs(xml: &str) -> CmdResult<Vec<Para>> {
    let mut out = Vec::new();
    slide_paragraphs(&tree(xml)?, None, false, &mut out);
    Ok(out)
}

/// The slides in the order the presentation shows them, each followed by its notes page.
fn pages(ar: &mut Zip) -> CmdResult<Vec<Page>> {
    let pres = part(ar, "ppt/presentation.xml")?.ok_or_else(|| bad("not a PowerPoint file: ppt/presentation.xml is missing"))?;
    let rels = tree(&part(ar, "ppt/_rels/presentation.xml.rels")?.ok_or_else(|| bad("the presentation has no relationships"))?)?;
    let pres = tree(&pres)?;
    let ids = pres.child("sldIdLst").map(|l| l.children.as_slice()).unwrap_or_default();
    let mut out = Vec::new();
    let mut total = 0u64;
    for (i, id) in ids.iter().enumerate() {
        let rid = id.attrs.iter().find(|a| a.0.ends_with(":id")).map(|a| a.1.as_str()).unwrap_or("");
        let Some(target) = rels.children.iter().find(|r| r.attr("Id") == Some(rid)).and_then(|r| r.attr("Target")) else { continue };
        let path = rel_path("ppt", target);
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", &path));
        let notes = match part(ar, &format!("{dir}/_rels/{file}.rels"))? {
            Some(x) => tree(&x)?.children.iter().find(|r| r.attr("Type").is_some_and(|t| t.ends_with("/notesSlide"))).and_then(|r| r.attr("Target")).map(|t| rel_path(dir, t)),
            None => None,
        };
        for (path, is_notes) in std::iter::once((path, false)).chain(notes.map(|n| (n, true))) {
            let Some(xml) = part(ar, &path)? else { continue };
            total += xml.len() as u64;
            if total > MAX_PART_BYTES {
                return Err(err(ErrorCode::ELimit, "the presentation is too large to edit"));
            }
            let paras = read_paragraphs(&xml)?;
            let original = paras.iter().map(|p| p.text.clone()).collect();
            out.push(Page { slide: i as u32 + 1, notes: is_notes, path, xml, paras, original });
        }
    }
    Ok(out)
}

/// Replaces each `old` by `new` inside one paragraph or table cell of a slide or of its speaker notes. `old` must occur
/// exactly once (on the slide, when one is given) as left by the edits before it.
pub fn pptx_replace(bytes: &[u8], edits: &[SlideEdit]) -> CmdResult<Edited> {
    let mut ar = open(bytes)?;
    let mut pages = pages(&mut ar)?;
    drop(ar);
    for (n, (slide, old, new)) in edits.iter().enumerate() {
        let at = |m: String| bad(format!("edit #{} of {}: {m}", n + 1, edits.len()));
        if old.is_empty() {
            return Err(at("'old' must not be empty".into()));
        }
        check_chars(new, "'new'")?;
        if old.contains(['\n', '\t']) || new.contains(['\n', '\t', '\r']) {
            return Err(at("an edit stays inside one paragraph or table cell: no line breaks or tabs".into()));
        }
        if let Some(s) = slide {
            if !pages.iter().any(|p| p.slide == *s) {
                return Err(at(format!("there is no slide {s}")));
            }
        }
        let mut hits: Vec<(usize, usize, usize)> = Vec::new();
        for (k, page) in pages.iter().enumerate().filter(|(_, p)| slide.is_none_or(|s| p.slide == s)) {
            for (i, para) in page.paras.iter().enumerate() {
                hits.extend(para.text.match_indices(old.as_str()).map(|(from, _)| (k, i, from)));
            }
        }
        let (k, i, from) = match hits[..] {
            [] => return Err(err(ErrorCode::EOldNotFound, format!("edit #{}: 'old' was not found on the slides or in their notes (copy it from doc_read, within one paragraph or table cell; charts, SmartArt and the slide master cannot be edited)", n + 1))),
            [one] => one,
            _ => {
                let mut places: Vec<String> = hits.iter().map(|h| pages[h.0].place()).collect();
                places.dedup();
                return Err(err(ErrorCode::EOldNotUnique, format!("edit #{}: 'old' matches {} places ({}); give 'slide' or include more of the sentence", n + 1, hits.len(), places.join(", "))));
            }
        };
        let page = &mut pages[k];
        let (changes, after) = replace_at(&page.paras[i], from, old, new, "").map_err(at)?;
        let mut expected: Vec<String> = page.paras.iter().map(|p| p.text.clone()).collect();
        expected[i] = after;
        page.xml = splice(&page.xml, changes);
        page.paras = read_paragraphs(&page.xml)?;
        // Read back: exactly the planned paragraph differs.
        if page.paras.iter().map(|p| &p.text).ne(expected.iter()) {
            return Err(bad("the edited presentation did not come out as planned; nothing was changed"));
        }
    }
    let mut changed = HashMap::new();
    let mut changes = Vec::new();
    for page in pages {
        let place = page.place();
        let before_count = changes.len();
        for (i, (before, after)) in page.original.iter().zip(&page.paras).enumerate() {
            if *before != after.text {
                changes.push(Change { place: format!("{place}, paragraph {}", i + 1), before: before.clone(), after: after.text.clone() });
            }
        }
        if changes.len() > before_count {
            changed.insert(page.path, Some(page.xml));
        }
    }
    let bytes = repack(bytes, &changed)?;
    Ok(Edited { bytes, changes, notes: Vec::new() })
}

// ------------------------------------------------------------------ xlsx

/// `B7` -> (column, row).
pub fn parse_cell(r: &str) -> Option<(u32, u32)> {
    let letters: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits = &r[letters.len()..];
    if letters.is_empty() || letters.len() > 3 || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let col = letters.to_ascii_uppercase().bytes().fold(0u32, |a, b| a * 26 + (b - b'A') as u32 + 1);
    let row: u32 = digits.parse().ok()?;
    (col <= 16_384 && (1..=1_048_576).contains(&row)).then_some((col, row))
}

fn range(r: &str) -> Option<(u32, u32, u32, u32)> {
    let (a, b) = r.split_once(':').unwrap_or((r, r));
    let (a, b) = (parse_cell(a)?, parse_cell(b)?);
    Some((a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)))
}

fn shared_strings(xml: &str) -> CmdResult<Vec<String>> {
    fn text(n: &Node, out: &mut String) {
        match n.local() {
            "t" => out.push_str(&n.text),
            "rPh" => {}
            _ => n.children.iter().for_each(|c| text(c, out)),
        }
    }
    Ok(tree(xml)?.children.iter().filter(|c| c.local() == "si").map(|si| {
        let mut s = String::new();
        text(si, &mut s);
        s
    }).collect())
}

/// What a cell holds, as the approval card shows it.
fn shown(c: &Node, shared: &[String]) -> String {
    if let Some(f) = c.child("f") {
        return if f.text.is_empty() { "(shared formula)".to_string() } else { format!("={}", f.text) };
    }
    let v = c.child("v").map(|v| v.text.as_str()).unwrap_or("");
    match c.attr("t") {
        Some("s") => v.parse::<usize>().ok().and_then(|i| shared.get(i)).cloned().unwrap_or_default(),
        Some("inlineStr") => {
            let mut s = String::new();
            if let Some(is) = c.child("is") {
                for n in is.children.iter() {
                    match n.local() {
                        "t" => s.push_str(&n.text),
                        "r" => s.push_str(n.child("t").map(|t| t.text.as_str()).unwrap_or("")),
                        _ => {}
                    }
                }
            }
            s
        }
        Some("b") => if v == "1" { "TRUE" } else { "FALSE" }.to_string(),
        _ => v.to_string(),
    }
}

/// Which cell formats are date formats, in the order cells refer to them.
fn date_styles(xml: &str) -> CmdResult<Vec<bool>> {
    let root = tree(xml)?;
    let custom: HashMap<u32, &str> = root
        .child("numFmts")
        .map(|n| n.children.iter().filter_map(|f| Some((f.attr("numFmtId")?.parse().ok()?, f.attr("formatCode")?))).collect())
        .unwrap_or_default();
    Ok(root
        .child("cellXfs")
        .map(|x| x.children.iter().map(|xf| {
            let id: u32 = xf.attr("numFmtId").and_then(|i| i.parse().ok()).unwrap_or(0);
            matches!(id, 14..=17 | 22 | 27..=36 | 50..=58) || custom.get(&id).is_some_and(|code| {
                let bare: String = code.split('"').step_by(2).collect::<String>().to_ascii_lowercase();
                (bare.contains('y') || bare.contains('d')) && !bare.contains('#') && !bare.contains('0')
            })
        }).collect())
        .unwrap_or_default())
}

struct Sheet {
    path: String,
    xml: String,
}

fn rel_path(base: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') { Vec::new() } else { base.split('/').collect() };
    for p in target.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

fn find_sheet(ar: &mut Zip, workbook: &Node, rels: &Node, name: &str) -> CmdResult<Sheet> {
    let sheets: Vec<&Node> = workbook.child("sheets").map(|s| s.children.iter().collect()).unwrap_or_default();
    let names = || sheets.iter().filter_map(|s| s.attr("name")).collect::<Vec<_>>().join(", ");
    let sheet = sheets.iter().find(|s| s.attr("name") == Some(name)).ok_or_else(|| err(ErrorCode::ENotFound, format!("no sheet named '{name}'; the sheets are: {}", names())))?;
    let rid = sheet.attrs.iter().find(|a| a.0.ends_with(":id")).map(|a| a.1.as_str()).unwrap_or("");
    let target = rels.children.iter().find(|r| r.attr("Id") == Some(rid)).and_then(|r| r.attr("Target")).ok_or_else(|| bad("the sheet has no part in the file"))?;
    let path = rel_path("xl", target);
    let xml = part(ar, &path)?.ok_or_else(|| bad("this sheet has no cells (a chart sheet?)"))?;
    Ok(Sheet { path, xml })
}

/// Header rows of the tables on a sheet: renaming one without its table definition corrupts the file.
fn table_headers(ar: &mut Zip, sheet_path: &str) -> CmdResult<Vec<(u32, u32, u32)>> {
    let (dir, file) = sheet_path.rsplit_once('/').unwrap_or(("", sheet_path));
    let Some(rels) = part(ar, &format!("{dir}/_rels/{file}.rels"))? else { return Ok(Vec::new()) };
    let targets: Vec<String> = tree(&rels)?.children.iter().filter(|r| r.attr("Type").is_some_and(|t| t.ends_with("/table"))).filter_map(|r| r.attr("Target")).map(|t| rel_path(dir, t)).collect();
    let mut out = Vec::new();
    for t in targets {
        if let Some(x) = part(ar, &t)? {
            let n = tree(&x)?;
            if n.attr("headerRowCount") != Some("0") {
                if let Some((c1, r1, c2, _)) = n.attr("ref").and_then(range) {
                    out.push((r1, c1, c2));
                }
            }
        }
    }
    Ok(out)
}

/// (row, column) -> (formula or value as shown, cell format).
fn cell_map(data: &Node, shared: &[String]) -> CmdResult<BTreeMap<(u32, u32), (String, Option<String>)>> {
    let mut out = BTreeMap::new();
    for row in data.children.iter().filter(|r| r.local() == "row") {
        for c in row.children.iter().filter(|c| c.local() == "c") {
            let (col, r) = c.attr("r").and_then(parse_cell).ok_or_else(|| bad("this workbook does not number its cells; open and save it in Excel first"))?;
            out.insert((r, col), (shown(c, shared), c.attr("s").map(str::to_string)));
        }
    }
    Ok(out)
}

fn serial(text: &str, date1904: bool) -> Option<i64> {
    let d = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
    let epoch = if date1904 { NaiveDate::from_ymd_opt(1904, 1, 1)? } else { NaiveDate::from_ymd_opt(1899, 12, 30)? };
    Some((d - epoch).num_days()).filter(|n| *n > 60)
}

fn cell_xml(prefix: &str, reference: &str, style: Option<&str>, value: &CellValue) -> String {
    let p = prefix;
    let s = style.map(|s| format!(" s=\"{}\"", escape(s))).unwrap_or_default();
    let head = format!("<{p}c r=\"{reference}\"{s}");
    match value {
        CellValue::Empty => format!("{head}/>"),
        CellValue::Bool(b) => format!("{head} t=\"b\"><{p}v>{}</{p}v></{p}c>", u8::from(*b)),
        CellValue::Number(n) => format!("{head}><{p}v>{n}</{p}v></{p}c>"),
        CellValue::Text(t) => format!("{head} t=\"inlineStr\"><{p}is><{p}t xml:space=\"preserve\">{}</{p}t></{p}is></{p}c>", escape(t)),
        CellValue::Formula(f) => format!("{head}><{p}f>{}</{p}f></{p}c>", escape(f)),
    }
}

/// `<x a="1"/>` or `<x a="1">…</x>` with `inner` as its content.
fn with_inner(xml: &str, n: &Node, inner: &str) -> String {
    let whole = &xml[n.span.clone()];
    if whole.ends_with("/>") && n.inner.is_empty() {
        format!("{}>{inner}</{}>", &whole[..whole.len() - 2], n.name)
    } else {
        format!("{}{inner}{}", &xml[n.span.start..n.inner.start], &xml[n.inner.end..n.span.end])
    }
}

/// Sets cells of one sheet. A formula is written without a result: Excel calculates it when the file is opened.
pub fn xlsx_set(bytes: &[u8], sheet_name: &str, cells: &[(String, CellValue)]) -> CmdResult<Edited> {
    let mut ar = open(bytes)?;
    let workbook_xml = part(&mut ar, "xl/workbook.xml")?.ok_or_else(|| bad("not a spreadsheet: xl/workbook.xml is missing"))?;
    let rels_xml = part(&mut ar, "xl/_rels/workbook.xml.rels")?.ok_or_else(|| bad("the workbook has no relationships"))?;
    let (workbook, rels) = (tree(&workbook_xml)?, tree(&rels_xml)?);
    let shared = match part(&mut ar, "xl/sharedStrings.xml")? {
        Some(x) => shared_strings(&x)?,
        None => Vec::new(),
    };
    let dates = match part(&mut ar, "xl/styles.xml")? {
        Some(x) => date_styles(&x)?,
        None => Vec::new(),
    };
    let date1904 = workbook.child("workbookPr").and_then(|w| w.attr("date1904")).is_some_and(|v| v == "1" || v == "true");
    let sheet = find_sheet(&mut ar, &workbook, &rels, sheet_name)?;
    let headers = table_headers(&mut ar, &sheet.path)?;
    let root = tree(&sheet.xml)?;
    if root.child("sheetProtection").is_some() {
        return Err(err(ErrorCode::EDenied, "this sheet is protected; unprotect it in Excel first"));
    }
    let data = root.child("sheetData").ok_or_else(|| bad("the sheet has no cell data"))?;
    let before = cell_map(data, &shared)?;
    let merged: Vec<_> = root.child("mergeCells").map(|m| m.children.iter().filter_map(|c| c.attr("ref").and_then(range)).collect()).unwrap_or_default();

    // Target cells by (row, column).
    let mut targets: BTreeMap<(u32, u32), (String, CellValue)> = BTreeMap::new();
    for (reference, value) in cells {
        let (col, row) = parse_cell(reference).ok_or_else(|| bad(format!("'{reference}' is not a cell such as B7")))?;
        let reference = format!("{}{row}", col_letters(col));
        if let CellValue::Text(t) | CellValue::Formula(t) = value {
            check_chars(t, &reference)?;
            if t.chars().count() > 32_000 {
                return Err(bad(format!("{reference}: a cell holds at most 32000 characters")));
            }
        }
        if let Some(&(c1, r1, c2, r2)) = merged.iter().find(|m| col >= m.0 && col <= m.2 && row >= m.1 && row <= m.3) {
            if (col, row) != (c1, r1) {
                return Err(bad(format!("{reference} is inside the merged area {}{r1}:{}{r2}; write its first cell {}{r1}", col_letters(c1), col_letters(c2), col_letters(c1))));
            }
        }
        if headers.iter().any(|&(r, c1, c2)| row == r && col >= c1 && col <= c2) {
            return Err(bad(format!("{reference} is a column name of a table; rename it in Excel")));
        }
        if targets.insert((row, col), (reference.clone(), value.clone())).is_some() {
            return Err(bad(format!("{reference} is given twice")));
        }
    }

    let prefix = data.prefix().to_string();
    let mut expected = before.clone();
    let mut changes = Vec::new();
    let mut lost_formula = false;
    let mut by_row: BTreeMap<u32, Vec<(u32, String, CellValue)>> = BTreeMap::new();
    for ((row, col), (reference, value)) in targets {
        by_row.entry(row).or_default().push((col, reference, value));
    }
    let rows: Vec<&Node> = data.children.iter().filter(|r| r.local() == "row").collect();
    let row_no = |r: &Node| r.attr("r").and_then(|v| v.parse::<u32>().ok()).ok_or_else(|| bad("this workbook does not number its rows; open and save it in Excel first"));
    let mut row_edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut new_rows: BTreeMap<usize, String> = BTreeMap::new();
    for (no, wanted) in by_row {
        let mut existing = None;
        let mut insert_row_at = data.inner.end;
        for r in &rows {
            let n = row_no(r)?;
            if n == no {
                existing = Some(*r);
            } else if n > no {
                insert_row_at = r.span.start;
                break;
            }
        }
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        let mut inserts: BTreeMap<usize, String> = BTreeMap::new();
        for (col, reference, value) in wanted {
            let old = existing.and_then(|r| r.children.iter().find(|c| c.attr("r").and_then(parse_cell) == Some((col, no))));
            if let Some(f) = old.and_then(|c| c.child("f")) {
                if f.attr("ref").is_some() || f.attr("t") == Some("array") {
                    return Err(bad(format!("{reference} holds a formula that other cells share; change it in Excel")));
                }
                lost_formula |= !matches!(value, CellValue::Formula(_));
            }
            let style = old.and_then(|c| c.attr("s"));
            let is_date = style.and_then(|s| s.parse::<usize>().ok()).and_then(|i| dates.get(i).copied()).unwrap_or(false);
            let value = match value {
                CellValue::Text(t) if is_date => serial(&t, date1904).map(|n| CellValue::Number(n.to_string())).unwrap_or(CellValue::Text(t)),
                v => v,
            };
            let was = old.map(|c| shown(c, &shared)).unwrap_or_default();
            let becomes = match &value {
                CellValue::Empty => String::new(),
                CellValue::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
                CellValue::Number(n) => n.clone(),
                CellValue::Text(t) => t.clone(),
                CellValue::Formula(f) => format!("={f}"),
            };
            changes.push(Change { place: format!("{sheet_name}!{reference}"), before: was, after: becomes.clone() });
            expected.insert((no, col), (becomes, style.map(str::to_string)));
            let xml = cell_xml(&prefix, &reference, style, &value);
            match old {
                Some(c) => edits.push((c.span.clone(), xml)),
                None => {
                    let at = existing.map(|r| r.children.iter().find(|c| c.attr("r").and_then(parse_cell).is_some_and(|x| x.0 > col)).map(|c| c.span.start).unwrap_or(r.inner.end)).unwrap_or(0);
                    inserts.entry(at).or_default().push_str(&xml);
                }
            }
        }
        match existing {
            Some(r) => {
                edits.extend(inserts.into_iter().map(|(at, x)| (at..at, x)));
                let base = r.inner.start;
                let inner = splice(&sheet.xml[r.inner.clone()], edits.into_iter().map(|(e, x)| (e.start - base..e.end - base, x)).collect());
                // `spans` only speeds up loading and may no longer hold.
                let mut row = with_inner(&sheet.xml, r, &inner);
                if let Some(s) = r.attr("spans") {
                    row = row.replacen(&format!(" spans=\"{s}\""), "", 1);
                }
                row_edits.push((r.span.clone(), row));
            }
            None => {
                let cells: String = inserts.into_values().collect();
                new_rows.entry(insert_row_at).or_default().push_str(&format!("<{prefix}row r=\"{no}\">{cells}</{prefix}row>"));
            }
        }
    }
    row_edits.extend(new_rows.into_iter().map(|(at, x)| (at..at, x)));
    let base = data.inner.start;
    let inner = splice(&sheet.xml[data.inner.clone()], row_edits.into_iter().map(|(e, x)| (e.start - base..e.end - base, x)).collect());
    let new_data = with_inner(&sheet.xml, data, &inner);
    let new_sheet = splice(&sheet.xml, vec![(data.span.clone(), new_data)]);

    // Read back: only the planned cells differ, and formats are kept.
    let after_root = tree(&new_sheet)?;
    let after = cell_map(after_root.child("sheetData").ok_or_else(|| bad("the sheet lost its data"))?, &shared)?;
    if after != expected {
        return Err(bad("the edited sheet did not come out as planned; nothing was changed"));
    }

    let mut changed = HashMap::from([(sheet.path.clone(), Some(new_sheet))]);
    changed.insert("xl/workbook.xml".to_string(), Some(recalculate_on_open(&workbook_xml, &workbook)?));
    // The calculation chain lists formula cells; a stale entry makes Excel repair the file. Excel rebuilds it.
    if lost_formula {
        if let Some(rel) = rels.children.iter().find(|r| r.attr("Type").is_some_and(|t| t.ends_with("/calcChain"))) {
            changed.insert(rel_path("xl", rel.attr("Target").unwrap_or("calcChain.xml")), None);
            changed.insert("xl/_rels/workbook.xml.rels".to_string(), Some(splice(&rels_xml, vec![(rel.span.clone(), String::new())])));
            if let Some(types) = part(&mut ar, "[Content_Types].xml")? {
                let root = tree(&types)?;
                let gone: Vec<_> = root.children.iter().filter(|c| c.attr("PartName").is_some_and(|p| p.ends_with("/calcChain.xml"))).map(|c| (c.span.clone(), String::new())).collect();
                changed.insert("[Content_Types].xml".to_string(), Some(splice(&types, gone)));
            }
        }
    }
    drop(ar);
    let bytes = repack(bytes, &changed)?;
    let notes = vec!["formulas are recalculated when the file is opened in Excel; until then doc_read and sheet_query show the old results of formulas that depend on these cells".to_string()];
    Ok(Edited { bytes, changes, notes })
}

/// `calcPr fullCalcOnLoad="1"` in the workbook part, so no stale result is trusted.
fn recalculate_on_open(xml: &str, root: &Node) -> CmdResult<String> {
    if let Some(calc) = root.child("calcPr") {
        if calc.attr("fullCalcOnLoad") == Some("1") {
            return Ok(xml.to_string());
        }
        let tag = &xml[calc.span.clone()];
        let tag = match calc.attr("fullCalcOnLoad") {
            Some(v) => tag.replacen(&format!("fullCalcOnLoad=\"{v}\""), "fullCalcOnLoad=\"1\"", 1),
            None => tag.replacen(&calc.name, &format!("{} fullCalcOnLoad=\"1\"", calc.name), 1),
        };
        return Ok(splice(xml, vec![(calc.span.clone(), tag)]));
    }
    let after = root.child("definedNames").or_else(|| root.child("sheets")).ok_or_else(|| bad("the workbook lists no sheets"))?;
    let at = after.span.end;
    Ok(splice(xml, vec![(at..at, format!("<{}calcPr fullCalcOnLoad=\"1\"/>", after.prefix()))]))
}

#[cfg(test)]
mod tests;
