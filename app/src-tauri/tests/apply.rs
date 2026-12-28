//! Apply / reject / undo in temp dirs with a fixed clock (T2 §5.4-5.7, §8.1).

mod common;
use common::*;
use hermes_companion_lib::model::*;
use hermes_companion_lib::util::sha256_hex;

const ORIGINAL: &str = "# Skill\n\nAlways run the tests.\nKeep answers short.\n";

fn single(env: &mut Env, target: &str, kind: &str, old: &str, new: &str) -> String {
    let doc = env.import(&learning_doc(&p_block(1, target, kind, old, new)));
    doc.blocks[0].block_ref.clone()
}

fn approve(env: &mut Env, block_ref: &str) -> Result<ApplyResult, CommandError> {
    let ctx = env.ctx.clone();
    let p = env.svc.preview(block_ref, &ctx).unwrap();
    env.svc.approve(block_ref, p.hash_before.as_deref(), &ctx)
}

fn bak_files(dir: &std::path::Path) -> Vec<String> {
    names_in(dir).into_iter().filter(|n| n.contains(".bak.")).collect()
}

#[test]
fn approve_creates_backup_then_applies() {
    let mut env = Env::new();
    let target = env.write("skills/demo/SKILL.md", ORIGINAL);
    let r = single(&mut env, "skills/demo/SKILL.md", "patch", "`Keep answers short.`", "`Keep answers short and in Vietnamese.`");
    let preview = env.svc.preview(&r, &env.ctx).unwrap();
    assert!(preview.allowed && preview.match_count == Some(1));
    assert_eq!(preview.hash_before.as_deref(), Some(sha256_hex(ORIGINAL.as_bytes()).as_str()));
    let res = approve(&mut env, &r).unwrap();
    assert_eq!(res.status, BlockStatus::Applied);
    let backup = res.backup_path.clone().unwrap();
    let name = std::path::Path::new(&backup).file_name().unwrap().to_string_lossy().to_string();
    // FILE.bak.YYYYMMDD-HHMMSS
    let suffix = name.strip_prefix("SKILL.md.bak.").expect("backup name");
    assert_eq!(suffix.len(), 15);
    assert!(suffix[..8].chars().all(|c| c.is_ascii_digit()) && &suffix[8..9] == "-" && suffix[9..].chars().all(|c| c.is_ascii_digit()));
    assert_eq!(suffix, STAMP);
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), ORIGINAL);
    let after = std::fs::read_to_string(&target).unwrap();
    assert_eq!(after, ORIGINAL.replace("Keep answers short.", "Keep answers short and in Vietnamese."));
    assert_eq!(res.hash_before.as_deref(), Some(sha256_hex(ORIGINAL.as_bytes()).as_str()));
    assert_eq!(res.hash_after.as_deref(), Some(sha256_hex(after.as_bytes()).as_str()));
    // Audit: import, apply_intent, apply (with sha256 before/after and backup path).
    let a = env.audit_entries();
    let actions: Vec<AuditAction> = a.iter().map(|e| e.action).collect();
    assert_eq!(actions, [AuditAction::Import, AuditAction::ApplyIntent, AuditAction::Apply]);
    let ap = &a[2];
    assert_eq!(ap.id, res.audit_id);
    assert_eq!(ap.hash_before, res.hash_before);
    assert_eq!(ap.hash_after, res.hash_after);
    assert_eq!(ap.backup_path.as_deref(), Some(backup.as_str()));
    assert_eq!(env.svc.doc(&env.svc.list()[0].doc_id).unwrap().blocks[0].status, BlockStatus::Applied);
    // No temp files left behind.
    assert_eq!(names_in(target.parent().unwrap()), ["SKILL.md".to_string(), name]);
}

#[test]
fn backup_name_collision_suffix() {
    let mut env = Env::new();
    let target = env.write("notes.md", ORIGINAL);
    let dir = target.parent().unwrap().to_path_buf();
    std::fs::write(dir.join(format!("notes.md.bak.{STAMP}")), "older backup").unwrap();
    let r = single(&mut env, "notes.md", "patch", "`Always run the tests.`", "`Always run the full test suite.`");
    let res = approve(&mut env, &r).unwrap();
    assert!(res.backup_path.unwrap().ends_with(&format!("notes.md.bak.{STAMP}-1")));
    assert_eq!(std::fs::read_to_string(dir.join(format!("notes.md.bak.{STAMP}"))).unwrap(), "older backup");
}

#[test]
fn reject_changes_nothing() {
    let mut env = Env::new();
    let target = env.write("notes.md", ORIGINAL);
    let mtime = std::fs::metadata(&target).unwrap().modified().unwrap();
    let r = single(&mut env, "notes.md", "patch", "`Always run the tests.`", "`x`");
    let d = env.svc.reject(&r, Some("not useful")).unwrap();
    assert_eq!(d.status, BlockStatus::Rejected);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), ORIGINAL);
    assert_eq!(std::fs::metadata(&target).unwrap().modified().unwrap(), mtime);
    assert!(bak_files(&env.root).is_empty());
    let a = env.audit_entries();
    let last = a.last().unwrap();
    assert_eq!(last.action, AuditAction::Reject);
    assert_eq!(last.reason.as_deref(), Some("not useful"));
    assert_eq!(last.id, d.audit_id);
    // A rejected block cannot be approved afterwards.
    let ctx = env.ctx.clone();
    assert_eq!(env.svc.approve(&r, None, &ctx).unwrap_err().code, ErrorCode::EInvalidState);
}

#[test]
fn old_must_match_once() {
    let mut env = Env::new();
    let content = "a line\nrepeat me\nmiddle\nrepeat me\n";
    let target = env.write("notes.md", content);
    let doc = env.import(&learning_doc(&format!(
        "{}{}",
        p_block(1, "notes.md", "patch", "`not present`", "`x`"),
        p_block(2, "notes.md", "patch", "`repeat me`", "`x`")
    )));
    let ctx = env.ctx.clone();
    let p0 = env.svc.preview(&doc.blocks[0].block_ref, &ctx).unwrap();
    assert!(!p0.allowed);
    assert_eq!(p0.match_count, Some(0));
    assert_eq!(p0.deny_reasons[0].code, ErrorCode::EOldNotFound);
    let e0 = env.svc.approve(&doc.blocks[0].block_ref, p0.hash_before.as_deref(), &ctx).unwrap_err();
    assert_eq!(e0.code, ErrorCode::EOldNotFound);
    let p1 = env.svc.preview(&doc.blocks[1].block_ref, &ctx).unwrap();
    assert_eq!(p1.match_count, Some(2));
    assert_eq!(p1.deny_reasons[0].code, ErrorCode::EOldNotUnique);
    assert_eq!(p1.deny_reasons[0].detail.as_deref(), Some("lines 2, 4"));
    let e1 = env.svc.approve(&doc.blocks[1].block_ref, p1.hash_before.as_deref(), &ctx).unwrap_err();
    assert_eq!(e1.code, ErrorCode::EOldNotUnique);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), content);
    assert!(bak_files(&env.root).is_empty());
    // Refusals are audited as apply_failed; no intent was written.
    let a = env.audit_entries();
    assert!(a.iter().all(|e| e.action != AuditAction::ApplyIntent && e.action != AuditAction::Apply));
    assert_eq!(a.iter().filter(|e| e.action == AuditAction::ApplyFailed).count(), 2);
}

#[test]
fn refuses_synced_target() {
    let mut env = Env::new();
    let target = env.write("skills/synced/demo/SKILL.md", ORIGINAL);
    let r = single(&mut env, "skills/synced/demo/SKILL.md", "patch", "`Keep answers short.`", "`x`");
    let p = env.svc.preview(&r, &env.ctx).unwrap();
    assert!(!p.allowed);
    assert_eq!(p.deny_reasons[0].code, ErrorCode::EReadOnlyTarget);
    let ctx = env.ctx.clone();
    assert_eq!(env.svc.approve(&r, None, &ctx).unwrap_err().code, ErrorCode::EReadOnlyTarget);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), ORIGINAL);
    assert!(bak_files(target.parent().unwrap()).is_empty());
}

#[test]
fn refuses_outside_roots() {
    let mut env = Env::new();
    let outside_dir = env.tmp.path().join("outside");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let outside = outside_dir.join("notes.md");
    std::fs::write(&outside, ORIGINAL).unwrap();
    let r = single(&mut env, &outside.to_string_lossy(), "patch", "`Keep answers short.`", "`x`");
    let p = env.svc.preview(&r, &env.ctx).unwrap();
    assert_eq!(p.deny_reasons[0].code, ErrorCode::EPathDenied);
    let ctx = env.ctx.clone();
    assert_eq!(env.svc.approve(&r, None, &ctx).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), ORIGINAL);
}

#[test]
fn refuses_path_traversal() {
    let mut env = Env::new();
    let outside = env.tmp.path().join("escape.md");
    std::fs::write(&outside, ORIGINAL).unwrap();
    let r = single(&mut env, "../escape.md", "patch", "`Keep answers short.`", "`x`");
    let p = env.svc.preview(&r, &env.ctx).unwrap();
    assert!(!p.allowed);
    assert_eq!(p.deny_reasons[0].code, ErrorCode::EPathDenied);
    let ctx = env.ctx.clone();
    assert_eq!(env.svc.approve(&r, None, &ctx).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), ORIGINAL);
}

/// Review F1: a UNC proposal target is refused at preview and approve (no SMB access).
#[test]
fn refuses_unc_target() {
    let mut env = Env::new();
    for t in [r"\\attacker.invalid\share\x.md", "//attacker.invalid/share/x.md"] {
        let r = single(&mut env, t, "patch", "`Keep answers short.`", "`x`");
        let ctx = env.ctx.clone();
        let p = env.svc.preview(&r, &ctx).unwrap();
        assert!(!p.allowed);
        assert_eq!(p.deny_reasons[0].code, ErrorCode::EPathDenied, "{t}");
        assert_eq!(env.svc.approve(&r, None, &ctx).unwrap_err().code, ErrorCode::EPathDenied, "{t}");
    }
    // Importing from a UNC path is refused by the read guard as well.
    let roots = [env.root.clone()];
    let e = env.svc.import_path(std::path::Path::new(r"\\attacker.invalid\share\proposals.md"), &roots).unwrap_err();
    assert_eq!(e.code, ErrorCode::EPathDenied);
}

#[test]
fn stale_hash_refused() {
    let mut env = Env::new();
    let target = env.write("notes.md", ORIGINAL);
    let r = single(&mut env, "notes.md", "patch", "`Keep answers short.`", "`x`");
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&r, &ctx).unwrap();
    // The file changes after the preview (the Old text is still unique).
    let changed = format!("{ORIGINAL}Extra line.\n");
    std::fs::write(&target, &changed).unwrap();
    assert_eq!(env.svc.approve(&r, p.hash_before.as_deref(), &ctx).unwrap_err().code, ErrorCode::EStale);
    assert_eq!(env.svc.approve(&r, None, &ctx).unwrap_err().code, ErrorCode::EStale);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), changed);
    assert!(bak_files(&env.root).is_empty());
}

#[test]
fn insert_after_section() {
    let mut env = Env::new();
    let content = "# T\n## A\nalpha\n\n## B\nbeta\n### B1\nsub\n## C\ngamma\n";
    let target = env.write("notes.md", content);
    let r = single(&mut env, "notes.md", "patch", "new section after `## B`", "`- new rule`");
    approve(&mut env, &r).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "# T\n## A\nalpha\n\n## B\nbeta\n### B1\nsub\n\n- new rule\n\n## C\ngamma\n");
}

#[test]
fn memory_append_and_limit() {
    let mut env = Env::new();
    let content = "First fact.\n§\nSecond fact.\n";
    let mem = env.write("memories/MEMORY.md", content);
    let doc = env.import(&learning_doc(&format!(
        "{}{}",
        p_block(1, "MEMORY.md", "memory", "new entry", "`Third fact.`"),
        p_block(2, "MEMORY.md", "memory", "new entry", &format!("`{}`", "x".repeat(32_000)))
    )));
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&doc.blocks[0].block_ref, &ctx).unwrap();
    assert_eq!(p.action, ApplyAction::AppendEntry);
    env.svc.approve(&doc.blocks[0].block_ref, p.hash_before.as_deref(), &ctx).unwrap();
    let after = std::fs::read_to_string(&mem).unwrap();
    assert_eq!(after, "First fact.\n§\nSecond fact.\n§\nThird fact.\n");
    let p2 = env.svc.preview(&doc.blocks[1].block_ref, &ctx).unwrap();
    assert!(!p2.allowed);
    assert_eq!(p2.deny_reasons[0].code, ErrorCode::ELimit);
    assert_eq!(std::fs::read_to_string(&mem).unwrap(), after);

    // Exactly at the limit is fine; one more char is E_LIMIT.
    let mut env2 = Env::new();
    let base = "y".repeat(31_990);
    let mem2 = env2.write("memories/MEMORY.md", &base);
    // base + "\n§\n" (3 chars) + new: 31990 + 3 + 7 = 32000 ok; + 8 = 32001 refused.
    let doc2 = env2.import(&learning_doc(&format!(
        "{}{}",
        p_block(1, "MEMORY.md", "memory", "new entry", "`1234567`"),
        p_block(2, "MEMORY.md", "memory", "new entry", "`12345678`")
    )));
    let ctx2 = env2.ctx.clone();
    let ok = env2.svc.preview(&doc2.blocks[0].block_ref, &ctx2).unwrap();
    assert!(ok.allowed, "{:?}", ok.deny_reasons);
    let bad = env2.svc.preview(&doc2.blocks[1].block_ref, &ctx2).unwrap();
    assert_eq!(bad.deny_reasons[0].code, ErrorCode::ELimit);
    assert!(bad.deny_reasons[0].message.contains("32001"));
    assert_eq!(std::fs::read_to_string(&mem2).unwrap(), base);
}

#[test]
fn create_file_refuses_existing() {
    let mut env = Env::new();
    let existing = env.write("skills/demo/references/topic.md", "keep me\n");
    let doc = env.import(&learning_doc(&format!(
        "{}{}",
        p_block(1, "skills/demo/references/topic.md", "reference", "new file", "`# Topic`"),
        p_block(2, "skills/demo/references/new-topic.md", "reference", "new file", "`# New topic`")
    )));
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&doc.blocks[0].block_ref, &ctx).unwrap();
    assert!(!p.allowed);
    assert_eq!(p.deny_reasons[0].code, ErrorCode::ETargetExists);
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "keep me\n");
    let p2 = env.svc.preview(&doc.blocks[1].block_ref, &ctx).unwrap();
    assert!(p2.allowed, "{:?}", p2.deny_reasons);
    assert_eq!(p2.action, ApplyAction::CreateFile);
    let res = env.svc.approve(&doc.blocks[1].block_ref, None, &ctx).unwrap();
    assert!(res.backup_path.is_none());
    assert_eq!(std::fs::read_to_string(env.root.join("skills/demo/references/new-topic.md")).unwrap(), "# New topic\n");
}

#[test]
fn curator_block_acknowledge_writes_nothing() {
    let mut env = Env::new();
    let before = names_in(&env.root);
    let doc = env.import(&read_fixture("T1-skill-audit.md"));
    let r = doc.blocks[0].block_ref.clone();
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&r, &ctx).unwrap();
    assert_eq!(p.action, ApplyAction::None);
    assert!(p.hunks.is_empty());
    let res = env.svc.approve(&r, None, &ctx).unwrap();
    assert_eq!(res.status, BlockStatus::Acknowledged);
    assert!(res.target_path.is_none() && res.backup_path.is_none());
    assert_eq!(names_in(&env.root), before);
    let a = env.audit_entries();
    assert_eq!(a.last().unwrap().action, AuditAction::Acknowledge);
    assert!(a.iter().all(|e| e.action != AuditAction::ApplyIntent));
}

#[test]
fn undo_restores_backup() {
    let mut env = Env::new();
    let target = env.write("notes.md", ORIGINAL);
    let r = single(&mut env, "notes.md", "patch", "`Keep answers short.`", "`Keep answers very short.`");
    let res = approve(&mut env, &r).unwrap();
    let applied = std::fs::read_to_string(&target).unwrap();
    let ctx = env.ctx.clone();
    let u = env.svc.undo(&res.audit_id, &ctx).unwrap();
    assert_eq!(u.status, BlockStatus::Undone);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), ORIGINAL);
    // The applied version was backed up again (never overwritten, never deleted).
    let baks = bak_files(&env.root);
    assert_eq!(baks.len(), 2, "{baks:?}");
    assert_eq!(std::fs::read_to_string(u.backup_path.unwrap()).unwrap(), applied);
    assert_eq!(env.audit_entries().last().unwrap().action, AuditAction::Undo);
    // Second undo is refused.
    assert_eq!(env.svc.undo(&res.audit_id, &ctx).unwrap_err().code, ErrorCode::EInvalidState);
}

#[test]
fn undo_refused_when_target_changed() {
    let mut env = Env::new();
    let target = env.write("notes.md", ORIGINAL);
    let r = single(&mut env, "notes.md", "patch", "`Keep answers short.`", "`Keep answers very short.`");
    let res = approve(&mut env, &r).unwrap();
    std::fs::write(&target, "edited by user\n").unwrap();
    let ctx = env.ctx.clone();
    assert_eq!(env.svc.undo(&res.audit_id, &ctx).unwrap_err().code, ErrorCode::EStale);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "edited by user\n");
}

#[test]
fn undo_created_file_renames_not_deletes() {
    let mut env = Env::new();
    std::fs::create_dir_all(env.root.join("skills/demo")).unwrap();
    let r = single(&mut env, "skills/demo/new.md", "new skill", "new file", "`# New`");
    let ctx = env.ctx.clone();
    let res = env.svc.approve(&r, None, &ctx).unwrap();
    let created = env.root.join("skills/demo/new.md");
    assert!(created.exists());
    let u = env.svc.undo(&res.audit_id, &ctx).unwrap();
    assert!(!created.exists());
    let renamed = u.backup_path.unwrap();
    assert!(renamed.ends_with(&format!("new.md.undone.{STAMP}")), "{renamed}");
    assert_eq!(std::fs::read_to_string(&renamed).unwrap(), "# New\n");
}

/// Review F8: the undo rename never replaces an existing file.
#[test]
fn undo_rename_never_replaces_existing() {
    use hermes_companion_lib::fs_guard::rename_noclobber;
    // The primitive: renaming onto an existing name fails with AlreadyExists; both files intact.
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("a.md");
    let b = t.path().join("b.md");
    std::fs::write(&a, "A").unwrap();
    std::fs::write(&b, "B").unwrap();
    assert_eq!(rename_noclobber(&a, &b).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "A");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "B");
    let c = t.path().join("c.md");
    rename_noclobber(&a, &c).unwrap();
    assert!(!a.exists());
    assert_eq!(std::fs::read_to_string(&c).unwrap(), "A");

    // Through undo: the first free name is taken by a user file; it is kept and `-1` is used.
    let mut env = Env::new();
    std::fs::create_dir_all(env.root.join("skills/demo")).unwrap();
    let r = single(&mut env, "skills/demo/new.md", "new skill", "new file", "`# New`");
    let ctx = env.ctx.clone();
    let res = env.svc.approve(&r, None, &ctx).unwrap();
    let occupied = env.root.join(format!("skills/demo/new.md.undone.{STAMP}"));
    std::fs::write(&occupied, "user file\n").unwrap();
    let u = env.svc.undo(&res.audit_id, &ctx).unwrap();
    assert!(u.backup_path.unwrap().ends_with(&format!("new.md.undone.{STAMP}-1")));
    assert_eq!(std::fs::read_to_string(&occupied).unwrap(), "user file\n");
    assert!(!env.root.join("skills/demo/new.md").exists());
}

#[test]
fn crlf_target_matching() {
    let mut env = Env::new();
    let content = "# T\r\nline one\r\nline two\r\n";
    let target = env.write("notes.md", content);
    let doc = env.import(&learning_doc("### P1 — `notes.md` — patch\n- Signal: 1\n- Evidence: t:1\n- Old:\n  ```\n  line one\n  line two\n  ```\n- New:\n  ```\n  line one\n  line 1.5\n  line two\n  ```\n"));
    let r = doc.blocks[0].block_ref.clone();
    let res = approve(&mut env, &r).unwrap();
    assert_eq!(res.status, BlockStatus::Applied);
    assert_eq!(std::fs::read(&target).unwrap(), b"# T\r\nline one\r\nline 1.5\r\nline two\r\n");
}

#[test]
fn atomic_write_failure_leaves_target() {
    let mut env = Env::new();
    let target = env.write("locked/notes.md", ORIGINAL);
    let dir = target.parent().unwrap().to_path_buf();
    let r = single(&mut env, "locked/notes.md", "patch", "`Keep answers short.`", "`x`");
    let ctx = env.ctx.clone();
    let p = env.svc.preview(&r, &ctx).unwrap();
    // Simulate a failing rename: read-only target (Windows refuses to replace it) or read-only dir (Unix).
    #[cfg(windows)]
    let lock_path = target.clone();
    #[cfg(not(windows))]
    let lock_path = dir.clone();
    let mut perm = std::fs::metadata(&lock_path).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&lock_path, perm.clone()).unwrap();
    let result = env.svc.approve(&r, p.hash_before.as_deref(), &ctx);
    perm.set_readonly(false);
    std::fs::set_permissions(&lock_path, perm).unwrap();
    match result {
        Err(e) => {
            assert_eq!(std::fs::read_to_string(&target).unwrap(), ORIGINAL);
            // Only the target and (possibly) its backup remain: no temp file left behind.
            assert!(names_in(&dir).iter().all(|n| n == "notes.md" || n.starts_with("notes.md.bak.")), "{:?}", names_in(&dir));
            let a = env.audit_entries();
            let last = a.last().unwrap();
            assert_eq!(last.action, AuditAction::ApplyFailed);
            assert_eq!(last.error_code, Some(e.code));
            assert_eq!(env.svc.doc(&env.svc.list()[0].doc_id).unwrap().blocks[0].status, BlockStatus::Failed);
        }
        Ok(_) => eprintln!("skip: this platform/user can write through the read-only flag; failure not simulated"),
    }
}

// ------------------------------------------------------------------ the app's own skills and memories

/// The working folder is somewhere else; the skills and memories live in AGENT_HOME, as in the app.
fn env_with_separate_agent_home() -> Env {
    let mut env = Env::new();
    let work = env.tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    env.ctx.allowed_roots = vec![work];
    env
}

#[test]
fn a_proposal_can_patch_the_apps_own_skill_by_relative_or_absolute_path() {
    for absolute in [false, true] {
        let mut env = env_with_separate_agent_home();
        let target = env.write("skills/orchestration/SKILL.md", ORIGINAL);
        let path = if absolute { target.to_string_lossy().to_string() } else { "skills/orchestration/SKILL.md".to_string() };
        let r = single(&mut env, &path, "patch", "`Keep answers short.`", "`Keep answers short and in Vietnamese.`");
        let preview = env.svc.preview(&r, &env.ctx).unwrap();
        assert!(preview.allowed, "absolute={absolute}: {preview:?}");
        let res = approve(&mut env, &r).unwrap();
        assert_eq!(res.status, BlockStatus::Applied);
        assert!(std::fs::read_to_string(&target).unwrap().contains("and in Vietnamese"));
        // And it can be undone.
        let ctx = env.ctx.clone();
        env.svc.undo(&res.audit_id, &ctx).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), ORIGINAL);
    }
}

#[test]
fn only_skills_and_memories_of_the_agent_home_are_reachable_not_its_other_files() {
    let mut env = env_with_separate_agent_home();
    env.write("notes.md", ORIGINAL);
    env.write("skills/synced/demo/SKILL.md", ORIGINAL);
    // Next to the skills, inside AGENT_HOME but not a skill or a memory: not a target.
    let r = single(&mut env, "notes.md", "patch", "`Keep answers short.`", "`x`");
    let p = env.svc.preview(&r, &env.ctx).unwrap();
    assert!(!p.allowed, "{p:?}");
    // The read-only cache of synced skills stays read-only.
    let r = single(&mut env, "skills/synced/demo/SKILL.md", "patch", "`Keep answers short.`", "`x`");
    assert!(!env.svc.preview(&r, &env.ctx).unwrap().allowed);
    assert_eq!(std::fs::read_to_string(env.root.join("notes.md")).unwrap(), ORIGINAL);
}

#[test]
fn a_skill_script_is_applied_with_a_warning_and_undone() {
    let mut env = Env::new();
    let original = "def main():\r\n    return 1\r\n";
    let target = env.write("skills/demo/scripts/run.py", original);
    let r = single(&mut env, "skills/demo/scripts/run.py", "patch", "`return 1`", "`return 2`");
    let preview = env.svc.preview(&r, &env.ctx).unwrap();
    assert!(preview.allowed && preview.warnings.len() == 1, "{:?} {:?}", preview.deny_reasons, preview.warnings);
    let res = approve(&mut env, &r).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), original.replace("return 1", "return 2"));
    let ctx = env.ctx.clone();
    env.svc.undo(&res.audit_id, &ctx).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), original);
}
