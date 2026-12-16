//! Parser on the real curator sample (T1-skill-audit.md), the two agent templates and a synthetic
//! learning-review sample (T2 §5.8).

mod common;
use common::*;
use hermes_companion_lib::model::*;
use hermes_companion_lib::proposals::parser;

fn curator() -> parser::ParseOutput {
    assert_matches_original("T1-skill-audit.md", ".harness/work/curator-run/outputs/T1-skill-audit.md");
    parser::parse(&read_fixture("T1-skill-audit.md"), "doc").expect("curator sample parses")
}

fn block<'a>(out: &'a parser::ParseOutput, id: &str) -> &'a ProposalBlock {
    out.blocks.iter().find(|b| b.block_id == id).unwrap_or_else(|| panic!("block {id} missing"))
}

fn errors(b: &ProposalBlock) -> Vec<&ParseIssue> {
    b.issues.iter().filter(|i| i.severity == Severity::Error).collect()
}

fn codes(b: &ProposalBlock) -> Vec<String> {
    b.issues.iter().map(|i| i.code.clone()).collect()
}

/// Lines inside the first ```markdown fence of an agent file, as a standalone document.
fn template_of(fixture_name: &str) -> String {
    let text = read_fixture(fixture_name);
    let mut out = Vec::new();
    let mut inside = false;
    for l in text.lines() {
        if l.starts_with("```markdown") {
            inside = true;
            continue;
        }
        if inside && l.starts_with("```") {
            break;
        }
        if inside {
            out.push(l);
        }
    }
    assert!(!out.is_empty());
    out.join("\n")
}

#[test]
fn curator_a1_merge_with_qualifier() {
    let out = curator();
    let b = block(&out, "A1");
    assert_eq!(b.kind, Some(ProposalKind::Merge));
    assert_eq!(b.qualifier.as_deref(), Some("(dịch / viết câu tiếng Nhật cho công việc)"));
    let labels: Vec<&str> = b.fields.iter().map(|f| f.label.as_str()).collect();
    assert_eq!(labels, ["Members", "Why", "Proposed result", "Description mới", "Knowledge at risk"]);
    let why = &b.fields[1];
    assert_eq!(why.value.lines().count(), 3, "Why: {:?}", why.value);
    assert!(why.value.lines().all(|l| l.starts_with("- ")));
    assert!(b.issues.iter().any(|i| i.code == "W_EXTRA_FIELD" && i.line == 161));
    assert!(errors(b).is_empty(), "{:?}", b.issues);
    assert!(!b.applicable);
    assert_eq!(b.status, BlockStatus::Pending);
    assert_eq!(b.start_line, 145);
}

#[test]
fn curator_a4_fix_description_label_note() {
    let out = curator();
    let b = block(&out, "A4");
    assert_eq!(b.kind, Some(ProposalKind::FixDescription));
    assert_eq!(b.qualifier.as_deref(), Some("(`rpa-bd-dd-jp`)"));
    let pr = b.fields.iter().find(|f| f.label == "Proposed result").unwrap();
    assert_eq!(pr.label_note.as_deref(), Some("EN, ~560 ký tự"));
    assert!(pr.value.starts_with("> Create RPA"), "{}", pr.value);
    assert_eq!(pr.line, 193);
    assert!(errors(b).is_empty(), "{:?}", b.issues);
}

#[test]
fn curator_a7_kind_prefix_longest_match() {
    let out = curator();
    let b = block(&out, "A7");
    assert_eq!(b.kind, Some(ProposalKind::FixDescription));
    assert!(b.qualifier.as_deref().unwrap().starts_with("+ đối chiếu"));
    let pr = b.fields.iter().find(|f| f.label == "Proposed result").unwrap();
    assert_eq!(pr.value.lines().count(), 3);
    assert!(errors(b).is_empty(), "{:?}", b.issues);
}

#[test]
fn curator_a9_fix_agent() {
    let out = curator();
    let b = block(&out, "A9");
    assert_eq!(b.kind, Some(ProposalKind::FixAgent));
    assert_eq!(b.fields.len(), 4);
    assert!(errors(b).is_empty(), "{:?}", b.issues);
}

#[test]
fn curator_whole_document() {
    let out = curator();
    assert_eq!(out.format, ProposalFormat::SkillCurator);
    let ids: Vec<&str> = out.blocks.iter().map(|b| b.block_id.as_str()).collect();
    assert_eq!(ids, ["A1", "A2", "A3", "A4", "A5", "A6", "A7", "A8", "A9"]);
    let starts: Vec<u32> = out.blocks.iter().map(|b| b.start_line).collect();
    assert_eq!(starts, [145, 165, 182, 190, 197, 204, 211, 224, 230]);
    let all: Vec<&ParseIssue> = out.blocks.iter().flat_map(|b| b.issues.iter()).chain(out.issues.iter()).collect();
    assert_eq!(all.iter().filter(|i| i.severity == Severity::Error).count(), 0, "{all:?}");
    let mut extra: Vec<u32> = all.iter().filter(|i| i.code == "W_EXTRA_FIELD").map(|i| i.line).collect();
    extra.sort();
    assert_eq!(extra, [161, 178, 186]);
    // Inventory table rows (before the section) are not parsed; no block is applicable.
    assert!(out.blocks.iter().all(|b| !b.applicable && b.format == ProposalFormat::SkillCurator));
}

#[test]
fn learning_template_rejected() {
    assert_matches_original("learning-reviewer.agent.md", "agents/learning-reviewer.md");
    let out = parser::parse(&template_of("learning-reviewer.agent.md"), "doc").unwrap();
    assert_eq!(out.format, ProposalFormat::LearningReviewer);
    assert_eq!(out.blocks.len(), 1);
    let b = &out.blocks[0];
    assert_eq!(b.status, BlockStatus::Invalid);
    let c = codes(b);
    assert!(c.contains(&"E_PLACEHOLDER".to_string()), "{c:?}");
    assert!(c.contains(&"E_KIND".to_string()), "{c:?}");
    assert!(!b.applicable);
}

#[test]
fn curator_template_rejected() {
    assert_matches_original("skill-curator.agent.md", "agents/skill-curator.md");
    let out = parser::parse(&template_of("skill-curator.agent.md"), "doc").unwrap();
    assert_eq!(out.format, ProposalFormat::SkillCurator);
    assert_eq!(out.blocks.len(), 1);
    let b = &out.blocks[0];
    assert_eq!(b.status, BlockStatus::Invalid);
    let c = codes(b);
    assert!(c.contains(&"E_KIND".to_string()) && c.contains(&"E_PLACEHOLDER".to_string()), "{c:?}");
}

#[test]
fn agent_file_import_finds_nothing() {
    let e = parser::parse(&read_fixture("learning-reviewer.agent.md"), "doc").err().expect("must fail");
    assert_eq!(e.code, ErrorCode::EParse);
    assert_eq!(e.message, "unknown proposal format");
    // Through the service: the import fails and is still audited.
    let mut env = Env::new();
    let r = env.svc.import_bytes("learning-reviewer.md", read_fixture("learning-reviewer.agent.md").as_bytes());
    assert_eq!(r.unwrap_err().code, ErrorCode::EParse);
    let a = env.audit_entries();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].action, AuditAction::Import);
    assert_eq!(a[0].result, AuditResult::Error);
}

fn sample_env() -> (Env, ProposalDocument) {
    let mut env = Env::new();
    std::fs::copy(fixture("learning-reviewer.agent.md"), env.root.join("learning-reviewer.md")).unwrap();
    let doc = env.import(&read_fixture("learning-review-sample.md"));
    (env, doc)
}

#[test]
fn learning_synthetic_patch() {
    let (env, doc) = sample_env();
    assert_eq!(doc.format, ProposalFormat::LearningReviewer);
    let b = &doc.blocks[0];
    assert_eq!(b.block_id, "P1");
    assert_eq!(b.kind, Some(ProposalKind::Patch));
    assert_eq!(b.target.as_deref(), Some("learning-reviewer.md"));
    match &b.old {
        Some(OldSpec::Exact { text }) => assert!(text.starts_with("- \"Nothing to propose\" is valid")),
        o => panic!("unexpected old {o:?}"),
    }
    assert!(b.applicable, "{:?}", b.issues);
    let p = env.svc.preview(&b.block_ref, &env.ctx).unwrap();
    assert_eq!(p.match_count, Some(1));
    assert!(p.allowed, "{:?}", p.deny_reasons);
    assert_eq!(p.action, ApplyAction::Replace);
    assert!(p.hunks.iter().flat_map(|h| h.lines.iter()).any(|l| l.op == DiffOp::Add && l.text.contains("say in one line why")));
}

#[test]
fn learning_new_section_after() {
    let (mut env, doc) = sample_env();
    let b = &doc.blocks[1];
    assert_eq!(b.old, Some(OldSpec::SectionAfter { heading: "## Common mistakes".into() }));
    let p = env.svc.preview(&b.block_ref, &env.ctx).unwrap();
    assert!(p.allowed, "{:?}", p.deny_reasons);
    assert_eq!(p.action, ApplyAction::InsertAfterSection);
    let ctx = env.ctx.clone();
    env.svc.approve(&b.block_ref, p.hash_before.as_deref(), &ctx).unwrap();
    let after = std::fs::read_to_string(env.root.join("learning-reviewer.md")).unwrap();
    // "## Common mistakes" is the last section, so the new line lands at EOF after one blank line.
    assert!(after.ends_with("\n\n- Quoting Old text from memory instead of copying it from the target → copy it so it matches exactly once.\n"), "{after}");
}

#[test]
fn learning_multiline_old_requires_fence() {
    let doc = learning_doc("### P1 — `a.md` — patch\n- Signal: 1\n- Evidence: x:1\n- Old:\n  first line\n  second line\n- New: `b`\n");
    let out = parser::parse(&doc, "d").unwrap();
    let b = &out.blocks[0];
    assert!(codes(b).contains(&"E_OLD_MULTILINE".to_string()), "{:?}", b.issues);
    assert_eq!(b.status, BlockStatus::Invalid);
    assert!(!b.applicable);
}
