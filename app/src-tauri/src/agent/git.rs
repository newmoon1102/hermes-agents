//! Read-only git (`status`, `diff`, `log`, `branches`) through the `git` program, for the agent tool `git_info` and
//! the task screen. Nothing here changes a repository: there is no commit, checkout, reset, clean or push.
//!
//! Safety of running git inside a folder that may hold someone else's repository:
//! - never through a shell: the program is started with an argument list;
//! - the environment is cleared (no secrets, no `GIT_*` from the parent) and git is told not to prompt and not to page;
//! - `status` and `diff` refresh the stat cache of the index and even write it back (`diff` does so whatever
//!   `GIT_OPTIONAL_LOCKS` says), so they run on a temporary copy of the index (`GIT_INDEX_FILE`): the repository
//!   itself is never written to, and an `index.lock` of the user's own git is never taken;
//! - settings of the repository that make git start another program are switched off on the command line
//!   (`core.fsmonitor`, `diff.external`, text conversion, pager, ssh command, external protocols);
//! - every query is limited to the folder it was asked for (pathspec `.`, `--relative`), also when that folder is
//!   only part of a larger repository;
//! - names that look like secrets (`.env`, keys, credentials) are listed but their changes are never shown.

use super::shell::{drive, spawn, End};
use super::tools::is_secret_path;
use crate::error::{err, CmdResult};
use crate::model::ErrorCode;
use serde::Serialize;
use std::path::Path;
use std::time::Duration;
use tokio::process::Command;

const TIMEOUT: Duration = Duration::from_secs(20);
/// Characters of a text answer.
pub const OUT_CAP: usize = 20_000;
/// Files whose patch is shown at once.
const MAX_DIFF_FILES: usize = 100;
/// Changed files listed.
const MAX_CHANGES: usize = 300;
pub const MAX_LOG: usize = 50;
pub const DEFAULT_LOG: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Query {
    Status,
    /// `file` = a file or folder below the asked folder (relative, no `..`).
    Diff { staged: bool, file: Option<String> },
    Log { limit: usize, file: Option<String> },
    Branches,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GitChange {
    /// The two status letters of `git status --porcelain` (`" M"`, `"??"`, `"A "`, `"R "`...).
    pub status: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommit {
    pub hash: String,
    pub date: String,
    pub author: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GitOverview {
    /// `git` is not installed or not on PATH.
    pub git_missing: bool,
    pub is_repo: bool,
    pub branch: Option<String>,
    pub detached: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub changes: Vec<GitChange>,
    /// Changes beyond the listed ones.
    pub more_changes: u32,
    pub recent: Vec<GitCommit>,
}

struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
    cut: bool,
}

fn command(dir: &Path, args: &[&str], index: Option<&Path>) -> Command {
    let mut c = Command::new("git");
    c.args([
        "--no-pager",
        "--literal-pathspecs",
        "-c", "core.fsmonitor=false",
        "-c", "core.pager=cat",
        "-c", "core.sshCommand=false",
        "-c", "core.askPass=",
        "-c", "diff.external=",
        "-c", "core.quotepath=false",
        "-c", "color.ui=never",
        "-c", "protocol.ext.allow=never",
    ]);
    c.args(args);
    c.current_dir(dir).env_clear().envs(super::shell::child_env(std::env::vars()));
    c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0").env("GIT_PAGER", "cat").env("LC_ALL", "C");
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    #[cfg(not(windows))]
    c.process_group(0);
    c
}

/// Run git; `Ok(None)` when the program is not installed.
async fn run(dir: &Path, args: &[&str]) -> CmdResult<Option<Out>> {
    run_with_index(dir, args, None).await
}

/// A private copy of the repository's index for the commands that would refresh it (see the module note).
struct IndexCopy {
    _dir: tempfile::TempDir,
    file: std::path::PathBuf,
}

async fn index_copy(dir: &Path) -> CmdResult<Option<IndexCopy>> {
    let Some(o) = run(dir, &["rev-parse", "--git-path", "index"]).await? else { return Ok(None) };
    if !o.ok {
        return Err(git_failed(&o));
    }
    let given = std::path::PathBuf::from(o.stdout.trim());
    let src = if given.is_absolute() { given } else { dir.join(given) };
    let tmp = tempfile::tempdir().map_err(|e| err(ErrorCode::EIo, format!("create a temporary folder: {e}")))?;
    let file = tmp.path().join("index");
    match std::fs::copy(&src, &file) {
        Ok(_) => {}
        // No index yet (nothing was ever added): git starts from an empty one.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(err(ErrorCode::EIo, format!("copy the git index: {e}"))),
    }
    Ok(Some(IndexCopy { _dir: tmp, file }))
}

async fn run_with_index(dir: &Path, args: &[&str], index: Option<&Path>) -> CmdResult<Option<Out>> {
    let mut c = command(dir, args, index);
    let child = match spawn(&mut c) {
        Ok(ch) => ch,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(err(ErrorCode::EShell, format!("could not start git: {e}"))),
    };
    let done = drive(child, TIMEOUT).await?;
    if done.end == End::TimedOut {
        return Err(err(ErrorCode::EShell, format!("git took longer than {}s and was stopped", TIMEOUT.as_secs())));
    }
    Ok(Some(Out {
        ok: done.end == End::Exit(0),
        stdout: String::from_utf8_lossy(done.stdout_bytes()).into_owned(),
        stderr: done.stderr_text(),
        cut: done.output_cut(),
    }))
}

fn not_installed() -> crate::model::CommandError {
    err(ErrorCode::EConfig, "git was not found: install Git and make sure it is on PATH")
}

fn git_failed(o: &Out) -> crate::model::CommandError {
    let msg: String = o.stderr.trim().chars().take(300).collect();
    err(ErrorCode::EShell, if msg.is_empty() { "git failed".to_string() } else { format!("git: {msg}") })
}

fn cap(s: String) -> String {
    if s.chars().count() <= OUT_CAP {
        s
    } else {
        let mut t: String = s.chars().take(OUT_CAP).collect();
        t.push_str("\n...[truncated]");
        t
    }
}

/// A relative file or folder below the asked folder: no `..`, not absolute, no NUL, not empty.
pub fn check_file_arg(raw: &str) -> CmdResult<String> {
    let f = raw.trim();
    let bad = f.is_empty()
        || f.contains('\0')
        || f.starts_with('/')
        || f.starts_with('\\')
        || f.contains(':')
        || f.split(['/', '\\']).any(|c| c == "..");
    if bad {
        return Err(err(ErrorCode::EParse, "file must be a relative path inside the folder (no '..', no drive letter)"));
    }
    if is_secret_path(Path::new(f)) {
        return Err(err(ErrorCode::EPathDenied, "this file looks like it holds secrets; its changes are not shown"));
    }
    Ok(f.to_string())
}

/// Whether `dir` is inside a work tree. `Ok(None)` when git is not installed.
async fn inside_repo(dir: &Path) -> CmdResult<Option<bool>> {
    let Some(o) = run(dir, &["rev-parse", "--is-inside-work-tree"]).await? else { return Ok(None) };
    if o.ok {
        return Ok(Some(o.stdout.trim() == "true"));
    }
    if o.stderr.contains("not a git repository") {
        return Ok(Some(false));
    }
    Err(git_failed(&o)) // for example "dubious ownership": the message tells the user what git wants
}

// ---------------------------------------------------------------- status

struct Status {
    branch: Option<String>,
    detached: bool,
    upstream: Option<String>,
    ahead: u32,
    behind: u32,
    changes: Vec<GitChange>,
}

fn parse_counts(rest: &str, s: &mut Status) {
    // "[ahead 1, behind 2]" or "[gone]"
    let inner = rest.trim().trim_start_matches('[').trim_end_matches(']');
    for part in inner.split(',') {
        let p = part.trim();
        if let Some(n) = p.strip_prefix("ahead ") {
            s.ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = p.strip_prefix("behind ") {
            s.behind = n.parse().unwrap_or(0);
        }
    }
}

/// `git status --porcelain=v1 -z -b` output.
fn parse_status(text: &str) -> Status {
    let mut s = Status { branch: None, detached: false, upstream: None, ahead: 0, behind: 0, changes: Vec::new() };
    let mut it = text.split('\0');
    while let Some(tok) = it.next() {
        if let Some(h) = tok.strip_prefix("## ") {
            if let Some(b) = h.strip_prefix("No commits yet on ") {
                s.branch = Some(b.to_string());
            } else if h.starts_with("HEAD (no branch)") {
                s.detached = true;
            } else {
                let (names, counts) = match h.find(" [") {
                    Some(i) => (&h[..i], Some(&h[i..])),
                    None => (h, None),
                };
                match names.split_once("...") {
                    Some((local, up)) => {
                        s.branch = Some(local.to_string());
                        s.upstream = Some(up.to_string());
                    }
                    None => s.branch = Some(names.to_string()),
                }
                if let Some(c) = counts {
                    parse_counts(c, &mut s);
                }
            }
            continue;
        }
        if tok.len() < 4 || !tok.is_char_boundary(2) || !tok.is_char_boundary(3) {
            continue;
        }
        let (xy, path) = (&tok[..2], &tok[3..]);
        let mut shown = path.to_string();
        if xy.starts_with('R') || xy.starts_with('C') || xy.ends_with('R') || xy.ends_with('C') {
            if let Some(orig) = it.next() {
                shown = format!("{orig} -> {path}");
            }
        }
        s.changes.push(GitChange { status: xy.to_string(), path: shown });
    }
    s
}

async fn status_of(dir: &Path) -> CmdResult<Status> {
    // `-- .`: only this folder, also when it is part of a larger repository.
    let idx = index_copy(dir).await?.ok_or_else(not_installed)?;
    let o = run_with_index(dir, &["status", "--porcelain=v1", "-z", "-b", "--untracked-files=normal", "--", "."], Some(&idx.file)).await?.ok_or_else(not_installed)?;
    if !o.ok {
        return Err(git_failed(&o));
    }
    Ok(parse_status(&o.stdout))
}

fn render_status(s: &Status, total_note: Option<usize>) -> String {
    let mut out = String::new();
    match (&s.branch, s.detached) {
        (_, true) => out.push_str("branch: (detached HEAD)\n"),
        (Some(b), _) => {
            out.push_str(&format!("branch: {b}"));
            if let Some(u) = &s.upstream {
                out.push_str(&format!(" (tracking {u}"));
                if s.ahead > 0 {
                    out.push_str(&format!(", ahead {}", s.ahead));
                }
                if s.behind > 0 {
                    out.push_str(&format!(", behind {}", s.behind));
                }
                out.push(')');
            }
            out.push('\n');
        }
        _ => out.push_str("branch: (unknown)\n"),
    }
    if s.changes.is_empty() {
        out.push_str("working tree clean (no changes in this folder)");
        return out;
    }
    out.push_str(&format!("changes ({}):\n", total_note.unwrap_or(s.changes.len())));
    for c in &s.changes {
        out.push_str(&format!("{} {}\n", c.status, c.path));
    }
    out.push_str("\nStatus letters: first = staged, second = not staged; ?? = untracked, M modified, A added, D deleted, R renamed.");
    out
}

// ---------------------------------------------------------------- log, branches, diff

fn parse_log(text: &str) -> Vec<GitCommit> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.splitn(4, '\u{1f}');
            Some(GitCommit { hash: p.next()?.to_string(), date: p.next()?.to_string(), author: p.next()?.to_string(), subject: p.next()?.to_string() })
        })
        .collect()
}

async fn log_of(dir: &Path, limit: usize, file: Option<&str>) -> CmdResult<Vec<GitCommit>> {
    let n = limit.clamp(1, MAX_LOG).to_string();
    let Some(o) = run(dir, &["log", "-n", &n, "--no-show-signature", "--format=%h%x1f%aI%x1f%an%x1f%s", "--", file.unwrap_or(".")]).await? else {
        return Err(not_installed());
    };
    if !o.ok {
        if o.stderr.contains("does not have any commits yet") {
            return Ok(Vec::new());
        }
        return Err(git_failed(&o));
    }
    Ok(parse_log(&o.stdout))
}

async fn diff_of(dir: &Path, staged: bool, file: Option<&str>) -> CmdResult<String> {
    let mut names_args = vec!["diff", "--name-only", "-z", "--relative", "--no-ext-diff"];
    if staged {
        names_args.push("--cached");
    }
    names_args.extend(["--", file.unwrap_or(".")]);
    let idx = index_copy(dir).await?.ok_or_else(not_installed)?;
    let o = run_with_index(dir, &names_args, Some(&idx.file)).await?.ok_or_else(not_installed)?;
    if !o.ok {
        return Err(git_failed(&o));
    }
    let all: Vec<&str> = o.stdout.split('\0').filter(|n| !n.is_empty()).collect();
    let (shown, withheld): (Vec<&str>, Vec<&str>) = all.iter().partition(|n| !is_secret_path(Path::new(n)));
    if shown.is_empty() {
        let note = if withheld.is_empty() { String::new() } else { format!(" ({} secret-looking file(s) not shown)", withheld.len()) };
        return Ok(format!("no {} changes in tracked files{note}. New files that are not tracked yet are listed by status, not by diff.", if staged { "staged" } else { "unstaged" }));
    }
    let over = shown.len().saturating_sub(MAX_DIFF_FILES);
    let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color", "--relative", "-U3"];
    if staged {
        args.push("--cached");
    }
    args.push("--");
    args.extend(shown.iter().take(MAX_DIFF_FILES).copied());
    let d = run_with_index(dir, &args, Some(&idx.file)).await?.ok_or_else(not_installed)?;
    if !d.ok {
        return Err(git_failed(&d));
    }
    let mut text = format!("{} file(s) changed{}", shown.len(), if staged { " (staged)" } else { "" });
    if !withheld.is_empty() {
        text.push_str(&format!(", {} secret-looking file(s) not shown", withheld.len()));
    }
    if over > 0 {
        text.push_str(&format!(", only the first {MAX_DIFF_FILES} patches follow"));
    }
    text.push_str("\n\n");
    text.push_str(&d.stdout);
    if d.cut {
        text.push_str("\n...[truncated]");
    }
    Ok(cap(text))
}

// ---------------------------------------------------------------- entry points

/// Answer one query for the agent tool. `dir` is already checked against the allowed folders by the caller.
pub async fn query(dir: &Path, q: &Query) -> CmdResult<String> {
    match inside_repo(dir).await? {
        None => return Err(not_installed()),
        Some(false) => return Ok("not a git repository (no .git in this folder or above it)".to_string()),
        Some(true) => {}
    }
    match q {
        Query::Status => {
            let mut s = status_of(dir).await?;
            let total = s.changes.len();
            s.changes.truncate(MAX_CHANGES);
            Ok(cap(render_status(&s, Some(total))))
        }
        Query::Diff { staged, file } => diff_of(dir, *staged, file.as_deref()).await,
        Query::Log { limit, file } => {
            let commits = log_of(dir, *limit, file.as_deref()).await?;
            if commits.is_empty() {
                return Ok("no commits".to_string());
            }
            Ok(cap(commits.iter().map(|c| format!("{} {} {} {}", c.hash, c.date, c.author, c.subject)).collect::<Vec<_>>().join("\n")))
        }
        Query::Branches => {
            let o = run(dir, &["branch", "-a", "-vv", "--no-color"]).await?.ok_or_else(not_installed)?;
            if !o.ok {
                return Err(git_failed(&o));
            }
            Ok(cap(if o.stdout.trim().is_empty() { "no branches yet (no commits)".to_string() } else { o.stdout }))
        }
    }
}

/// What the task screen shows about a working folder. A folder that is not a repository, or a machine without
/// git, is an answer (`is_repo` / `git_missing`), not an error.
pub async fn overview(dir: &Path) -> CmdResult<GitOverview> {
    let mut ov = GitOverview::default();
    match inside_repo(dir).await? {
        None => {
            ov.git_missing = true;
            return Ok(ov);
        }
        Some(false) => return Ok(ov),
        Some(true) => ov.is_repo = true,
    }
    let s = status_of(dir).await?;
    ov.branch = s.branch;
    ov.detached = s.detached;
    ov.upstream = s.upstream;
    ov.ahead = s.ahead;
    ov.behind = s.behind;
    ov.more_changes = s.changes.len().saturating_sub(MAX_CHANGES) as u32;
    ov.changes = s.changes.into_iter().take(MAX_CHANGES).collect();
    ov.recent = log_of(dir, 5, None).await.unwrap_or_default();
    Ok(ov)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_branch_line_and_changes() {
        let s = parse_status("## main...origin/main [ahead 2, behind 1]\0 M src/a.rs\0?? new.txt\0R  new name.rs\0old name.rs\0A  b.rs\0");
        assert_eq!((s.branch.as_deref(), s.upstream.as_deref(), s.ahead, s.behind), (Some("main"), Some("origin/main"), 2, 1));
        let paths: Vec<(&str, &str)> = s.changes.iter().map(|c| (c.status.as_str(), c.path.as_str())).collect();
        assert_eq!(paths, [(" M", "src/a.rs"), ("??", "new.txt"), ("R ", "old name.rs -> new name.rs"), ("A ", "b.rs")]);
    }

    #[test]
    fn parses_unborn_detached_and_plain_branches() {
        assert_eq!(parse_status("## No commits yet on trunk\0").branch.as_deref(), Some("trunk"));
        let d = parse_status("## HEAD (no branch)\0");
        assert!(d.detached && d.branch.is_none());
        let p = parse_status("## feature/x\0");
        assert_eq!((p.branch.as_deref(), p.upstream), (Some("feature/x"), None));
        let g = parse_status("## main...origin/main [gone]\0");
        assert_eq!((g.ahead, g.behind), (0, 0));
    }

    #[test]
    fn file_argument_must_stay_inside_the_folder() {
        for ok in ["src", "src/a.rs", "a b/c.txt", "-weird-name"] {
            assert_eq!(check_file_arg(ok).unwrap(), ok);
        }
        for bad in ["", "  ", "../x", "a/../../x", "/etc/passwd", "\\x", "C:\\x", "C:x", ".env", "dir/.env.local", ".ssh/config", "a\0b"] {
            assert!(check_file_arg(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_log_lines() {
        let c = parse_log("abc1234\u{1f}2026-01-02T03:04:05+00:00\u{1f}Ann Lee\u{1f}Fix: a | b\u{1f}c\n");
        assert_eq!((c[0].hash.as_str(), c[0].author.as_str(), c[0].subject.as_str()), ("abc1234", "Ann Lee", "Fix: a | b\u{1f}c"));
    }
}
