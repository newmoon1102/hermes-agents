//! Target resolution for learning-reviewer blocks (T2 §5.4 "Target resolution").

use crate::error::{err, CmdResult};
use crate::fs_guard;
use crate::model::*;
use crate::util::Clock;
use std::path::{Path, PathBuf};

/// Everything the apply engine needs from settings, plus an injectable clock.
#[derive(Clone)]
pub struct ApplyCtx {
    /// Write allowlist (settings.allowedRoots).
    pub allowed_roots: Vec<PathBuf>,
    /// AGENT_HOME (memory proposals target `agent_home/memories/<name>`).
    pub agent_home: PathBuf,
    /// Home dir for `~` expansion.
    pub home_dir: Option<PathBuf>,
    pub clock: Clock,
}

impl ApplyCtx {
    pub fn from_settings(s: &AppSettings, agent_home: PathBuf, clock: Clock) -> Self {
        ApplyCtx {
            allowed_roots: s.allowed_roots.iter().map(PathBuf::from).collect(),
            agent_home,
            home_dir: dirs::home_dir(),
            clock,
        }
    }
}

fn is_memory_name(t: &str) -> bool {
    t.eq_ignore_ascii_case("MEMORY.md") || t.eq_ignore_ascii_case("USER.md")
}

/// Resolve a block target to one candidate path (not yet canonicalized or guarded).
pub fn resolve_target(target: &str, kind: Option<ProposalKind>, creating: bool, ctx: &ApplyCtx) -> CmdResult<PathBuf> {
    let t = target.trim().trim_matches('`').trim();
    // Lexical only (UNC/`//host` refused unless it is a configured root's server+share); no
    // filesystem call happens for an absolute target before the guard's lexical under-root check.
    let mut unc_ok_roots = ctx.allowed_roots.clone();
    unc_ok_roots.push(ctx.agent_home.clone());
    fs_guard::check_raw_roots(t, &unc_ok_roots)?;
    // `~` expansion.
    let expanded: Option<PathBuf> = if t == "~" {
        ctx.home_dir.clone()
    } else if let Some(rest) = t.strip_prefix("~/").or_else(|| t.strip_prefix("~\\")) {
        ctx.home_dir.as_ref().map(|h| h.join(rest))
    } else {
        None
    };
    if let Some(p) = expanded {
        return Ok(p);
    }
    let p = Path::new(t);
    if p.is_absolute() {
        return Ok(p.to_path_buf());
    }
    // Relative: join to each allowed root (plus AGENT_HOME for memory).
    let mut bases: Vec<PathBuf> = ctx.allowed_roots.clone();
    let mut joined: Vec<PathBuf> = Vec::new();
    if kind == Some(ProposalKind::Memory) {
        if is_memory_name(t) {
            joined.push(ctx.agent_home.join("memories").join(t));
            for r in &ctx.allowed_roots {
                joined.push(r.join("memories").join(t));
            }
        }
        bases.push(ctx.agent_home.clone());
    }
    for b in &bases {
        joined.push(b.join(p));
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut candidates: Vec<PathBuf> = Vec::new();
    for c in joined {
        let ok = if creating {
            !c.exists() && c.parent().map(|d| d.is_dir()).unwrap_or(false)
        } else {
            c.is_file()
        };
        if !ok {
            continue;
        }
        let key = if creating {
            std::fs::canonicalize(c.parent().unwrap_or(&c)).ok().map(|d| d.join(c.file_name().unwrap_or_default()))
        } else {
            std::fs::canonicalize(&c).ok()
        };
        let key = key.unwrap_or_else(|| c.clone());
        if !seen.iter().any(|s| fs_guard::same_path(s, &key)) {
            seen.push(key);
            candidates.push(c);
        }
    }
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        0 if creating && ctx.allowed_roots.len() == 1 => Ok(ctx.allowed_roots[0].join(p)),
        0 => Err(err(ErrorCode::ENotFound, format!("target not found under the allowed roots: {t}"))),
        _ => Err(err(ErrorCode::EPathDenied, "ambiguous target, use an absolute path").with_detail(
            candidates.iter().map(|c| fs_guard::display_path(c)).collect::<Vec<_>>().join("; "),
        )),
    }
}
