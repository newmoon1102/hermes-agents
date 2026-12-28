use super::*;
use crate::docs;

fn pack(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(text.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn read_part(bytes: &[u8], name: &str) -> Option<String> {
    part(&mut open(bytes).unwrap(), name).unwrap()
}

/// What the reading tools see in the new file.
fn load(bytes: &[u8], file: &str) -> String {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join(file);
    std::fs::write(&p, bytes).unwrap();
    let doc = docs::load(&p, d.path()).unwrap();
    doc.units.iter().flat_map(|u| u.lines.iter().map(|l| l.1.clone())).collect::<Vec<_>>().join("\n")
}

fn docx(body: &str) -> Vec<u8> {
    pack(&[
        ("word/document.xml", &format!("\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<w:document xmlns:w=\"http://x\"><w:body>{body}</w:body></w:document>")),
        ("word/media/image1.png", "not really a picture"),
    ])
}

fn p(runs: &[&str]) -> String {
    let runs: String = runs.iter().enumerate().map(|(i, t)| format!("<w:r><w:rPr><w:sz w:val=\"{i}\"/></w:rPr><w:t>{t}</w:t></w:r>")).collect();
    format!("<w:p><w:pPr><w:jc w:val=\"left\"/></w:pPr>{runs}</w:p>")
}

fn edits(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

#[test]
fn word_text_split_over_runs_is_replaced_and_everything_else_stays() {
    let body = format!("{}<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", p(&["Làm việc từ xa tối đa ", "3", " ngày &amp; đêm."]), p(&["Phí: 100"]));
    let file = docx(&body);
    let out = docx_replace(&file, &edits(&[("tối đa 3 ngày", "tối đa 4 ngày"), ("100", "<200>")])).unwrap();
    assert_eq!(out.changes.len(), 2);
    assert_eq!(out.changes[0].before, "Làm việc từ xa tối đa 3 ngày & đêm.");
    assert_eq!(out.changes[0].after, "Làm việc từ xa tối đa 4 ngày & đêm.");
    let xml = read_part(&out.bytes, "word/document.xml").unwrap();
    // the new text sits where the old one started; every run keeps its own formatting
    assert!(xml.contains("<w:sz w:val=\"0\"/></w:rPr><w:t xml:space=\"preserve\">Làm việc từ xa tối đa 4 ngày</w:t>"), "{xml}");
    assert!(xml.contains("<w:sz w:val=\"2\"/></w:rPr><w:t xml:space=\"preserve\"> &amp; đêm.</w:t>"), "{xml}");
    assert!(xml.contains("&lt;200&gt;") && xml.starts_with('\u{feff}') && xml.contains("<w:jc w:val=\"left\"/>"));
    assert_eq!(read_part(&out.bytes, "word/media/image1.png").unwrap(), "not really a picture");
    assert!(load(&out.bytes, "a.docx").contains("tối đa 4 ngày & đêm."));
}

#[test]
fn word_edits_that_are_unclear_or_unsafe_are_refused() {
    let tracked = "<w:p><w:r><w:t>Giá </w:t></w:r><w:ins w:id=\"1\"><w:r><w:t>mới</w:t></w:r></w:ins></w:p>";
    let field = "<w:p><w:fldSimple w:instr=\"DATE\"><w:r><w:t>2025</w:t></w:r></w:fldSimple></w:p>";
    let tab = "<w:p><w:r><w:t>Tên</w:t><w:tab/><w:t>An</w:t></w:r></w:p>";
    let file = docx(&format!("{}{}{tracked}{field}{tab}", p(&["hai lần"]), p(&["hai lần"])));
    let fail = |old: &str, new: &str| docx_replace(&file, &edits(&[(old, new)])).err().unwrap();
    assert_eq!(fail("hai", "ba").code, ErrorCode::EOldNotUnique);
    assert_eq!(fail("không có", "x").code, ErrorCode::EOldNotFound);
    assert!(fail("Giá", "x").message.contains("tracked changes"));
    assert!(fail("2025", "x").message.contains("field"));
    assert_eq!(fail("TênAn", "x").code, ErrorCode::EOldNotFound);
    assert!(fail("Tên", "a\nb").message.contains("one paragraph"));
    assert!(docx_replace(&pack(&[("_xmlsignatures/sig1.xml", "<x/>")]), &edits(&[("a", "b")])).err().unwrap().message.contains("signed"));
    assert!(docx_replace(b"not a zip", &edits(&[("a", "b")])).is_err());
}

const SHEET: &str = r#"<?xml version="1.0"?><worksheet xmlns="x"><sheetData><row r="1" spans="1:3"><c r="A1" t="s"><v>0</v></c><c r="C1" s="1"><v>45658</v></c></row><row r="3"><c r="A3"><v>5</v></c><c r="B3"><f>A3*2</f><v>10</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="D5:E5"/></mergeCells></worksheet>"#;

fn xlsx(sheet: &str) -> Vec<u8> {
    pack(&[
        ("[Content_Types].xml", r#"<Types><Override PartName="/xl/calcChain.xml" ContentType="c"/><Override PartName="/xl/workbook.xml" ContentType="w"/></Types>"#),
        ("xl/workbook.xml", r#"<workbook xmlns:r="y"><sheets><sheet name="Chi phí" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ("xl/_rels/workbook.xml.rels", r#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="x/calcChain" Target="calcChain.xml"/></Relationships>"#),
        ("xl/sharedStrings.xml", "<sst><si><t>Phòng</t></si></sst>"),
        ("xl/styles.xml", r#"<styleSheet><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>"#),
        ("xl/calcChain.xml", r#"<calcChain><c r="B3" i="1"/></calcChain>"#),
        ("xl/worksheets/sheet1.xml", sheet),
    ])
}

fn cells(list: &[(&str, CellValue)]) -> Vec<(String, CellValue)> {
    list.iter().map(|(a, b)| (a.to_string(), b.clone())).collect()
}

fn num(n: &str) -> CellValue {
    CellValue::Number(n.to_string())
}

#[test]
fn excel_cells_are_set_in_order_with_their_formats() {
    let out = xlsx_set(
        &xlsx(SHEET),
        "Chi phí",
        &cells(&[("b1", CellValue::Text("A & B".into())), ("C1", CellValue::Text("2025-03-01".into())), ("B3", num("12")), ("C3", CellValue::Formula("SUM(A3:B3)".into())), ("A2", num("7")), ("A9", CellValue::Bool(true))]),
    )
    .unwrap();
    let sheet = read_part(&out.bytes, "xl/worksheets/sheet1.xml").unwrap();
    let order: Vec<usize> = ["r=\"A1\"", "r=\"B1\"", "r=\"C1\" s=\"1\"><v>45717</v>", "r=\"A2\"", "r=\"A3\"", "r=\"B3\"><v>12</v>", "r=\"C3\"><f>SUM(A3:B3)</f>", "r=\"A9\" t=\"b\""].iter().map(|k| sheet.find(k).unwrap_or_else(|| panic!("{k} in {sheet}"))).collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{sheet}");
    assert!(!sheet.contains("spans=") && sheet.contains("<mergeCell ref=\"D5:E5\"/>"));
    assert!(read_part(&out.bytes, "xl/workbook.xml").unwrap().contains("</sheets><calcPr fullCalcOnLoad=\"1\"/>"));
    // the formula in B3 was overwritten: the calculation chain goes, with its two references
    assert!(read_part(&out.bytes, "xl/calcChain.xml").is_none());
    assert!(!read_part(&out.bytes, "xl/_rels/workbook.xml.rels").unwrap().contains("calcChain"));
    assert!(!read_part(&out.bytes, "[Content_Types].xml").unwrap().contains("calcChain"));
    assert_eq!(out.changes.iter().map(|c| (c.place.as_str(), c.before.as_str(), c.after.as_str())).find(|c| c.0 == "Chi phí!B3").unwrap(), ("Chi phí!B3", "=A3*2", "12"));
    let seen = load(&out.bytes, "a.xlsx");
    assert!(seen.contains("R1 | Phòng | A & B | 2025-03-01") && seen.contains("=SUM(A3:B3)"), "{seen}");
}

#[test]
fn excel_places_that_would_break_the_file_are_refused() {
    let file = xlsx(SHEET);
    let fail = |sheet: &str, c: &[(&str, CellValue)]| xlsx_set(&file, sheet, &cells(c)).err().unwrap().message;
    assert!(fail("Khác", &[("A1", num("1"))]).contains("Chi phí"));
    assert!(fail("Chi phí", &[("E5", num("1"))]).contains("first cell D5"));
    assert!(fail("Chi phí", &[("1A", num("1"))]).contains("not a cell"));
    assert!(fail("Chi phí", &[("A1", num("1")), ("a1", num("2"))]).contains("twice"));
    let protected = xlsx(&SHEET.replace("<mergeCells", "<sheetProtection sheet=\"1\"/><mergeCells"));
    assert!(xlsx_set(&protected, "Chi phí", &cells(&[("A1", num("1"))])).err().unwrap().message.contains("protected"));
    let shared = xlsx(&SHEET.replace("<f>A3*2</f>", "<f t=\"shared\" ref=\"B3:B4\" si=\"0\">A3*2</f>"));
    assert!(xlsx_set(&shared, "Chi phí", &cells(&[("B3", num("1"))])).err().unwrap().message.contains("share"));
    // an empty sheet takes its first cell
    let empty = xlsx(r#"<worksheet><sheetData/></worksheet>"#);
    let out = xlsx_set(&empty, "Chi phí", &cells(&[("B2", num("3"))])).unwrap();
    assert!(read_part(&out.bytes, "xl/worksheets/sheet1.xml").unwrap().contains("<sheetData><row r=\"2\"><c r=\"B2\"><v>3</v></c></row></sheetData>"));
}

fn slide(paragraphs: &str) -> String {
    format!("<?xml version=\"1.0\"?><p:sld xmlns:p=\"http://p\" xmlns:a=\"http://a\" xmlns:mc=\"http://mc\"><p:cSld><p:spTree><p:sp><p:txBody>{paragraphs}</p:txBody></p:sp></p:spTree></p:cSld></p:sld>")
}

fn ap(runs: &[&str]) -> String {
    let runs: String = runs.iter().enumerate().map(|(i, t)| format!("<a:r><a:rPr sz=\"{i}\"/><a:t>{t}</a:t></a:r>")).collect();
    format!("<a:p><a:pPr algn=\"l\"/>{runs}</a:p>")
}

/// Two slides shown in the order b, a (the part names say otherwise), the first shown with notes.
fn deck() -> Vec<u8> {
    let rel = |id: &str, kind: &str, target: &str| format!("<Relationship Id=\"{id}\" Type=\"http://r/{kind}\" Target=\"{target}\"/>");
    let second = format!("{}{}<a:p><a:r><a:t>Trang </a:t></a:r><a:fld type=\"slidenum\"><a:t>2</a:t></a:fld></a:p>", ap(&["Doanh thu"]), "<mc:AlternateContent><mc:Choice><a:p><a:r><a:t>Công thức</a:t></a:r></a:p></mc:Choice><mc:Fallback><a:p><a:r><a:t>Công thức</a:t></a:r></a:p></mc:Fallback></mc:AlternateContent>");
    pack(&[
        ("ppt/presentation.xml", "<p:presentation xmlns:p=\"http://p\" xmlns:r=\"http://r\"><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId2\"/><p:sldId id=\"257\" r:id=\"rId1\"/></p:sldIdLst></p:presentation>"),
        ("ppt/_rels/presentation.xml.rels", &format!("<Relationships>{}{}</Relationships>", rel("rId1", "slide", "slides/slide1.xml"), rel("rId2", "slide", "/ppt/slides/slide2.xml"))),
        ("ppt/slides/slide2.xml", &slide(&format!("{}{}", ap(&["Kế hoạch ", "quý ", "3 &amp; 4"]), ap(&["Doanh thu"])))),
        ("ppt/slides/_rels/slide2.xml.rels", &format!("<Relationships>{}</Relationships>", rel("rId1", "notesSlide", "../notesSlides/notesSlide1.xml"))),
        ("ppt/notesSlides/notesSlide1.xml", &slide(&ap(&["Nhắc ngân sách"]))),
        ("ppt/slides/slide1.xml", &slide(&second)),
        ("ppt/media/image1.png", "not really a picture"),
    ])
}

fn on(list: &[(Option<u32>, &str, &str)]) -> Vec<SlideEdit> {
    list.iter().map(|(s, a, b)| (*s, a.to_string(), b.to_string())).collect()
}

#[test]
fn slide_and_notes_text_is_replaced_and_everything_else_stays() {
    let file = deck();
    let out = pptx_replace(&file, &on(&[(None, "quý 3", "quý 4"), (None, "ngân sách", "<hạn nộp>"), (Some(2), "Doanh thu", "Lợi nhuận")])).unwrap();
    let places: Vec<&str> = out.changes.iter().map(|c| c.place.as_str()).collect();
    assert_eq!(places, ["slide 1, paragraph 1", "slide 1 notes, paragraph 1", "slide 2, paragraph 1"]);
    assert_eq!(out.changes[0].after, "Kế hoạch quý 4 & 4");
    let first = read_part(&out.bytes, "ppt/slides/slide2.xml").unwrap();
    assert!(first.contains("<a:rPr sz=\"1\"/><a:t>quý 4</a:t>") && first.contains("<a:rPr sz=\"2\"/><a:t> &amp; 4</a:t>") && first.contains("<a:t>Doanh thu</a:t>"), "{first}");
    assert!(read_part(&out.bytes, "ppt/notesSlides/notesSlide1.xml").unwrap().contains("&lt;hạn nộp&gt;"));
    assert_eq!(read_part(&out.bytes, "ppt/media/image1.png").unwrap(), "not really a picture");
    let text = load(&out.bytes, "a.pptx");
    assert!(text.contains("quý 4") && text.contains("[notes] Nhắc <hạn nộp>") && text.contains("Lợi nhuận"), "{text}");
}

#[test]
fn slide_edits_that_are_unclear_or_unsafe_are_refused() {
    let file = deck();
    let why = |e: &[(Option<u32>, &str, &str)]| pptx_replace(&file, &on(e)).err().unwrap().message;
    let twice = why(&[(None, "Doanh thu", "x")]);
    assert!(twice.contains("2 places (slide 1, slide 2)"), "{twice}");
    assert!(why(&[(Some(3), "a", "b")]).contains("no slide 3"));
    assert!(why(&[(None, "không có", "b")]).contains("not found"));
    assert!(why(&[(None, "Trang", "Tr.")]).contains("field"));
    assert!(why(&[(None, "Công thức", "x")]).contains("stores twice"));
    assert!(why(&[(None, "quý", "a\nb")]).contains("no line breaks"));
    // all or nothing: one bad edit stops the whole call
    assert!(pptx_replace(&file, &on(&[(None, "quý 3", "quý 4"), (None, "không có", "b")])).is_err());
}
