#![allow(dead_code)]
//! Shared test helpers: fixtures, temp environments with a fixed clock, collecting agent sink.
//! Everything writes inside `tempfile` dirs only.

use chrono::{Local, TimeZone};
use hermes_companion_lib::audit::AuditLog;
use hermes_companion_lib::agent::{AgentEvent, AgentSink};
use hermes_companion_lib::model::*;
use hermes_companion_lib::proposals::resolve::ApplyCtx;
use hermes_companion_lib::proposals::service::ProposalService;
use hermes_companion_lib::util::Clock;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// ROOT of the repository (app/src-tauri/../..).
pub fn repo_root() -> PathBuf {
    manifest_dir().join("..").join("..")
}

pub fn fixture(name: &str) -> PathBuf {
    manifest_dir().join("tests").join("fixtures").join(name)
}

pub fn read_fixture(name: &str) -> String {
    String::from_utf8(std::fs::read(fixture(name)).unwrap()).unwrap()
}

/// Compare a fixture with its ROOT original byte-for-byte when the original exists; skip otherwise.
pub fn assert_matches_original(fixture_name: &str, original_rel: &str) {
    let orig = repo_root().join(original_rel);
    match std::fs::read(&orig) {
        Ok(o) => assert_eq!(std::fs::read(fixture(fixture_name)).unwrap(), o, "fixture {fixture_name} differs from {original_rel}"),
        Err(_) => eprintln!("skip: original {original_rel} not found, fixture comparison skipped"),
    }
}

pub fn fixed_clock() -> Clock {
    Arc::new(|| Local.with_ymd_and_hms(2026, 12, 16, 10, 20, 30).single().unwrap())
}

pub const STAMP: &str = "20261216-102030";

pub struct Env {
    pub tmp: tempfile::TempDir,
    /// Allowed write root (also AGENT_HOME).
    pub root: PathBuf,
    /// App data dir (audit + inbox), outside the root.
    pub data: PathBuf,
    pub svc: ProposalService,
    pub ctx: ApplyCtx,
}

impl Env {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let audit = Arc::new(AuditLog::new(data.join("audit").join("audit.jsonl")));
        let svc = ProposalService::new(data.join("inbox"), audit, fixed_clock());
        let ctx = ApplyCtx { allowed_roots: vec![root.clone()], agent_home: root.clone(), home_dir: None, clock: fixed_clock() };
        Env { tmp, root, data, svc, ctx }
    }

    pub fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, content).unwrap();
        p
    }

    pub fn import(&mut self, text: &str) -> ProposalDocument {
        self.svc.import_bytes("test-proposals.md", text.as_bytes()).unwrap()
    }

    pub fn audit_entries(&self) -> Vec<AuditEntry> {
        self.svc.audit.read_all().unwrap()
    }

    pub fn audit_path(&self) -> PathBuf {
        self.svc.audit.path().to_path_buf()
    }
}

/// A learning-review document with the given P-blocks.
pub fn learning_doc(blocks: &str) -> String {
    format!("# Learning review — test\n## Summary\ntest\n## Proposals\n{blocks}\n## Dropped candidates\n- none\n")
}

/// One P-block with inline Old/New.
pub fn p_block(id: u32, target: &str, kind: &str, old: &str, new: &str) -> String {
    format!("### P{id} — `{target}` — {kind}\n- Signal: 1\n- Evidence: test:1\n- Old: {old}\n- New: {new}\n\n")
}

/// Files in a directory (names only, sorted).
pub fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    v.sort();
    v
}

#[derive(Default)]
pub struct CollectSink {
    pub events: Mutex<Vec<AgentEvent>>,
}

impl AgentSink for CollectSink {
    fn emit(&self, ev: AgentEvent) {
        self.events.lock().unwrap().push(ev);
    }
}

impl CollectSink {
    pub fn deltas(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Delta { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn statuses(&self) -> Vec<RunState> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Status(s) => Some(*s),
                _ => None,
            })
            .collect()
    }

    pub fn has_done(&self) -> bool {
        self.events.lock().unwrap().iter().any(|e| matches!(e, AgentEvent::Done { .. }))
    }

    pub fn error_code(&self) -> Option<ErrorCode> {
        self.events.lock().unwrap().iter().find_map(|e| match e {
            AgentEvent::Error(c) => Some(c.code),
            _ => None,
        })
    }
}

/// A fake `claude`: `--version` aside, it takes part in the control protocol like the real one (accepts the hook,
/// reads the user message) and then runs `body` with the prompt text on its stdin. The app's replies to requests the
/// body writes are read from fd 3.
#[allow(dead_code)]
pub fn claude_script(out: &std::path::Path, body: &str) -> String {
    format!(
        "#!/bin/sh\nOUT='{}'\nif [ \"$1\" = --version ]; then\n{body}\nexit $?\nfi\nexec 3<&0\nIFS= read -r init\nprintf '%s\\n' '{{\"type\":\"control_response\",\"response\":{{\"subtype\":\"success\",\"request_id\":\"athena-init\",\"response\":{{}}}}}}'\nIFS= read -r msg\nprintf '%s' \"$msg\" | python3 -I -c 'import json,sys; sys.stdout.write(json.loads(sys.stdin.read())[\"message\"][\"content\"][0][\"text\"])' | {{\n{body}\n}}\n",
        out.display()
    )
}

/// Everything a CLI run records into, under `home`.
#[allow(dead_code)]
pub fn cli_env(home: &std::path::Path, audit: &std::path::Path, clock: hermes_companion_lib::util::Clock) -> hermes_companion_lib::cli::CliEnv {
    use hermes_companion_lib::store::{memory::FileMemoryStore, sessions::SqliteSessionStore, skills::FileSkillStore};
    use std::sync::Arc;
    hermes_companion_lib::cli::CliEnv {
        sessions: Arc::new(SqliteSessionStore::new(home.to_path_buf(), clock.clone())),
        audit: Arc::new(hermes_companion_lib::audit::AuditLog::new(audit)),
        memory: Arc::new(FileMemoryStore::new(home.to_path_buf(), clock.clone())),
        skills: Arc::new(FileSkillStore::new(home.to_path_buf(), clock.clone())),
        session_allow: Default::default(),
        proposals: Arc::new(hermes_companion_lib::agent::NoProposals),
        on_limit: None,
        agent_home: home.to_path_buf(),
        protected: vec![home.to_path_buf(), audit.to_path_buf()],
        clock,
    }
}
