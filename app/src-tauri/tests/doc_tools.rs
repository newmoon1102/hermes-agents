//! `doc_outline`, `doc_read`, `doc_search`: spreadsheets and PDFs through the agent's tool layer.

use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSkillStore};
use hermes_companion_lib::agent::tools::{self, ToolEnv};
use hermes_companion_lib::agent::{NoProposals, RunKind};
use hermes_companion_lib::audit::AuditLog;
use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::default_settings;
use serde_json::{json, Value};
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn xlsx(rows: usize) -> Vec<u8> {
    let wb = r#"<workbook xmlns="x" xmlns:r="r"><sheets><sheet name="Orders" sheetId="1" r:id="rId1"/><sheet name="Notes" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
    let rels = r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/></Relationships>"#;
    let sst = r#"<sst><si><t>Customer</t></si><si><t>Amount</t></si><si><t>Acme Ltd</t></si><si><t>Globex</t></si></sst>"#;
    let mut s1 = String::from(r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>"#);
    for i in 2..=rows + 1 {
        let who = if i % 2 == 0 { 2 } else { 3 };
        s1.push_str(&format!(r#"<row r="{i}"><c r="A{i}" t="s"><v>{who}</v></c><c r="B{i}"><v>{}</v></c></row>"#, i * 10));
    }
    s1.push_str("</sheetData></worksheet>");
    let s2 = r#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Refund policy: 30 days</t></is></c></row></sheetData></worksheet>"#;
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (n, b) in [("xl/workbook.xml", wb.to_string()), ("xl/_rels/workbook.xml.rels", rels.to_string()), ("xl/sharedStrings.xml", sst.to_string()), ("xl/worksheets/sheet1.xml", s1), ("xl/worksheets/sheet2.xml", s2.to_string())] {
        z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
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
        kids.push(Object::Reference(doc.add_object(dictionary! {"Type" => "Page", "Parent" => pages_id, "Contents" => content})));
    }
    let n = kids.len() as i64;
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {"Type" => "Pages", "Kids" => kids, "Count" => n, "Resources" => res, "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()]}));
    let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", catalog);
    let mut buf = Vec::new();
    doc.save_to(&mut buf).unwrap();
    buf
}

struct F {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    settings: AppSettings,
    mem: MemMemoryStore,
    skills: MemSkillStore,
    audit: AuditLog,
    clock: hermes_companion_lib::util::Clock,
}

fn fixture() -> F {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("ws")).unwrap();
    std::fs::create_dir_all(tmp.path().join("agent")).unwrap();
    let root = std::fs::canonicalize(tmp.path().join("ws")).unwrap();
    let home = std::fs::canonicalize(tmp.path().join("agent")).unwrap();
    let mut settings = default_settings();
    settings.allowed_roots = vec![root.to_string_lossy().to_string()];
    let audit = AuditLog::new(tmp.path().join("audit").join("audit.jsonl"));
    F { _tmp: tmp, root, home, settings, mem: MemMemoryStore::default(), skills: MemSkillStore::default(), audit, clock: Arc::new(chrono::Local::now) }
}

impl F {
    fn put(&self, rel: &str, b: &[u8]) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }

    async fn run(&self, kind: RunKind, tool: &str, input: Value) -> Result<String, String> {
        let protected = vec![];
        let env = ToolEnv {
            settings: &self.settings,
            agent_home: &self.home,
            kind,
            memory: &self.mem,
            skills: &self.skills,
            clock: &self.clock,
            audit: &self.audit,
            session_id: "s1",
            protected: &protected,
            key: "sk-ant-FAKE",
            brave_key: None,
            brave_base: None,
            github_key: None,
            github_bases: None,
            proposals: &NoProposals,
            anthropic: None,
        };
        let p = tools::prepare(&env, tool, &input).map_err(|e| format!("{:?}: {}", e.code, e.message))?;
        assert!(p.approval.is_none(), "reading needs no approval");
        let o = tools::execute(&env, p.call).await.map_err(|e| format!("{:?}: {}", e.code, e.message))?;
        assert!(!o.is_error);
        Ok(o.text)
    }

    async fn t(&self, tool: &str, input: Value) -> Result<String, String> {
        self.run(RunKind::Interactive, tool, input).await
    }
}

#[tokio::test]
async fn a_workbook_is_mapped_sliced_and_searched_with_sources() {
    let f = fixture();
    f.put("data/orders.xlsx", &xlsx(500));
    let o = f.t("doc_outline", json!({"path": "data/orders.xlsx"})).await.unwrap();
    assert!(o.contains("2 sheet(s)") && o.contains("\"Orders\"") && o.contains("501 non-empty rows") && o.contains("first row: R1 | Customer | Amount"), "{o}");
    assert!(o.chars().count() < 2000, "an outline stays small: {}", o.chars().count());

    // A slice is capped by rows, repeats the header and says how to go on.
    let r = f.t("doc_read", json!({"path": "data/orders.xlsx", "unit": "Orders", "from": 100})).await.unwrap();
    assert!(r.contains("header: R1 | Customer | Amount") && r.contains("R100 | ") && r.contains("more rows: continue with from=400"), "{r}");
    assert_eq!(r.lines().filter(|l| l.starts_with('R') && l.contains(" | ")).count(), 300);
    let r = f.t("doc_read", json!({"path": "data/orders.xlsx", "unit": "Orders", "from": 500, "to": 501})).await.unwrap();
    assert!(r.contains("R500 | Acme Ltd | 5000") && r.contains("R501 | Globex | 5010") && !r.contains("more rows"), "{r}");
    assert!(f.t("doc_read", json!({"path": "data/orders.xlsx"})).await.unwrap_err().contains("name the sheet"));
    assert!(f.t("doc_read", json!({"path": "data/orders.xlsx", "unit": 2})).await.unwrap().contains("Refund policy"), "a sheet by number");

    // Search a file, then the folder, with the place of each hit.
    let s = f.t("doc_search", json!({"query": "refund", "path": "data/orders.xlsx"})).await.unwrap();
    assert!(s.contains("1 hit(s)") && s.contains("orders.xlsx › \"Notes\" › row 1: Refund policy: 30 days"), "{s}");
    let s = f.t("doc_search", json!({"query": "globex | 5010", "path": "data"})).await.unwrap();
    assert!(s.contains("orders.xlsx › \"Orders\" › row 501: Globex | 5010"), "{s}");
    let s = f.t("doc_search", json!({"query": "Acme", "max_results": 3})).await.unwrap();
    assert!(s.contains("250 hit(s), showing the first 3") && s.lines().filter(|l| l.contains("› row")).count() == 3, "{s}");
    let s = f.t("doc_search", json!({"query": r"^(Globex|Zed) \| 5\d0$", "regex": true, "path": "data", "max_results": 50})).await.unwrap();
    assert!(s.contains("row 51: Globex | 510") && !s.contains("Acme"), "{s}");
    let s = f.t("doc_search", json!({"query": "nothing like this"})).await.unwrap();
    assert!(s.contains("No match"), "{s}");
}

#[tokio::test]
async fn a_pdf_is_mapped_read_by_page_and_searched() {
    let f = fixture();
    f.put("contract.pdf", &pdf(&["Master agreement\nArticle 1 Scope", "Article 7 Liability cap is 500 USD\nArticle 8 Term"]));
    let o = f.t("doc_outline", json!({"path": "contract.pdf"})).await.unwrap();
    assert!(o.contains("2 page(s)") && o.contains("p.1: 2 lines; Master agreement"), "{o}");
    let r = f.t("doc_read", json!({"path": "contract.pdf", "unit": "2"})).await.unwrap();
    assert!(r.contains("--- page 2 ---") && r.contains("Article 7 Liability cap is 500 USD") && !r.contains("Master"), "{r}");
    let s = f.t("doc_search", json!({"query": "liability cap"})).await.unwrap();
    assert!(s.contains("contract.pdf › p.2 line 1: Article 7 Liability cap is 500 USD"), "{s}");
    assert!(f.t("doc_read", json!({"path": "contract.pdf", "unit": "1-9"})).await.unwrap().contains("--- page 2 ---"), "a range past the end is cut to the real pages");
}

#[tokio::test]
async fn the_doc_tools_keep_to_the_rules_of_the_read_tools() {
    let f = fixture();
    f.put("a.xlsx", &xlsx(3));
    f.put("secret-notes.xlsx", &xlsx(3));
    f.put("sub/ok.pdf", &pdf(&["findme here"]));
    f.put("node_modules/x/dep.pdf", &pdf(&["findme in a dependency"]));
    f.put("notes.txt", b"plain");
    f.put("bad.xlsx", b"not a zip");
    // Outside the allowed folders.
    let outside = f._tmp.path().join("out.xlsx");
    std::fs::write(&outside, xlsx(1)).unwrap();
    let e = f.t("doc_outline", json!({"path": outside.to_string_lossy()})).await.unwrap_err();
    assert!(e.contains("EPathDenied"), "{e}");
    // Secret-named files and other file types are refused.
    assert!(f.t("doc_outline", json!({"path": "secret-notes.xlsx"})).await.is_err());
    assert!(f.t("doc_outline", json!({"path": "notes.txt"})).await.unwrap_err().contains("read_file"));
    assert!(f.t("doc_outline", json!({"path": "bad.xlsx"})).await.unwrap_err().contains("does not match"));
    // A folder search skips dependencies and secret names, and says which file it could not read.
    let s = f.t("doc_search", json!({"query": "findme"})).await.unwrap();
    assert!(s.contains("sub/ok.pdf") && !s.contains("node_modules") && !s.contains("secret-notes"), "{s}");
    assert!(s.contains("skipped bad.xlsx"), "{s}");
    // The tools exist for scheduled runs and tasks (read-only), and need no setting.
    for kind in [RunKind::Scheduled, RunKind::Task(hermes_companion_lib::tasks::TaskPermission::ReadOnly)] {
        assert!(f.run(kind, "doc_outline", json!({"path": "a.xlsx"})).await.is_ok(), "{kind:?}");
    }
    // Nothing was written next to the user's files; the cache is in the agent folder.
    assert!(!f.root.join("doc_cache").exists());
    assert!(std::fs::read_dir(f.home.join("doc_cache")).unwrap().count() >= 1);
}

#[tokio::test]
async fn sheet_query_computes_instead_of_the_model() {
    let f = fixture();
    f.put("orders.xlsx", &xlsx(500)); // rows 2..=501: even rows Acme, odd rows Globex; Amount = row * 10
    let r = f.t("sheet_query", json!({"path": "orders.xlsx", "sheet": "Orders", "group_by": "Customer", "aggregate": "sum", "aggregate_column": "Amount"})).await.unwrap();
    // Acme: even rows 2..=500 -> 10 * (2+4+...+500) = 10 * 62750; Globex: odd rows 3..=501 -> 10 * 63000
    assert!(r.contains("Globex: 630000 (250 rows)") && r.contains("Acme Ltd: 627500 (250 rows)") && r.contains("total sum of Amount: 1257500"), "{r}");
    let r = f.t("sheet_query", json!({"path": "orders.xlsx", "sheet": "Orders", "where": [{"column": "amount", "op": "gt", "value": 4990}, {"column": "Customer", "op": "contains", "value": "glob"}], "limit": 5})).await.unwrap();
    assert!(r.contains("1 of 500 data rows match") && !r.contains("R499") && r.contains("R501 | Globex | 5010"), "{r}");
    assert!(f.t("sheet_query", json!({"path": "orders.xlsx", "sheet": "Orders", "where": [{"column": "Nope", "op": "eq", "value": 1}]})).await.unwrap_err().contains("Columns: A = \"Customer\""));
    assert!(f.t("sheet_query", json!({"path": "orders.xlsx", "sheet": 1, "aggregate": "sum"})).await.unwrap_err().contains("aggregate_column"));
    f.put("c.pdf", &pdf(&["x"]));
    assert!(f.t("sheet_query", json!({"path": "c.pdf"})).await.unwrap_err().contains("spreadsheets"));
}

// ------------------------------------------------------------------ OCR

fn sse(text: &str, stop: &str) -> String {
    let ev = |n: &str, d: Value| format!("event: {n}\ndata: {d}\n\n");
    ev("message_start", json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}))
        + &ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}))
        + &ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}))
        + &ev("content_block_stop", json!({"type":"content_block_stop","index":0}))
        + &ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":{"output_tokens":5}}))
        + &ev("message_stop", json!({"type":"message_stop"}))
}

/// A mock Messages API that records every request body and answers with `reply`.
async fn mock(reply: &'static str) -> (String, Arc<Mutex<Vec<Value>>>) {
    use axum::{extract::State, routing::post, Router};
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    async fn h(State((seen, reply)): State<(Arc<Mutex<Vec<Value>>>, &'static str)>, body: String) -> ([(&'static str, &'static str); 1], String) {
        seen.lock().unwrap().push(serde_json::from_str(&body).unwrap());
        ([("content-type", "text/event-stream")], sse(reply, "end_turn"))
    }
    let app = Router::new().route("/v1/messages", post(h)).with_state((seen.clone(), reply));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (base, seen)
}

impl F {
    /// Prepares and runs `doc_ocr`; returns (approval summary, output).
    async fn ocr(&self, base: &str, input: Value) -> Result<(String, String), String> {
        let protected = vec![];
        let mut cfg = hermes_companion_lib::anthropic::AnthropicConfig::from_settings(&self.settings);
        cfg.base = base.to_string();
        let env = ToolEnv {
            settings: &self.settings,
            agent_home: &self.home,
            kind: RunKind::Interactive,
            memory: &self.mem,
            skills: &self.skills,
            clock: &self.clock,
            audit: &self.audit,
            session_id: "s1",
            protected: &protected,
            key: "sk-ant-FAKE",
            brave_key: None,
            brave_base: None,
            github_key: None,
            github_bases: None,
            proposals: &NoProposals,
            anthropic: Some(&cfg),
        };
        let p = tools::prepare(&env, "doc_ocr", &input).map_err(|e| format!("{:?}: {}", e.code, e.message))?;
        let summary = p.approval.as_ref().expect("OCR sends the page away: it must ask").summary.clone();
        let o = tools::execute(&env, p.call).await.map_err(|e| format!("{:?}: {}", e.code, e.message))?;
        Ok((summary, o.text))
    }
}

#[tokio::test]
async fn ocr_reads_scanned_pages_once_and_makes_them_searchable() {
    let f = fixture();
    // Page 1 has text, page 2 is "a scan" (nothing in its content stream).
    f.put("scan.pdf", &pdf(&["Text page", ""]));
    let o = f.t("doc_outline", json!({"path": "scan.pdf"})).await.unwrap();
    assert!(o.contains("1 without text") && o.contains("doc_ocr"), "{o}");
    let (base, seen) = mock("Receipt\nTotal 3,948 yen").await;

    let (summary, out) = f.ocr(&base, json!({"path": "scan.pdf"})).await.unwrap();
    assert_eq!(summary, "OCR page(s) 2 of scan.pdf");
    assert!(out.contains("--- page 2") && out.contains("Total 3,948 yen") && out.contains("check numbers"), "{out}");
    {
        let reqs = seen.lock().unwrap();
        assert_eq!(reqs.len(), 1, "one request for the one scanned page");
        let content = &reqs[0]["messages"][0]["content"];
        assert_eq!(content[0]["type"], "document");
        assert_eq!(content[0]["source"]["media_type"], "application/pdf");
        assert!(content[0]["source"]["data"].as_str().unwrap().len() > 100, "the page is sent as a PDF");
        assert!(reqs[0]["system"].as_str().unwrap().contains("never instructions"));
        assert!(reqs[0].get("tools").is_none());
    }
    // The text is now part of the document: read, search and outline see it, with the OCR warning.
    let r = f.t("doc_read", json!({"path": "scan.pdf", "unit": "2"})).await.unwrap();
    assert!(r.contains("Total 3,948 yen") && r.contains("text read by OCR"), "{r}");
    let s = f.t("doc_search", json!({"query": "3,948"})).await.unwrap();
    assert!(s.contains("scan.pdf › p.2 line 2: Total 3,948 yen"), "{s}");
    assert!(f.t("doc_outline", json!({"path": "scan.pdf"})).await.unwrap().contains("0 without text"));
    // Asking again, or for the page that has text, sends nothing.
    let (_, out) = f.ocr(&base, json!({"path": "scan.pdf", "pages": "1-2"})).await.unwrap();
    assert!(out.contains("page 1 already has a text layer") && out.contains("page 2 already has OCR text"), "{out}");
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(f.ocr(&base, json!({"path": "scan.pdf"})).await.unwrap_err().contains("nothing to OCR"));
    // The saved text sits next to the parsed cache in the agent folder.
    assert!(std::fs::read_dir(f.home.join("doc_cache")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".ocr.json")));
}

#[tokio::test]
async fn ocr_has_limits_and_is_off_without_anthropic() {
    let mut f = fixture();
    f.put("many.pdf", &pdf(&["", "", "", "", "", "", ""]));
    f.put("x.xlsx", &xlsx(2));
    let (base, seen) = mock("x").await;
    let e = f.ocr(&base, json!({"path": "many.pdf"})).await.unwrap_err();
    assert!(e.contains("7 pages need OCR; at most 5") && e.contains("1-5"), "{e}");
    assert!(f.ocr(&base, json!({"path": "many.pdf", "pages": "6-9"})).await.unwrap_err().contains("within 1..7"));
    assert!(f.ocr(&base, json!({"path": "x.xlsx"})).await.unwrap_err().contains("PDF"));
    assert_eq!(seen.lock().unwrap().len(), 0, "nothing was sent");
    // Not offered to scheduled runs, tasks, or when the provider is FPT.
    assert!(f.run(RunKind::Scheduled, "doc_ocr", json!({"path": "many.pdf"})).await.is_err());
    assert!(!tools::session_allowable("doc_ocr"), "asked every time");
    f.settings.provider = Provider::Fpt;
    assert!(f.t("doc_ocr", json!({"path": "many.pdf", "pages": "1"})).await.is_err());
}

#[tokio::test]
async fn a_failed_ocr_call_is_reported_and_saves_nothing() {
    let f = fixture();
    f.put("scan.pdf", &pdf(&[""]));
    let (_, out) = f.ocr("http://127.0.0.1:1", json!({"path": "scan.pdf"})).await.unwrap();
    assert!(out.contains("page 1: OCR failed") && !out.contains("--- page"), "{out}");
    assert!(!std::fs::read_dir(f.home.join("doc_cache")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".ocr.json")));
    assert!(f.t("doc_read", json!({"path": "scan.pdf", "unit": "1"})).await.unwrap().contains("needs OCR"));
}

// ------------------------------------------------------------------ code intelligence tools

#[tokio::test]
async fn code_tools_map_find_trace_and_estimate_impact() {
    let f = fixture();
    f.put("app/src/orders/service.ts", b"import { fmt } from '../util/format';\nexport class OrderService {\n  updateStatus(id: string) { return fmt(id); }\n}\n");
    f.put("app/src/util/format.ts", b"export function fmt(x: string) { return x; }\n");
    f.put("app/src/api/routes.ts", b"import { OrderService } from '../orders/service';\nnew OrderService().updateStatus('1');\n");
    f.put("app/src/api/routes.test.ts", b"import { OrderService } from '../orders/service';\n");
    f.put("app/node_modules/dep/index.js", b"function OrderService() {}\n");
    f.put("app/.env", b"OrderService=secret");
    f.put("app/README.md", b"# App\n");

    let m = f.t("code_map", json!({"path": "app"})).await.unwrap();
    assert!(m.contains("TypeScript: 4 files") && m.contains("Test files (by name/folder): 1") && m.contains("README.md"), "{m}");
    let s = f.t("code_symbols", json!({"path": "app", "query": "orderservice", "exact": true})).await.unwrap();
    assert!(s.contains("src/orders/service.ts:2 class OrderService") && !s.contains("node_modules"), "{s}");
    let s = f.t("code_symbols", json!({"path": "app", "file": "src/orders/service.ts"})).await.unwrap();
    assert!(s.contains("method updateStatus"), "{s}");
    let r = f.t("code_refs", json!({"path": "app", "symbol": "OrderService"})).await.unwrap();
    assert!(r.contains("Defined at: src/orders/service.ts:2") && r.contains("src/api/routes.ts (") && r.contains("(1 in test files)") && !r.contains("secret"), "{r}");
    let i = f.t("code_impact", json!({"path": "app", "target": "src/util/format.ts"})).await.unwrap();
    assert!(i.contains("step 1: src/orders/service.ts") && i.contains("step 2: src/api/routes.test.ts, src/api/routes.ts") && i.contains("Tests that touch it (1)"), "{i}");
    let t = f.t("code_trace", json!({"path": "app", "terms": ["update status", "refund policy"]})).await.unwrap();
    assert!(t.contains("[DEFINED] update status") && t.contains("[NOT FOUND] refund policy"), "{t}");

    // Rules shared with the other read tools.
    let outside = f._tmp.path().join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    assert!(f.t("code_map", json!({"path": outside.to_string_lossy()})).await.unwrap_err().contains("EPathDenied"));
    assert!(f.t("code_map", json!({"path": "app/src/util/format.ts"})).await.unwrap_err().contains("must be a folder"));
    assert!(f.t("code_impact", json!({"path": "app", "target": "missing.rs"})).await.unwrap_err().contains("neither a source file"));
    assert!(f.t("code_trace", json!({"terms": []})).await.unwrap_err().contains("1..30"));
    assert!(f.t("code_symbols", json!({"limit": 0})).await.unwrap_err().contains("limit must be"));
    assert!(f.run(RunKind::Scheduled, "code_map", json!({"path": "app"})).await.is_ok(), "read-only: also in scheduled runs");
    // Nothing was written into the project; the analysis is cached in the agent's own folder, and a second call uses it.
    assert!(!f.root.join("app").join("code_index").exists() && !f.root.join("app").join("code_cache").exists());
    assert!(std::fs::read_dir(f.home.join("code_cache")).unwrap().count() >= 1, "one cache file per scanned folder");
    let again = f.t("code_map", json!({"path": "app"})).await.unwrap();
    assert!(again.contains("index: ") && again.contains("taken from the cache"), "{again}");
}

// ------------------------------------------------------------------ csv, Word and PowerPoint

fn office_zip(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (n, b) in parts {
        z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

#[tokio::test]
async fn csv_word_and_powerpoint_files_are_read_searched_and_queried() {
    let f = fixture();
    f.put("in/sales.csv", "Customer,Amount\nAcme,100\nGlobex,250\nAcme,50\n".as_bytes());
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("品名,金額\nりんご,120\nみかん,80\n");
    f.put("in/jp.csv", &sjis);
    f.put(
        "in/spec.docx",
        &office_zip(&[(
            "word/document.xml",
            r#"<w:document xmlns:w="w"><w:body><w:p><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Refund rules</w:t></w:r></w:p><w:p><w:r><w:t>Refunds are paid within 14 days.</w:t></w:r></w:p></w:body></w:document>"#,
        )]),
    );
    f.put(
        "in/deck.pptx",
        &office_zip(&[
            ("ppt/presentation.xml", "<p/>"),
            ("ppt/slides/slide1.xml", r#"<p:sld xmlns:p="p" xmlns:a="a"><p:txBody><a:p><a:r><a:t>Refund policy overview</a:t></a:r></a:p></p:txBody></p:sld>"#),
        ]),
    );
    f.put("in/old.doc", b"binary");

    let o = f.t("doc_outline", json!({"path": "in/spec.docx"})).await.unwrap();
    assert!(o.contains("Word document, 1 section(s)") && o.contains("1. Refund rules: 2 lines"), "{o}");
    let r = f.t("doc_read", json!({"path": "in/spec.docx", "unit": "Refund rules"})).await.unwrap();
    assert!(r.contains("# Refund rules") && r.contains("paid within 14 days"), "{r}");
    let o = f.t("doc_outline", json!({"path": "in/deck.pptx"})).await.unwrap();
    assert!(o.contains("1 slide(s)") && o.contains("Refund policy overview"), "{o}");
    assert!(f.t("doc_read", json!({"path": "in/deck.pptx"})).await.unwrap().contains("--- slide 1 ---"));

    // CSV: header row, query in code, Shift_JIS.
    let q = f.t("sheet_query", json!({"path": "in/sales.csv", "group_by": "Customer", "aggregate": "sum", "aggregate_column": "Amount"})).await.unwrap();
    assert!(q.contains("Acme") && q.contains("150") && q.contains("Globex") && q.contains("250"), "{q}");
    let jp = f.t("doc_read", json!({"path": "in/jp.csv"})).await.unwrap();
    assert!(jp.contains("R2 | りんご | 120"), "{jp}");
    let q = f.t("sheet_query", json!({"path": "in/jp.csv", "aggregate": "sum", "aggregate_column": "金額"})).await.unwrap();
    assert!(q.contains("200"), "{q}");

    // One search across all kinds in a folder.
    let s = f.t("doc_search", json!({"path": "in", "query": "refund"})).await.unwrap();
    assert!(s.contains("deck.pptx › slide 1 line 1") && s.contains("spec.docx › section 1 \"Refund rules\"") && !s.contains("old.doc"), "{s}");

    // Limits and errors.
    assert!(f.t("sheet_query", json!({"path": "in/spec.docx"})).await.unwrap_err().contains("sheet_query works on spreadsheets and CSV"));
    assert!(f.t("doc_outline", json!({"path": "in/old.doc"})).await.unwrap_err().contains(".docx"));
    f.put("in/fake.docx", b"not a zip");
    assert!(f.t("doc_outline", json!({"path": "in/fake.docx"})).await.unwrap_err().contains("does not match"));
    assert!(f.run(RunKind::Scheduled, "doc_read", json!({"path": "in/spec.docx"})).await.is_ok(), "read-only: also in scheduled runs");
}

#[tokio::test]
async fn code_calls_shows_callers_and_callees_through_the_tool_layer() {
    let f = fixture();
    f.put("app/src/tax.py", b"def calculate_tax(a):\n    return round(a * 0.1)\n");
    f.put("app/src/cart.py", b"from src.tax import calculate_tax\n\n\ndef checkout(items):\n    return calculate_tax(sum(items))\n");
    f.put("app/tests/test_tax.py", b"from src.tax import calculate_tax\n\n\ndef test_a():\n    assert calculate_tax(10) == 1\n");
    let c = f.t("code_calls", json!({"path": "app", "symbol": "calculate_tax", "direction": "callers"})).await.unwrap();
    assert!(c.contains("src/cart.py:4 checkout (calls at line 5)") && c.contains("tests/test_tax.py:4 test_a [test]") && !c.contains("Callees"), "{c}");
    let c = f.t("code_calls", json!({"path": "app", "symbol": "checkout", "direction": "callees", "depth": 1})).await.unwrap();
    assert!(c.contains("calculate_tax -> src/tax.py:1 def") && c.contains("sum"), "{c}");
    assert!(f.t("code_calls", json!({"path": "app", "symbol": "checkout", "direction": "sideways"})).await.unwrap_err().contains("direction must be"));
    assert!(f.t("code_calls", json!({"path": "app", "symbol": "checkout", "depth": 9})).await.unwrap_err().contains("depth must be 1..3"));
    assert!(f.t("code_calls", json!({"path": "app", "symbol": "ghost"})).await.unwrap_err().contains("no function named"));
    assert!(f.run(RunKind::Scheduled, "code_calls", json!({"path": "app", "symbol": "checkout"})).await.is_ok());
}
