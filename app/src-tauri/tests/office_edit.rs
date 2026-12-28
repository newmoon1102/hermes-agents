//! `doc_edit`, `sheet_edit` and `pptx_edit` through the agent's own tool path: approval card, backup, changed-file refusal, rewind.

use hermes_companion_lib::agent::mem::{MemMemoryStore, MemSkillStore};
use hermes_companion_lib::agent::tools::{self, ToolEnv};
use hermes_companion_lib::agent::{NoProposals, RunKind};
use hermes_companion_lib::audit::AuditLog;
use hermes_companion_lib::tasks::TaskPermission;
use hermes_companion_lib::settings::default_settings;
use serde_json::{json, Value};
use std::sync::Arc;

#[tokio::test]
async fn office_tools_ask_first_keep_a_backup_and_refuse_a_changed_file() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, home) = (tmp.path().join("ws"), tmp.path().join("agent"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (root, home) = (std::fs::canonicalize(root).unwrap(), std::fs::canonicalize(home).unwrap());
    for f in ["policy_v2.docx", "expenses.xlsx", "plan.pptx"] {
        std::fs::copy(format!("../eval/fixtures/office/{f}"), root.join(f)).unwrap();
    }
    let mut settings = default_settings();
    settings.allowed_roots = vec![hermes_companion_lib::fs_guard::display_path(&root)];
    let (mem, skills) = (MemMemoryStore::default(), MemSkillStore::default());
    let audit = AuditLog::new(tmp.path().join("audit").join("audit.jsonl"));
    let clock: hermes_companion_lib::util::Clock = Arc::new(chrono::Local::now);
    let protected = vec![];
    let env = |kind| ToolEnv { settings: &settings, agent_home: &home, kind, memory: &mem, skills: &skills, clock: &clock, audit: &audit, session_id: "s1", protected: &protected, key: "sk-ant-FAKE", brave_key: None, brave_base: None, github_key: None, github_bases: None, proposals: &NoProposals, anthropic: None };
    let interactive = env(RunKind::Interactive);
    let prep = |name: &str, input: Value| tools::prepare(&interactive, name, &input);

    let word = json!({"path": "policy_v2.docx", "edits": [{"old": "tối đa 3 ngày", "new": "tối đa 4 ngày"}]});
    let before = std::fs::read(root.join("policy_v2.docx")).unwrap();
    let p = prep("doc_edit", word.clone()).unwrap();
    let card = p.approval.as_ref().expect("asks first").detail.clone().unwrap();
    assert!(card.contains("-Làm việc từ xa tối đa 3 ngày mỗi tuần.\n+Làm việc từ xa tối đa 4 ngày mỗi tuần."), "{card}");
    assert_eq!(std::fs::read(root.join("policy_v2.docx")).unwrap(), before, "nothing is written before approval");
    let out = tools::execute(&interactive, p.call).await.unwrap();
    assert!(!out.is_error && out.text.contains("previous version saved as"), "{}", out.text);
    let backup = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains(".bak")).unwrap();
    assert_eq!(std::fs::read(backup).unwrap(), before);
    let read = tools::execute(&interactive, prep("doc_read", json!({"path": "policy_v2.docx"})).unwrap().call).await.unwrap();
    assert!(read.text.contains("tối đa 4 ngày"), "{}", read.text);

    // A file that changes after the card was shown is left alone.
    let p = prep("sheet_edit", json!({"path": "expenses.xlsx", "sheet": "Chi phí", "cells": [{"cell": "C2", "value": 6000}, {"cell": "D9", "value": "=SUM(C2:C7)"}]})).unwrap();
    let original = std::fs::read(root.join("expenses.xlsx")).unwrap();
    std::fs::write(root.join("expenses.xlsx"), [original.clone(), vec![0]].concat()).unwrap();
    let out = tools::execute(&interactive, p.call).await;
    assert!(out.map(|o| o.is_error && o.text.contains("changed since approval")).unwrap_or(true));
    assert_eq!(std::fs::read(root.join("expenses.xlsx")).unwrap().len(), original.len() + 1);

    let deck = std::fs::read(root.join("plan.pptx")).unwrap();
    let slides = json!({"path": "plan.pptx", "edits": [{"slide": 1, "old": "quý 4", "new": "quý 1"}]});
    let p = prep("pptx_edit", slides.clone()).unwrap();
    let card = p.approval.as_ref().expect("asks first").detail.clone().unwrap();
    assert!(card.contains("@@ slide 1, paragraph 1\n-Kế hoạch quý 4\n+Kế hoạch quý 1"), "{card}");
    assert_eq!(std::fs::read(root.join("plan.pptx")).unwrap(), deck, "nothing is written before approval");
    let out = tools::execute(&interactive, p.call).await.unwrap();
    assert!(!out.is_error && out.text.contains("previous version saved as"), "{}", out.text);
    let read = tools::execute(&interactive, prep("doc_read", json!({"path": "plan.pptx"})).unwrap().call).await.unwrap();
    assert!(read.text.contains("Kế hoạch quý 1"), "{}", read.text);
    assert!(prep("pptx_edit", json!({"path": "policy_v2.docx", "edits": [{"old": "a", "new": "b"}]})).err().unwrap().message.contains(".pptx"));
    assert!(prep("pptx_edit", json!({"path": "plan.pptx", "edits": [{"slide": 0, "old": "a", "new": "b"}]})).err().unwrap().message.contains("slide number"));
    for kind in [RunKind::Scheduled, RunKind::Task(TaskPermission::ReadOnly)] {
        assert!(tools::prepare(&env(kind), "pptx_edit", &slides).is_err());
    }

    // Wrong kind of file, and runs that may not write.
    std::fs::copy(root.join("expenses.xlsx"), root.join("macro.xlsm")).unwrap();
    assert!(prep("sheet_edit", json!({"path": "macro.xlsm", "sheet": "Chi phí", "cells": [{"cell": "C2", "value": 1}]})).unwrap().approval.is_some());
    assert!(prep("doc_edit", json!({"path": "expenses.xlsx", "edits": [{"old": "a", "new": "b"}]})).err().unwrap().message.contains(".docx"));
    for kind in [RunKind::Scheduled, RunKind::Task(TaskPermission::ReadOnly)] {
        assert!(tools::prepare(&env(kind), "doc_edit", &word).is_err());
    }
}

#[test]
fn a_macro_workbook_keeps_its_macros_byte_for_byte() {
    use hermes_companion_lib::office::{xlsx_set, CellValue};
    use std::io::{Read, Write};
    // The sample workbook with a macro part added, as in an .xlsm.
    let base = std::fs::read("../eval/fixtures/office/expenses.xlsx").unwrap();
    let macros: Vec<u8> = (0..=255u8).cycle().take(3000).collect();
    let mut zip = zip::ZipWriter::new_append(std::io::Cursor::new(base)).unwrap();
    zip.start_file("xl/vbaProject.bin", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(&macros).unwrap();
    let book = zip.finish().unwrap().into_inner();
    let edited = xlsx_set(&book, "Chi phí", &[("C2".to_string(), CellValue::Number("6000".into()))]).unwrap();
    let mut after = Vec::new();
    zip::ZipArchive::new(std::io::Cursor::new(edited.bytes)).unwrap().by_name("xl/vbaProject.bin").unwrap().read_to_end(&mut after).unwrap();
    assert_eq!(after, macros);
}
