//! Checkpoints: what one agent run (one user message) changed, so the user can put it back.
//!
//! Before the first write of a file in a run, a copy of the file as it was goes to
//! `<agent home>/checkpoints/<session>/<checkpoint id>/<n>.snap`, with `checkpoint.json` next to it. Files the run
//! created are listed without a copy. Rewinding a checkpoint
//! * puts the old content back, after copying what is there now to `<file>.rewound.<time>`, and
//! * moves a file the run created aside to `<file>.rewound.<time>`.
//!
//! Nothing is deleted, nothing is overwritten without a copy, and a file that was edited again after the run is
//! left alone (rewind the newer run first). Only changes made through the agent's file tools are covered: what
//! `run_command` or a git tool did is not.

use crate::agent::tools::{is_secret_path};
use crate::audit::AuditLog;
use crate::error::{err, CmdResult};
use crate::fs_guard;
use crate::model::*;
use crate::util::{rfc3339, sha256_hex, Clock};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A file larger than this is not saved, so the write is refused instead of left without a way back.
pub const MAX_SNAPSHOT_BYTES: u64 = 16 * 1024 * 1024;
/// Checkpoints listed per session (newest first).
pub const LIST_LIMIT: usize = 50;
const FILE: &str = "checkpoint.json";

pub fn session_dir(agent_home: &Path, session_id: &str) -> PathBuf {
    agent_home.join("checkpoints").join(session_id)
}

/// Ids are made here (hex), and an id that arrives from outside must look the same.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit())
}

fn io(what: &str, e: &std::io::Error) -> CommandError {
    CommandError::io(what, e)
}

fn save(dir: &Path, cp: &Checkpoint) -> CmdResult<()> {
    let bytes = serde_json::to_vec_pretty(cp).map_err(|e| err(ErrorCode::EIo, format!("cannot write the checkpoint: {e}")))?;
    fs_guard::atomic_write(&dir.join(FILE), &bytes)
}

fn load(dir: &Path) -> Option<Checkpoint> {
    serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
}

fn hash_of(p: &Path) -> Option<String> {
    std::fs::read(p).ok().map(|b| sha256_hex(&b))
}

/// Collects the files of one run. Lives as long as the run; shared by the main loop and its sub agents.
pub struct Recorder {
    dir: PathBuf,
    state: Mutex<Checkpoint>,
}

impl Recorder {
    pub fn new(agent_home: &Path, session_id: &str, label: &str, ts: String) -> Recorder {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let label: String = label.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(100).collect();
        Recorder {
            dir: session_dir(agent_home, session_id).join(&id),
            state: Mutex::new(Checkpoint { id, session_id: session_id.to_string(), ts, label, files: Vec::new(), rewound_at: None }),
        }
    }

    pub fn id(&self) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).id.clone()
    }

    /// Call before a write tool changes `canon`. The first call per file saves it; later calls do nothing.
    /// An error means the file could not be saved: the caller must not write.
    pub fn before(&self, canon: &Path, exists: bool) -> CmdResult<()> {
        let path = fs_guard::display_path(canon);
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if st.files.iter().any(|f| f.path == path) {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| io("create the checkpoint folder", &e))?;
        let mut file = CheckpointFile { path, existed: exists, snapshot: None, hash_before: None, hash_after: None, rewound: None };
        if exists {
            let len = std::fs::metadata(canon).map_err(|e| io("read the file before changing it", &e))?.len();
            if len > MAX_SNAPSHOT_BYTES {
                return Err(err(ErrorCode::ELimit, format!("the file is larger than {} MiB, so no checkpoint can be saved; not changed", MAX_SNAPSHOT_BYTES / 1024 / 1024)));
            }
            let bytes = std::fs::read(canon).map_err(|e| io("read the file before changing it", &e))?;
            let name = format!("{}.snap", st.files.len() + 1);
            std::fs::write(self.dir.join(&name), &bytes).map_err(|e| io("save the checkpoint copy", &e))?;
            file.hash_before = Some(sha256_hex(&bytes));
            file.snapshot = Some(name);
        }
        st.files.push(file);
        save(&self.dir, &st)
    }

    /// Call after a write: remembers what the file looks like now, so a later change by someone else is noticed.
    pub fn after(&self, canon: &Path) {
        let path = fs_guard::display_path(canon);
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let h = hash_of(canon);
        if let Some(f) = st.files.iter_mut().find(|f| f.path == path) {
            f.hash_after = h;
            let _ = save(&self.dir, &st);
        }
    }
}

/// A file the run did not really change (the write failed, or wrote the same bytes) is not worth listing.
fn changed(f: &CheckpointFile) -> bool {
    if f.existed { f.hash_after != f.hash_before } else { f.hash_after.is_some() }
}

/// The checkpoints of a session, newest first, each with the current state of its files.
pub fn list(agent_home: &Path, session_id: &str) -> Vec<CheckpointView> {
    let Ok(rd) = std::fs::read_dir(session_dir(agent_home, session_id)) else { return Vec::new() };
    let mut all: Vec<Checkpoint> = rd.flatten().filter_map(|e| load(&e.path())).filter(|c| !c.files.is_empty() && c.session_id == session_id).collect();
    all.sort_by(|a, b| b.ts.cmp(&a.ts));
    all.truncate(LIST_LIMIT);
    for cp in &mut all {
        cp.files.retain(|f| changed(f));
    }
    all.retain(|c| !c.files.is_empty());
    all.into_iter()
        .map(|cp| {
            let states = cp
                .files
                .iter()
                .map(|f| {
                    if f.rewound.is_some() {
                        "done"
                    } else {
                        match hash_of(Path::new(&f.path)) {
                            None => "missing",
                            Some(h) if Some(&h) == f.hash_after.as_ref() => "ready",
                            Some(_) => "changed",
                        }
                    }
                    .to_string()
                })
                .collect();
            CheckpointView { checkpoint: cp, states }
        })
        .collect()
}

/// What may be rewound is checked again now: the folders and the app's own paths may have changed since the run.
pub struct RewindCtx<'a> {
    pub agent_home: &'a Path,
    pub roots: &'a [PathBuf],
    pub protected: &'a [PathBuf],
    pub clock: &'a Clock,
    pub audit: &'a AuditLog,
}

fn refusal(ctx: &RewindCtx, p: &Path) -> Option<String> {
    let canon = match fs_guard::guard_read(p, ctx.roots) {
        Ok(c) => c,
        Err(e) => return Some(format!("outside the allowed folders or a link ({})", e.message)),
    };
    if is_secret_path(&canon) {
        return Some("looks like it holds secrets".into());
    }
    if ctx.protected.iter().any(|q| fs_guard::is_within(&canon, q) || fs_guard::is_within(q, &canon)) {
        return Some("belongs to the app".into());
    }
    None
}

fn audit(ctx: &RewindCtx, cp: &Checkpoint, f: &CheckpointFile, result: Result<(), &str>, after: Option<String>) -> CmdResult<()> {
    let mut e = AuditLog::entry(AuditAction::AgentRewind, rfc3339(&(ctx.clock)()));
    e.target_path = Some(f.path.clone());
    e.hash_before = f.hash_after.clone();
    e.hash_after = after;
    e.reason = Some(format!("rewind checkpoint {}", cp.id));
    match result {
        Ok(()) => e.message = Some("restored".into()),
        Err(why) => {
            e.result = AuditResult::Error;
            e.message = Some(format!("skipped: {why}"));
        }
    }
    ctx.audit.append(&e)
}

/// Put the files of one checkpoint back. Files that cannot be restored safely are skipped and listed in `notes`.
pub fn rewind(ctx: &RewindCtx, session_id: &str, id: &str) -> CmdResult<RewindResult> {
    crate::agent::validate_session_id(session_id)?;
    if !valid_id(id) {
        return Err(err(ErrorCode::EParse, "invalid checkpoint id"));
    }
    let dir = session_dir(ctx.agent_home, session_id).join(id);
    let mut cp = load(&dir).filter(|c| c.session_id == session_id && c.id == id).ok_or_else(|| err(ErrorCode::ENotFound, "checkpoint not found"))?;
    let stamp = (ctx.clock)().format("%Y%m%d-%H%M%S").to_string();
    let (mut restored, mut skipped) = (0u32, 0u32);
    let mut notes = Vec::new();
    // Newest change first, so a file the run wrote twice is handled once from its first state.
    for i in (0..cp.files.len()).rev() {
        let f = cp.files[i].clone();
        if f.rewound.is_some() || !changed(&f) {
            continue;
        }
        let shown = Path::new(&f.path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.path.clone());
        let outcome = restore_one(ctx, &dir, &f, &stamp);
        match outcome {
            Ok(after) => {
                restored += 1;
                cp.files[i].rewound = Some("restored".into());
                audit(ctx, &cp, &f, Ok(()), after).map_err(|e| err(ErrorCode::EAudit, format!("a file was restored but its audit entry failed: {}", e.message)))?;
            }
            Err(why) => {
                skipped += 1;
                notes.push(format!("{shown}: {why}"));
                audit(ctx, &cp, &f, Err(&why), None).ok();
            }
        }
    }
    if restored > 0 {
        cp.rewound_at = Some(rfc3339(&(ctx.clock)()));
    }
    save(&dir, &cp)?;
    Ok(RewindResult { restored, skipped, notes })
}

/// `Ok(hash after)` when the file is back as it was; `Err(why)` when it was left alone.
fn restore_one(ctx: &RewindCtx, dir: &Path, f: &CheckpointFile, stamp: &str) -> Result<Option<String>, String> {
    let p = PathBuf::from(&f.path);
    if !p.exists() {
        return Err("the file is gone".into());
    }
    if let Some(why) = refusal(ctx, &p) {
        return Err(why);
    }
    let now = hash_of(&p).ok_or("cannot read the file")?;
    if Some(&now) != f.hash_after.as_ref() {
        return Err("edited after this run (rewind the newer change first)".into());
    }
    if f.existed {
        let name = f.snapshot.as_deref().ok_or("no saved copy")?;
        if name.contains(['/', '\\']) {
            return Err("bad checkpoint".into());
        }
        let old = std::fs::read(dir.join(name)).map_err(|e| format!("the saved copy cannot be read: {e}"))?;
        if Some(sha256_hex(&old)) != f.hash_before {
            return Err("the saved copy was changed".into());
        }
        fs_guard::backup_copy(&p, "rewound", stamp).map_err(|e| format!("cannot keep the current version: {}", e.message))?;
        fs_guard::atomic_write(&p, &old).map_err(|e| format!("cannot write the file: {}", e.message))?;
        Ok(f.hash_before.clone())
    } else {
        fs_guard::rename_to_free_sibling(&p, "rewound", stamp).map_err(|e| format!("cannot move the file aside: {}", e.message))?;
        Ok(None)
    }
}
