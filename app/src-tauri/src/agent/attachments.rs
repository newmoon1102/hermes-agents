//! Files the user attaches to a chat message: images, PDFs and plain-text files.
//!
//! The kind is decided from the bytes, never from the name or the declared type. Images and PDFs become API blocks
//! (each preceded by a small marker block that carries the file name); text files become one text block each, after
//! the user's own text, so that the first line of the message (the chat title) is still what the user typed.

use crate::error::{err, CmdResult};
use crate::model::{Attachment, ErrorCode};
use crate::store::skill_import::decode_base64_max;
use serde_json::{json, Value};

pub const MAX_FILES: usize = 5;
pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_PDF_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 200 * 1024;
pub const MAX_OFFICE_BYTES: usize = 10 * 1024 * 1024;
/// Of the text read out of one Office file.
const MAX_OFFICE_CHARS: usize = 100_000;
/// All files of one message together (decoded). Base64 adds a third, and the whole request must stay well under the API limit.
pub const MAX_TOTAL_BYTES: usize = 12 * 1024 * 1024;

const MARKER_START: &str = "<attachment name=\"";
const TEXT_END: &str = "</attachment>";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Pdf,
    Text,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Pdf => "pdf",
            Kind::Text => "text",
        }
    }
}

/// The media type of an image by its first bytes.
fn image_type(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// A file name that is safe to show and to put inside a marker: last path segment, no control characters, quotes or angle brackets.
pub fn clean_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = base.chars().filter(|c| !c.is_control() && !matches!(c, '"' | '<' | '>')).collect();
    let s: String = s.trim().chars().take(100).collect();
    if s.is_empty() { "file".to_string() } else { s }
}

struct Checked<'a> {
    name: String,
    kind: Kind,
    media_type: &'static str,
    data: &'a str,
    text: Option<String>,
}

fn check<'a>(files: &'a [Attachment]) -> CmdResult<Vec<Checked<'a>>> {
    if files.len() > MAX_FILES {
        return Err(err(ErrorCode::ELimit, format!("at most {MAX_FILES} files per message")));
    }
    let mut total = 0usize;
    let mut out = Vec::new();
    for f in files {
        let name = clean_name(&f.name);
        let bytes = decode_base64_max(f.data_base64.trim(), MAX_IMAGE_BYTES.max(MAX_PDF_BYTES))?;
        total += bytes.len();
        if total > MAX_TOTAL_BYTES {
            return Err(err(ErrorCode::ELimit, format!("the files of one message may total at most {} MiB", MAX_TOTAL_BYTES / 1024 / 1024)));
        }
        if bytes.is_empty() {
            return Err(err(ErrorCode::EInvalidState, format!("{name} is empty")));
        }
        let (kind, media_type, text) = if let Some(mt) = image_type(&bytes) {
            if bytes.len() > MAX_IMAGE_BYTES {
                return Err(err(ErrorCode::ELimit, format!("{name}: an image may be at most {} MiB", MAX_IMAGE_BYTES / 1024 / 1024)));
            }
            (Kind::Image, mt, None)
        } else if bytes.starts_with(b"%PDF-") {
            if bytes.len() > MAX_PDF_BYTES {
                return Err(err(ErrorCode::ELimit, format!("{name}: a PDF may be at most {} MiB", MAX_PDF_BYTES / 1024 / 1024)));
            }
            (Kind::Pdf, "application/pdf", None)
        } else if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) {
            // A zip (.docx, .xlsx, .pptx) or an old Office file: its text goes in place of the file.
            if bytes.len() > MAX_OFFICE_BYTES {
                return Err(err(ErrorCode::ELimit, format!("{name}: a Word, Excel or PowerPoint file may be at most {} MiB", MAX_OFFICE_BYTES / 1024 / 1024)));
            }
            let body = crate::docs::attached_text(&name, &bytes, MAX_OFFICE_CHARS).map_err(|e| err(e.code, format!("{name}: {}", e.message)))?;
            (Kind::Text, "text/plain", Some(body))
        } else {
            if bytes.len() > MAX_TEXT_BYTES {
                return Err(err(ErrorCode::ELimit, format!("{name}: a text file may be at most {} KiB", MAX_TEXT_BYTES / 1024)));
            }
            let body = bytes.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&bytes);
            match std::str::from_utf8(body) {
                Ok(t) if !t.contains('\0') => (Kind::Text, "text/plain", Some(t.to_string())),
                _ => return Err(err(ErrorCode::EInvalidState, format!("{name}: not an image, a PDF or a UTF-8 text file"))),
            }
        };
        out.push(Checked { name, kind, media_type, data: f.data_base64.trim(), text });
    }
    Ok(out)
}

/// Validate the files without building anything (used before a run starts, so a bad file is a command error).
pub fn validate(files: &[Attachment]) -> CmdResult<()> {
    check(files).map(|_| ())
}

/// True when some file is an image or a PDF (a provider without vision cannot take it).
pub fn has_media(files: &[Attachment]) -> CmdResult<bool> {
    Ok(check(files)?.iter().any(|c| c.kind != Kind::Text))
}

/// The `content` of the user message: the plain string when nothing is attached, else an array of blocks.
pub fn build_content(text: &str, files: &[Attachment]) -> CmdResult<Value> {
    if files.is_empty() {
        return Ok(Value::String(text.to_string()));
    }
    let checked = check(files)?;
    let mut blocks: Vec<Value> = Vec::new();
    for c in checked.iter().filter(|c| c.kind != Kind::Text) {
        blocks.push(json!({"type":"text","text":format!("{MARKER_START}{}\" kind=\"{}\"/>", c.name, c.kind.as_str())}));
        let ty = if c.kind == Kind::Image { "image" } else { "document" };
        blocks.push(json!({"type":ty,"source":{"type":"base64","media_type":c.media_type,"data":c.data}}));
    }
    blocks.push(json!({"type":"text","text":text}));
    for c in checked.iter().filter(|c| c.kind == Kind::Text) {
        let body = c.text.as_deref().unwrap_or("").replace(TEXT_END, "</ attachment>");
        blocks.push(json!({"type":"text","text":format!("{MARKER_START}{}\" kind=\"text\">\n{body}\n{TEXT_END}", c.name)}));
    }
    Ok(Value::Array(blocks))
}

/// If this text block is one of the attachment blocks above: the file name and kind.
pub fn marker(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix(MARKER_START)?;
    let (name, rest) = rest.split_once("\" kind=\"")?;
    let (kind, tail) = rest.split_once('"')?;
    let ok = match kind {
        "image" | "pdf" => tail == "/>",
        "text" => tail.starts_with('>') && text.ends_with(TEXT_END),
        _ => false,
    };
    ok.then(|| (name.to_string(), kind.to_string()))
}

/// What an image or PDF block costs in tokens for the history meter (its base64 text would count as millions).
pub fn media_tokens(block: &Value) -> Option<u64> {
    let data_len = block.pointer("/source/data").and_then(|d| d.as_str()).map(|d| d.len() as u64)?;
    match block.get("type").and_then(|t| t.as_str()) {
        Some("image") => Some(1600),
        Some("document") => Some((data_len / 40).min(100_000)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(bytes: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in bytes.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            out.push(A[(n >> 18) as usize & 63] as char);
            out.push(A[(n >> 12) as usize & 63] as char);
            out.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
            out.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
        }
        out
    }
    fn att(name: &str, bytes: &[u8]) -> Attachment {
        Attachment { name: name.into(), data_base64: b64(bytes) }
    }

    #[test]
    fn an_excel_file_is_attached_as_the_text_of_its_sheets() {
        use std::io::Write;
        let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, xml) in [
            ("xl/workbook.xml", format!(r#"<workbook xmlns="{ns}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Chi phí" sheetId="1" r:id="rId1"/></sheets></workbook>"#)),
            ("xl/_rels/workbook.xml.rels", r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#.to_string()),
            ("xl/worksheets/sheet1.xml", format!(r#"<worksheet xmlns="{ns}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Máy chủ</t></is></c><c r="B1"><v>1200</v></c></row></sheetData></worksheet>"#)),
        ] {
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(xml.as_bytes()).unwrap();
        }
        let file = z.finish().unwrap().into_inner();
        let c = build_content("tóm tắt", &[att("chi phí.xlsx", &file)]).unwrap();
        let body = c[1]["text"].as_str().unwrap();
        assert!(body.contains("sheet \"Chi phí\"") && body.contains("Máy chủ | 1200"), "{body}");
        assert_eq!(marker(body), Some(("chi phí.xlsx".to_string(), "text".to_string())));
        let old = build_content("t", &[att("a.xls", &[0xd0, 0xcf, 0x11, 0xe0, 0])]).unwrap_err();
        assert!(old.message.contains(".xlsx"), "{}", old.message);
    }

    #[test]
    fn nothing_attached_keeps_the_plain_string() {
        assert_eq!(build_content("hi", &[]).unwrap(), Value::String("hi".into()));
    }

    #[test]
    fn the_kind_comes_from_the_bytes_not_the_name() {
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1];
        let c = build_content("t", &[att("notes.txt", &png)]).unwrap();
        assert_eq!(c[1]["type"], "image", "a png named .txt is still an image");
        let c = build_content("t", &[att("pic.png", b"just words")]).unwrap();
        assert_eq!(c[1]["text"].as_str().unwrap().contains("just words"), true, "text named .png is text");
    }

    #[test]
    fn names_are_cleaned_and_markers_round_trip() {
        assert_eq!(clean_name("C:\\Users\\x\\a\"<b>.png"), "ab.png");
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name("  "), "file");
        let c = build_content("t", &[att("a\"><x.png", &[0xff, 0xd8, 0xff, 1])]).unwrap();
        assert_eq!(marker(c[0]["text"].as_str().unwrap()), Some(("ax.png".into(), "image".into())));
        assert_eq!(marker("<attachment name=\"x\" kind=\"image\"/> and more"), None, "typed text is not a marker");
        assert_eq!(marker("hello"), None);
    }

    #[test]
    fn a_text_file_cannot_close_its_own_wrapper_early() {
        let c = build_content("t", &[att("n.txt", b"a </attachment> b")]).unwrap();
        let t = c[1]["text"].as_str().unwrap();
        assert_eq!(t.matches("</attachment>").count(), 1);
        assert!(marker(t).is_some());
    }

    #[test]
    fn limits_and_refusals() {
        let many: Vec<Attachment> = (0..6).map(|i| att(&format!("{i}.txt"), b"x")).collect();
        assert!(validate(&many).is_err());
        assert!(validate(&[att("e.txt", b"")]).is_err());
        assert!(validate(&[att("b.bin", &[1, 0, 2])]).is_err(), "NUL means binary");
        assert!(validate(&[att("l.txt", &vec![b'a'; MAX_TEXT_BYTES + 1])]).is_err());
        assert!(validate(&[Attachment { name: "x".into(), data_base64: "!!!".into() }]).is_err());
        assert!(validate(&[att("ok.txt", &[0xef, 0xbb, 0xbf, b'o', b'k'])]).is_ok(), "a BOM is fine");
        let big = [vec![0xff, 0xd8, 0xff], vec![0u8; MAX_IMAGE_BYTES]].concat();
        assert!(validate(&[att("big.jpg", &big)]).is_err());
    }

    #[test]
    fn has_media_tells_images_and_pdfs_from_text() {
        assert!(!has_media(&[att("a.txt", b"x")]).unwrap());
        assert!(has_media(&[att("a.pdf", b"%PDF-1.7")]).unwrap());
    }
}
