//! Audit log: every action appends a JSONL line; no secrets; audit failure aborts the apply.

mod common;
use common::*;
use hermes_companion_lib::audit::AuditLog;
use hermes_companion_lib::error::{redact_error, err};
use hermes_companion_lib::model::*;
use std::sync::Arc;

const ORIGINAL: &str = "# Notes\nKeep answers short.\nAlways run tests.\n";

#[test]
fn every_action_appends_audit() {
    let mut env = Env::new();
    env.write("notes.md", ORIGINAL);
    let doc = env.import(&learning_doc(&format!(
        "{}{}",
        p_block(1, "notes.md", "patch", "`Keep answers short.`", "`Keep answers very short.`"),
        p_block(2, "notes.md", "patch", "`Always run tests.`", "`x`")
    )));
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&doc.blocks[0].block_ref, &ctx).unwrap();
    assert_eq!(env.audit_entries().len(), 1, "preview must not audit");
    let applied = env.svc.approve(&doc.blocks[0].block_ref, p.hash_before.as_deref(), &ctx).unwrap();
    env.svc.reject(&doc.blocks[1].block_ref, Some("no")).unwrap();
    env.svc.undo(&applied.audit_id, &ctx).unwrap();
    // Every line parses as AuditEntry.
    let text = std::fs::read_to_string(env.audit_path()).unwrap();
    let parsed: Vec<AuditEntry> = text.lines().map(|l| serde_json::from_str(l).expect("valid AuditEntry line")).collect();
    let actions: Vec<AuditAction> = parsed.iter().map(|e| e.action).collect();
    assert_eq!(actions, [AuditAction::Import, AuditAction::ApplyIntent, AuditAction::Apply, AuditAction::Reject, AuditAction::Undo]);
    // snake_case action names on disk, camelCase fields.
    assert!(text.contains("\"action\":\"apply_intent\"") && text.contains("\"blockRef\""));
    for e in &parsed {
        assert!(!e.id.is_empty() && e.actor.ends_with("@hermes-companion"));
        assert!(chrono::DateTime::parse_from_rfc3339(&e.ts).is_ok());
    }
    let apply = &parsed[2];
    assert_eq!(apply.hash_before.as_ref().unwrap().len(), 64);
    assert_eq!(apply.hash_after.as_ref().unwrap().len(), 64);
    assert!(apply.backup_path.is_some() && apply.target_path.is_some() && apply.source_sha256.is_some());
    // Paging: newest first.
    let page = env.svc.audit.list(2, None).unwrap();
    assert_eq!(page.total, 5);
    assert_eq!(page.items[0].action, AuditAction::Undo);
    let next = env.svc.audit.list(10, Some(&page.items[1].id)).unwrap();
    assert_eq!(next.items.len(), 3);
    assert_eq!(next.items[0].action, AuditAction::Apply);
}

#[test]
fn audit_never_contains_secret() {
    let secret = "sk-test-SECRET-0123456789";
    // Error text that echoes a key is redacted before it can reach the UI or a log.
    let e = redact_error(err(ErrorCode::EAuth, format!("bad key {secret}")).with_detail(format!("Bearer {secret}")), Some(secret));
    assert!(!e.message.contains(secret) && !e.detail.unwrap().contains(secret));
    // A full workflow never writes the key into the audit log or the inbox.
    std::env::set_var("HERMES_COMPANION_API_KEY", secret);
    let mut env = Env::new();
    env.write("notes.md", ORIGINAL);
    let doc = env.import(&learning_doc(&p_block(1, "notes.md", "patch", "`Keep answers short.`", "`Short.`")));
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&doc.blocks[0].block_ref, &ctx).unwrap();
    env.svc.approve(&doc.blocks[0].block_ref, p.hash_before.as_deref(), &ctx).unwrap();
    std::env::remove_var("HERMES_COMPANION_API_KEY");
    let audit = std::fs::read_to_string(env.audit_path()).unwrap();
    assert!(!audit.contains(secret));
    let inbox = std::fs::read_to_string(env.data.join("inbox").join("inbox.json")).unwrap();
    assert!(!inbox.contains(secret));
}

#[test]
fn audit_failure_aborts_apply() {
    let mut env = Env::new();
    let target = env.write("notes.md", ORIGINAL);
    let doc = env.import(&learning_doc(&p_block(1, "notes.md", "patch", "`Keep answers short.`", "`Short.`")));
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&doc.blocks[0].block_ref, &ctx).unwrap();
    // Point the audit log at a directory: every append fails.
    let bad = env.data.join("audit-is-a-dir");
    std::fs::create_dir_all(&bad).unwrap();
    env.svc.audit = Arc::new(AuditLog::new(bad));
    let e = env.svc.approve(&doc.blocks[0].block_ref, p.hash_before.as_deref(), &ctx).unwrap_err();
    assert_eq!(e.code, ErrorCode::EAudit);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), ORIGINAL);
    assert!(names_in(&env.root).iter().all(|n| !n.contains(".bak.")));
    assert_eq!(env.svc.doc(&doc.doc_id).unwrap().blocks[0].status, BlockStatus::Pending);
}

/// Review F4: only the second append (the final `apply` entry) fails. The write stands, the block
/// is Applied (not Pending), the result points at the intent, and undo works from intent + backup.
#[test]
fn final_audit_failure_keeps_apply_undoable() {
    let mut env = Env::new();
    let target = env.write("notes.md", ORIGINAL);
    let doc = env.import(&learning_doc(&p_block(1, "notes.md", "patch", "`Keep answers short.`", "`Short.`")));
    let r = doc.blocks[0].block_ref.clone();
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&r, &ctx).unwrap();
    // The intent append succeeds; every later append (incl. the retry) fails.
    env.svc.audit.set_fail_after(Some(1));
    let res = env.svc.approve(&r, p.hash_before.as_deref(), &ctx).expect("apply succeeds with a warning");
    env.svc.audit.set_fail_after(None);
    let applied = ORIGINAL.replace("Keep answers short.", "Short.");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), applied);
    assert_eq!(res.status, BlockStatus::Applied);
    assert_eq!(env.svc.doc(&doc.doc_id).unwrap().blocks[0].status, BlockStatus::Applied);
    let backup = res.backup_path.clone().unwrap();
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), ORIGINAL);
    let a = env.audit_entries();
    let actions: Vec<AuditAction> = a.iter().map(|e| e.action).collect();
    assert_eq!(actions, [AuditAction::Import, AuditAction::ApplyIntent], "no apply entry was written");
    let intent = &a[1];
    assert_eq!(res.audit_id, intent.id, "result points at the intent");
    assert_eq!(intent.hash_after, res.hash_after, "intent records the expected hashAfter");
    // Undo from intent + backup restores the original.
    let u = env.svc.undo(&res.audit_id, &ctx).unwrap();
    assert_eq!(u.status, BlockStatus::Undone);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), ORIGINAL);
    assert_eq!(env.audit_entries().last().unwrap().action, AuditAction::Undo);
    // A second undo of the same intent is refused (superseded by the undo entry).
    assert_eq!(env.svc.undo(&res.audit_id, &ctx).unwrap_err().code, ErrorCode::EInvalidState);
}

/// An intent whose `apply` entry exists cannot be undone directly (undo the apply entry).
#[test]
fn recorded_intent_is_not_undoable() {
    let mut env = Env::new();
    env.write("notes.md", ORIGINAL);
    let doc = env.import(&learning_doc(&p_block(1, "notes.md", "patch", "`Keep answers short.`", "`Short.`")));
    let r = doc.blocks[0].block_ref.clone();
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&r, &ctx).unwrap();
    env.svc.approve(&r, p.hash_before.as_deref(), &ctx).unwrap();
    let intent_id = env.audit_entries().iter().find(|e| e.action == AuditAction::ApplyIntent).unwrap().id.clone();
    assert_eq!(env.svc.undo(&intent_id, &ctx).unwrap_err().code, ErrorCode::EInvalidState);
}
