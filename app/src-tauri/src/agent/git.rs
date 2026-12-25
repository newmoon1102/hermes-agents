//! Git through the `git` program: the read-only queries (`status`, `diff`, `log`, `branches`) of the agent tool
//! `git_info` and the task screen, and the two writes the agent may ask for with the user's approval: a commit of
//! named files and a new branch (see "writing" below). There is no push, pull, fetch, reset, clean, stash, rebase,
//! amend, forced or deleting command, and no checkout of an existing branch.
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

fn command(dir: &Path, args: &[&str], index: Option<&Path>, extra_env: &[(&str, String)]) -> Command {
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
    for (k, v) in extra_env {
        c.env(k, v);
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
    run_timeout(dir, args, index, TIMEOUT).await
}

async fn run_timeout(dir: &Path, args: &[&str], index: Option<&Path>, timeout: Duration) -> CmdResult<Option<Out>> {
    run_env(dir, args, index, timeout, &[]).await
}

async fn run_env(dir: &Path, args: &[&str], index: Option<&Path>, timeout: Duration, extra_env: &[(&str, String)]) -> CmdResult<Option<Out>> {
    let mut c = command(dir, args, index, extra_env);
    let child = match spawn(&mut c) {
        Ok(ch) => ch,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(err(ErrorCode::EShell, format!("could not start git: {e}"))),
    };
    let done = drive(child, timeout).await?;
    if done.end == End::TimedOut {
        return Err(err(ErrorCode::EShell, format!("git took longer than {}s and was stopped", timeout.as_secs())));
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

// ---------------------------------------------------------------- writing: commit and new branch

const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
pub const MAX_COMMIT_FILES: usize = 50;
pub const MAX_MESSAGE_CHARS: usize = 2000;
pub const MAX_BRANCH_CHARS: usize = 100;
/// Longest text the approval card may hold (the caller's `MAX_DETAIL_CHARS`): what is committed must be readable.
pub const MAX_REVIEW_CHARS: usize = 20_000;

/// Where a repository stands: what `HEAD` is and whether another operation is half done.
struct RepoState {
    toplevel: String,
    /// Full hash of `HEAD`; `None` before the first commit.
    head: Option<String>,
    /// Branch name; `None` on a detached `HEAD`.
    branch: Option<String>,
    /// "merge", "rebase", ... when one is in progress.
    busy: Option<&'static str>,
}

async fn repo_state(dir: &Path) -> CmdResult<RepoState> {
    match inside_repo(dir).await? {
        None => return Err(not_installed()),
        Some(false) => return Err(err(ErrorCode::EConfig, "this folder is not inside a git repository")),
        Some(true) => {}
    }
    let top = run(dir, &["rev-parse", "--show-toplevel"]).await?.ok_or_else(not_installed)?;
    if !top.ok {
        return Err(git_failed(&top));
    }
    let head = run(dir, &["rev-parse", "--verify", "-q", "HEAD"]).await?.ok_or_else(not_installed)?;
    let head = head.ok.then(|| head.stdout.trim().to_string()).filter(|h| !h.is_empty());
    let br = run(dir, &["symbolic-ref", "-q", "--short", "HEAD"]).await?.ok_or_else(not_installed)?;
    let branch = br.ok.then(|| br.stdout.trim().to_string()).filter(|b| !b.is_empty());
    const MARKS: [(&str, &str); 6] = [
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("BISECT_LOG", "bisect"),
    ];
    let mut args = vec!["rev-parse"];
    for (m, _) in MARKS {
        args.extend(["--git-path", m]);
    }
    let paths = run(dir, &args).await?.ok_or_else(not_installed)?;
    let mut busy = None;
    if paths.ok {
        for ((_, what), line) in MARKS.iter().zip(paths.stdout.lines()) {
            let p = std::path::PathBuf::from(line.trim());
            if (if p.is_absolute() { p } else { dir.join(p) }).exists() {
                busy = Some(*what);
                break;
            }
        }
    }
    Ok(RepoState { toplevel: top.stdout.trim().to_string(), head, branch, busy })
}

fn short(hash: &str) -> &str {
    &hash[..hash.len().min(7)]
}

/// Settings of the repository itself that would make `git add` start another program (clean filters). Those of
/// the user's own global configuration (git-lfs, for example) are theirs and are not checked.
async fn refuse_local_filters(dir: &Path) -> CmdResult<()> {
    let o = run(dir, &["config", "--local", "--includes", "--name-only", "--get-regexp", r"^filter\..*\.(clean|smudge|process)$"]).await?.ok_or_else(not_installed)?;
    if o.ok && !o.stdout.trim().is_empty() {
        return Err(err(ErrorCode::EDenied, "this repository defines its own git filters, which would run a program when files are added; commit from your own terminal instead"));
    }
    Ok(())
}

fn identity_hint(o: &Out) -> crate::model::CommandError {
    let e = o.stderr.to_ascii_lowercase();
    if e.contains("ident") || e.contains("who you are") || e.contains("auto-detect") {
        return err(ErrorCode::EConfig, "git has no author name or e-mail: set user.name and user.email with `git config`; the app never invents one");
    }
    git_failed(o)
}

/// Relative file names to commit: 1..=50, each checked like `file` of the read queries, no `.git` folder, no folder
/// (every file is named), no duplicates.
pub fn check_commit_files(dir: &Path, raw: &[String]) -> CmdResult<Vec<String>> {
    if raw.is_empty() || raw.len() > MAX_COMMIT_FILES {
        return Err(err(ErrorCode::EParse, format!("files must name 1..{MAX_COMMIT_FILES} files")));
    }
    let mut out: Vec<String> = Vec::new();
    for r in raw {
        let mut f = check_file_arg(r)?.replace('\\', "/");
        while let Some(rest) = f.strip_prefix("./") {
            f = rest.to_string();
        }
        if f.is_empty() || f == "." || f.ends_with('/') {
            return Err(err(ErrorCode::EParse, format!("'{r}' is not a file name; name every file")));
        }
        if f.split('/').any(|c| c.eq_ignore_ascii_case(".git")) {
            return Err(err(ErrorCode::EPathDenied, "files inside .git cannot be committed"));
        }
        if std::fs::symlink_metadata(dir.join(&f)).map(|m| m.is_dir()).unwrap_or(false) {
            return Err(err(ErrorCode::EParse, format!("'{f}' is a folder; name every file in it")));
        }
        if !out.contains(&f) {
            out.push(f);
        }
    }
    Ok(out)
}

fn check_message(raw: &str) -> CmdResult<String> {
    let m = raw.trim_end().trim_start_matches(['\n', '\r']).to_string();
    if m.trim().is_empty() || m.chars().count() > MAX_MESSAGE_CHARS || m.contains('\0') {
        return Err(err(ErrorCode::EParse, format!("message must be 1..{MAX_MESSAGE_CHARS} characters")));
    }
    Ok(m)
}

fn clean_checks(st: &RepoState) -> CmdResult<()> {
    if let Some(what) = st.busy {
        return Err(err(ErrorCode::EInvalidState, format!("a {what} is in progress in this repository; finish it before committing or branching")));
    }
    Ok(())
}

/// What the user is asked to approve for a commit, and a fingerprint that the commit must still match when it runs.
#[derive(Debug, Clone)]
pub struct CommitPlan {
    pub branch: String,
    /// Files that will be committed (changed ones only, the old name of a rename included).
    pub files: Vec<String>,
    pub summary: String,
    pub card: String,
    pub fingerprint: String,
}

/// A new file as a diff, so that the card shows everything that will be committed.
fn new_file_diff(dir: &Path, name: &str) -> CmdResult<String> {
    let p = dir.join(name);
    let meta = std::fs::symlink_metadata(&p).map_err(|e| err(ErrorCode::EIo, format!("read {name}: {e}")))?;
    if meta.file_type().is_symlink() {
        let to = std::fs::read_link(&p).map(|t| t.display().to_string()).unwrap_or_default();
        return Ok(format!("--- /dev/null\n+++ b/{name}\n(symbolic link to {to})\n"));
    }
    if meta.len() as usize > MAX_REVIEW_CHARS {
        return Err(err(ErrorCode::ELimit, format!("{name} is too large to review ({} bytes); commit fewer or smaller files", meta.len())));
    }
    let bytes = std::fs::read(&p).map_err(|e| err(ErrorCode::EIo, format!("read {name}: {e}")))?;
    if bytes.contains(&0) {
        return Ok(format!("--- /dev/null\n+++ b/{name}\n(binary file, {} bytes, sha256 {})\n", bytes.len(), &crate::util::sha256_hex(&bytes)[..16]));
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut out = format!("--- /dev/null\n+++ b/{name}\n");
    for l in text.lines() {
        out.push('+');
        out.push_str(l);
        out.push('\n');
    }
    if !text.ends_with('\n') && !text.is_empty() {
        out.push_str("\\ No newline at end of file\n");
    }
    Ok(out)
}

/// Check everything and describe the commit. Changes nothing.
pub async fn plan_commit(dir: &Path, raw_files: &[String], raw_message: &str) -> CmdResult<CommitPlan> {
    let files = check_commit_files(dir, raw_files)?;
    let message = check_message(raw_message)?;
    let st = repo_state(dir).await?;
    clean_checks(&st)?;
    let Some(branch) = st.branch.clone() else {
        return Err(err(ErrorCode::EInvalidState, "HEAD is detached: a commit would belong to no branch; create a branch first (git_branch)"));
    };
    refuse_local_filters(dir).await?;

    let idx = index_copy(dir).await?.ok_or_else(not_installed)?;
    let mut args = vec!["status", "--porcelain=v1", "-z", "-b", "--untracked-files=all", "--"];
    args.extend(files.iter().map(String::as_str));
    let o = run_with_index(dir, &args, Some(&idx.file)).await?.ok_or_else(not_installed)?;
    if !o.ok {
        return Err(git_failed(&o));
    }
    let status = parse_status(&o.stdout);
    let (mut tracked, mut untracked): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for c in &status.changes {
        let names: Vec<&str> = c.path.split(" -> ").collect();
        for n in names {
            let list = if c.status == "??" || st.head.is_none() { &mut untracked } else { &mut tracked };
            if !list.iter().any(|x| x == n) {
                list.push(n.to_string());
            }
        }
    }
    let mut changed: Vec<String> = tracked.iter().chain(untracked.iter()).cloned().collect();
    changed.sort();
    if changed.is_empty() {
        return Err(err(ErrorCode::EInvalidState, "none of these files has changes to commit"));
    }
    let unchanged: Vec<&String> = files.iter().filter(|f| !changed.contains(f)).collect();

    let mut patch = String::new();
    if !tracked.is_empty() {
        let mut a = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color", "--relative", "-U3", "HEAD", "--"];
        a.extend(tracked.iter().map(String::as_str));
        let d = run_with_index(dir, &a, Some(&idx.file)).await?.ok_or_else(not_installed)?;
        if !d.ok {
            return Err(git_failed(&d));
        }
        if d.cut {
            return Err(err(ErrorCode::ELimit, "the changes are too large to review; commit fewer files"));
        }
        patch.push_str(&d.stdout);
    }
    untracked.sort();
    for n in &untracked {
        if !patch.is_empty() && !patch.ends_with('\n') {
            patch.push('\n');
        }
        patch.push_str(&new_file_diff(dir, n)?);
    }

    let head_short = st.head.as_deref().map(short).unwrap_or("no commits yet");
    let mut card = format!("repository: {}\nbranch: {branch} (HEAD {head_short})\nfiles ({}):\n", st.toplevel, changed.len());
    for f in &changed {
        card.push_str(&format!("  {f}\n"));
    }
    if !unchanged.is_empty() {
        card.push_str(&format!("not included, nothing to commit: {}\n", unchanged.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
    }
    card.push_str(&format!("\nmessage:\n{message}\n\nHooks are skipped, the commit is not signed, nothing is pushed. Other staged files stay as they are.\n\n{patch}"));
    if card.chars().count() > MAX_REVIEW_CHARS {
        return Err(err(ErrorCode::ELimit, format!("too large to review ({} chars); commit fewer or smaller files", card.chars().count())));
    }
    let fingerprint = crate::util::sha256_hex(format!("{}\0{}\0{message}\0{card}", st.head.as_deref().unwrap_or(""), changed.join("\0")).as_bytes());
    let first = message.lines().next().unwrap_or("").chars().take(80).collect::<String>();
    Ok(CommitPlan { branch: branch.clone(), files: changed.clone(), summary: format!("Commit {} file(s) on branch {branch}: {first}", changed.len()), card, fingerprint })
}

/// Make the commit that `plan_commit` described. `Ok(None)` when the files changed since (nothing is done).
pub async fn commit(dir: &Path, raw_files: &[String], raw_message: &str, fingerprint: &str) -> CmdResult<Option<String>> {
    let plan = plan_commit(dir, raw_files, raw_message).await?;
    if plan.fingerprint != fingerprint {
        return Ok(None);
    }
    let message = check_message(raw_message)?;
    // Stage exactly the named files (`--all` with a pathspec also stages a deletion), then commit only those paths.
    let mut add = vec!["add", "--all", "--"];
    add.extend(plan.files.iter().map(String::as_str));
    let a = run_timeout(dir, &add, None, WRITE_TIMEOUT).await?.ok_or_else(not_installed)?;
    if !a.ok {
        return Err(git_failed(&a));
    }
    let hooks = tempfile::tempdir().map_err(|e| err(ErrorCode::EIo, format!("create a temporary folder: {e}")))?;
    let hooks_arg = format!("core.hooksPath={}", hooks.path().display());
    let mut args = vec!["-c", hooks_arg.as_str(), "-c", "commit.gpgsign=false", "commit", "--no-verify", "--no-gpg-sign", "-m", message.as_str(), "--only", "--"];
    args.extend(plan.files.iter().map(String::as_str));
    let c = run_timeout(dir, &args, None, WRITE_TIMEOUT).await?.ok_or_else(not_installed)?;
    if !c.ok {
        let mut e = identity_hint(&c);
        e.message.push_str(" (the files stay staged)");
        return Err(e);
    }
    let head = run(dir, &["rev-parse", "--short", "HEAD"]).await?.ok_or_else(not_installed)?;
    let first = message.lines().next().unwrap_or("").chars().take(80).collect::<String>();
    Ok(Some(format!("committed {} on {}: {} file(s), \"{first}\"", head.stdout.trim(), plan.branch, plan.files.len())))
}

/// What the user is asked to approve for a new branch.
#[derive(Debug, Clone)]
pub struct BranchPlan {
    pub name: String,
    pub switch: bool,
    pub summary: String,
    pub card: String,
}

/// Names git would accept, within the bounds of this app; never starts with `-`.
async fn check_branch_name(dir: &Path, raw: &str) -> CmdResult<String> {
    let n = raw.trim();
    if n.is_empty() || n.chars().count() > MAX_BRANCH_CHARS || n.starts_with('-') || n.contains('\0') || n.chars().any(|c| c.is_control()) {
        return Err(err(ErrorCode::EParse, format!("branch name must be 1..{MAX_BRANCH_CHARS} characters and not start with '-'")));
    }
    let o = run(dir, &["check-ref-format", "--branch", n]).await?.ok_or_else(not_installed)?;
    if !o.ok || o.stdout.trim() != n {
        return Err(err(ErrorCode::EParse, format!("'{n}' is not a valid git branch name")));
    }
    Ok(n.to_string())
}

pub async fn plan_branch(dir: &Path, raw_name: &str, switch: bool) -> CmdResult<BranchPlan> {
    let name = check_branch_name(dir, raw_name).await?;
    let st = repo_state(dir).await?;
    clean_checks(&st)?;
    let Some(head) = st.head.as_deref() else {
        return Err(err(ErrorCode::EInvalidState, "the repository has no commits yet, so there is nothing to branch from"));
    };
    let exists = run(dir, &["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")]).await?.ok_or_else(not_installed)?;
    if exists.ok {
        return Err(err(ErrorCode::EInvalidState, format!("a branch named '{name}' already exists")));
    }
    let from = st.branch.as_deref().map(|b| format!("branch {b}")).unwrap_or_else(|| "a detached HEAD".to_string());
    let card = format!(
        "repository: {}\nnew branch: {name}\nstarts at: {} ({from})\n{}\nNo file changes: only HEAD moves. Hooks are skipped. Nothing is pushed.",
        st.toplevel,
        short(head),
        if switch { "then switches to it" } else { "stays on the current branch" },
    );
    Ok(BranchPlan { summary: format!("Create branch {name}{}", if switch { " and switch to it" } else { "" }), name, switch, card })
}

pub async fn create_branch(dir: &Path, raw_name: &str, switch: bool) -> CmdResult<String> {
    let plan = plan_branch(dir, raw_name, switch).await?;
    let hooks = tempfile::tempdir().map_err(|e| err(ErrorCode::EIo, format!("create a temporary folder: {e}")))?;
    let hooks_arg = format!("core.hooksPath={}", hooks.path().display());
    let mut args = vec!["-c", hooks_arg.as_str()];
    if plan.switch {
        args.extend(["checkout", "-q", "-b", plan.name.as_str()]);
    } else {
        args.extend(["branch", plan.name.as_str()]);
    }
    let o = run_timeout(dir, &args, None, WRITE_TIMEOUT).await?.ok_or_else(not_installed)?;
    if !o.ok {
        return Err(git_failed(&o));
    }
    Ok(format!("created branch {}{}", plan.name, if plan.switch { " and switched to it" } else { "" }))
}

// ---------------------------------------------------------------- writing: first repository and first push

const PUSH_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_PUBLISH_LISTED: usize = 100;

async fn empty_dir() -> CmdResult<tempfile::TempDir> {
    tempfile::tempdir().map_err(|e| err(ErrorCode::EIo, format!("create a temporary folder: {e}")))
}

/// What the user is asked to approve for `git init`.
pub async fn plan_init(dir: &Path) -> CmdResult<String> {
    match inside_repo(dir).await? {
        None => Err(not_installed()),
        Some(true) => Err(err(ErrorCode::EInvalidState, "this folder is already inside a git repository")),
        Some(false) => Ok(format!(
            "folder: {}\nCreates a new, empty git repository here: branch main, no commit, no remote, no hooks. No file is added or changed. Nothing is sent anywhere.",
            display(dir)
        )),
    }
}

fn display(p: &Path) -> String {
    crate::fs_guard::display_path(p)
}

pub async fn init(dir: &Path) -> CmdResult<String> {
    plan_init(dir).await?;
    let template = empty_dir().await?;
    let t = format!("--template={}", template.path().display());
    let o = run_timeout(dir, &["init", "-q", t.as_str()], None, WRITE_TIMEOUT).await?.ok_or_else(not_installed)?;
    if !o.ok {
        return Err(git_failed(&o));
    }
    // `init -b` needs a recent git; pointing HEAD of an empty repository at main works with any.
    let h = run_timeout(dir, &["symbolic-ref", "HEAD", "refs/heads/main"], None, WRITE_TIMEOUT).await?.ok_or_else(not_installed)?;
    if !h.ok {
        return Err(git_failed(&h));
    }
    Ok(format!("created an empty git repository in {} (branch main)", display(dir)))
}

/// What the user is asked to approve for the first publication, and a fingerprint it must still match when it runs.
#[derive(Debug, Clone)]
pub struct PublishPlan {
    pub summary: String,
    pub card: String,
    pub fingerprint: String,
}

pub struct PublishRequest<'a> {
    pub owner: &'a str,
    pub name: &'a str,
    pub private: bool,
    pub description: &'a str,
    /// `https://github.com` (a test passes a folder).
    pub git_base: &'a str,
}

pub async fn plan_publish(dir: &Path, rq: &PublishRequest<'_>) -> CmdResult<PublishPlan> {
    let st = repo_state(dir).await?;
    clean_checks(&st)?;
    let Some(branch) = st.branch.clone() else {
        return Err(err(ErrorCode::EInvalidState, "HEAD is detached: publish a branch (create one with git_branch first)"));
    };
    let Some(head) = st.head.clone() else {
        return Err(err(ErrorCode::EInvalidState, "the repository has no commits yet: commit first (git_commit)"));
    };
    let remotes = run(dir, &["remote"]).await?.ok_or_else(not_installed)?;
    if !remotes.ok {
        return Err(git_failed(&remotes));
    }
    if !remotes.stdout.trim().is_empty() {
        return Err(err(ErrorCode::EInvalidState, format!("this repository already has a remote ({}): publishing only creates a new repository and pushes to it once", remotes.stdout.split_whitespace().collect::<Vec<_>>().join(", "))));
    }
    let ls = run(dir, &["ls-tree", "-r", "-z", "--name-only", "HEAD"]).await?.ok_or_else(not_installed)?;
    if !ls.ok {
        return Err(git_failed(&ls));
    }
    if ls.cut {
        return Err(err(ErrorCode::ELimit, "the repository has too many files to review before publishing"));
    }
    let files: Vec<&str> = ls.stdout.split('\0').filter(|f| !f.is_empty()).collect();
    if files.is_empty() {
        return Err(err(ErrorCode::EInvalidState, "the last commit has no files"));
    }
    let secrets: Vec<&&str> = files.iter().filter(|f| is_secret_path(Path::new(f))).collect();
    if !secrets.is_empty() {
        let shown: Vec<&str> = secrets.iter().take(5).map(|f| **f).collect();
        return Err(err(ErrorCode::EDenied, format!("the last commit contains files that look like secrets ({}); remove them from the history yourself before publishing", shown.join(", "))));
    }
    // Uncommitted work is not published; say so.
    let idx = index_copy(dir).await?.ok_or_else(not_installed)?;
    let s = run_with_index(dir, &["status", "--porcelain=v1", "-z", "--untracked-files=no"], Some(&idx.file)).await?.ok_or_else(not_installed)?;
    let dirty = if s.ok { s.stdout.split('\0').filter(|l| !l.is_empty()).count() } else { 0 };
    let commits = run(dir, &["rev-list", "--count", "HEAD"]).await?.ok_or_else(not_installed)?;

    let mut card = format!(
        "new repository: {}/{}\nvisibility: {}\n{}branch pushed: {branch} (HEAD {}, {} commit(s), {} file(s))\nwhere: {}/{}/{}.git\n",
        rq.owner,
        rq.name,
        if rq.private { "PRIVATE (only you)" } else { "PUBLIC: ANYONE on the internet can read it" },
        if rq.description.is_empty() { String::new() } else { format!("description: {}\n", rq.description) },
        short(&head),
        commits.stdout.trim(),
        files.len(),
        rq.git_base.trim_end_matches('/'),
        rq.owner,
        rq.name,
    );
    if dirty > 0 {
        card.push_str(&format!("{dirty} uncommitted change(s) are NOT published.\n"));
    }
    card.push_str("\nThis creates the repository on GitHub, then pushes this branch once (no force). It never touches an existing repository. The token is not stored in the repository's settings.\n\nFiles that will be published:\n");
    for f in files.iter().take(MAX_PUBLISH_LISTED) {
        card.push_str(&format!("  {f}\n"));
    }
    if files.len() > MAX_PUBLISH_LISTED {
        card.push_str(&format!("  ... and {} more\n", files.len() - MAX_PUBLISH_LISTED));
    }
    let fingerprint = crate::util::sha256_hex(format!("{head}\0{}\0{}\0{}\0{}\0{}", rq.owner, rq.name, rq.private, rq.description, files.join("\0")).as_bytes());
    Ok(PublishPlan { summary: format!("Create {} repository {}/{} and push {branch}", if rq.private { "private" } else { "PUBLIC" }, rq.owner, rq.name), card, fingerprint })
}

/// Create the repository, add it as `origin` and push the branch once. `Ok(None)`: the repository changed since the
/// approval (nothing was created). The token reaches git only through the environment of that one process.
pub async fn publish(dir: &Path, rq: &PublishRequest<'_>, fingerprint: &str, api_base: &str, token: &str) -> CmdResult<Option<String>> {
    let plan = plan_publish(dir, rq).await?;
    if plan.fingerprint != fingerprint {
        return Ok(None);
    }
    let st = repo_state(dir).await?;
    let branch = st.branch.unwrap_or_default();
    let owner = super::github::create_repo(api_base, token, rq.name, rq.private, rq.description).await?;
    if owner != rq.owner {
        return Err(err(ErrorCode::EProtocol, format!("GitHub created the repository under '{owner}', not '{}': nothing was pushed", rq.owner)));
    }
    let url = format!("{}/{}/{}.git", rq.git_base.trim_end_matches('/'), owner, rq.name);
    let secret = super::github::basic_credentials(token);
    let clean = |s: &str| crate::error::redact(&crate::error::redact(s, Some(token)), Some(&secret));
    let created = format!("the repository {owner}/{} was created on GitHub, but ", rq.name);
    let a = run_timeout(dir, &["remote", "add", "origin", url.as_str()], None, WRITE_TIMEOUT).await?.ok_or_else(not_installed)?;
    if !a.ok {
        return Err(err(ErrorCode::EShell, format!("{created}adding the remote failed: {}", clean(a.stderr.trim()))));
    }
    let hooks = empty_dir().await?;
    let hooks_arg = format!("core.hooksPath={}", hooks.path().display());
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let header = format!("Authorization: Basic {secret}");
    let envs = [("GIT_CONFIG_COUNT", "1".to_string()), ("GIT_CONFIG_KEY_0", "http.extraHeader".to_string()), ("GIT_CONFIG_VALUE_0", header)];
    let args = ["-c", hooks_arg.as_str(), "-c", "credential.helper=", "-c", "http.followRedirects=false", "push", "--set-upstream", "origin", refspec.as_str()];
    let p = run_env(dir, &args, None, PUSH_TIMEOUT, &envs).await?.ok_or_else(not_installed)?;
    if !p.ok {
        let why: String = clean(p.stderr.trim()).chars().take(300).collect();
        return Err(err(ErrorCode::EShell, format!("{created}the push failed ({why}); the remote 'origin' is set, so you can run `git push -u origin {branch}` yourself")));
    }
    Ok(Some(format!("published branch {branch} to {}/{}/{} ({}); remote origin is set", rq.git_base.trim_end_matches('/'), owner, rq.name, if rq.private { "private" } else { "PUBLIC" })))
}

// ---------------------------------------------------------------- repositories of the working folders

/// A repository the user can pick as a task's working folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoInfo {
    pub path: String,
    pub name: String,
    pub branch: Option<String>,
    pub detached: bool,
    /// Changed and untracked files.
    pub changes: u32,
    /// The allowed folder it was found in (the folder itself when it is a repository).
    pub root: String,
}

const MAX_REPOS: usize = 40;
const MAX_SCAN_DIRS: usize = 600;
const SKIPPED_DIRS: [&str; 6] = ["node_modules", "target", "dist", "build", "vendor", ".git"];

/// Folders to look at: each allowed folder, and the folders up to two levels below it that hold a `.git`.
/// Hidden folders and build output are skipped, and the scan is bounded.
pub fn repo_candidates(roots: &[std::path::PathBuf]) -> Vec<(std::path::PathBuf, std::path::PathBuf)> {
    let mut out: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    let mut scanned = 0usize;
    for root in roots {
        let mut found: Vec<std::path::PathBuf> = Vec::new();
        let mut level = vec![root.clone()];
        for depth in 0..=2 {
            let mut next = Vec::new();
            for d in &level {
                if depth > 0 && d.join(".git").exists() {
                    found.push(d.clone());
                    continue; // the repository is the unit: its inner folders are not listed again
                }
                if depth == 2 {
                    continue;
                }
                scanned += 1;
                if scanned > MAX_SCAN_DIRS {
                    break;
                }
                let Ok(rd) = std::fs::read_dir(d) else { continue };
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || SKIPPED_DIRS.contains(&name.as_str()) {
                        continue;
                    }
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        next.push(e.path());
                    }
                }
            }
            level = next;
        }
        found.sort();
        // The folder itself first (it may be a repository, or sit inside one: asked of git, not guessed here).
        out.push((root.clone(), root.clone()));
        out.extend(found.into_iter().map(|f| (f, root.clone())));
    }
    out
}

/// The repositories among the allowed folders, with their branch and number of changes.
pub async fn list_repos(roots: &[std::path::PathBuf]) -> Vec<RepoInfo> {
    let mut out: Vec<RepoInfo> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (dir, root) in repo_candidates(roots) {
        if out.len() >= MAX_REPOS {
            break;
        }
        let Ok(o) = overview(&dir).await else { continue };
        if !o.is_repo {
            continue;
        }
        let path = display(&dir);
        if seen.contains(&path) {
            continue;
        }
        seen.push(path.clone());
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
        out.push(RepoInfo { path, name, branch: o.branch, detached: o.detached, changes: o.changes.len() as u32 + o.more_changes, root: display(&root) });
    }
    out
}

/// `hermes/<title>-<first 8 of the id>`: the title as ASCII words (anything else is dropped), so the name is
/// always a valid branch name and two tasks never share one.
pub fn task_branch_name(title: &str, id: &str) -> String {
    let mut slug = String::new();
    let mut dash = true;
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash {
            slug.push('-');
            dash = true;
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(40).collect();
    let slug = slug.trim_end_matches('-');
    let id8: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    format!("hermes/{}-{id8}", if slug.is_empty() { "task" } else { slug })
}

/// The first run of a task that asked for its own branch: make it and switch to it. Same checks as `git_branch`
/// (a repository with a commit, not detached or half merged is fine to branch from only if it has a commit).
pub async fn start_task_branch(dir: &Path, name: &str) -> CmdResult<String> {
    create_branch(dir, name, true).await?;
    Ok(name.to_string())
}

/// Where the private working folder of a task lives: inside the repository, so it is within the folder the user
/// already allowed, and out of the way of git (see `ensure_excluded`).
pub fn task_worktree_path(workspace: &Path, branch: &str) -> std::path::PathBuf {
    let leaf: String = branch.trim_start_matches("hermes/").chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
    workspace.join(WORKTREE_DIR).join("worktrees").join(leaf)
}

/// The folder (relative to the repository) that holds everything Athena adds to a repository.
pub const WORKTREE_DIR: &str = ".athena";

/// Keep `.athena/` out of `git status` of the repository, through its private exclude file (never `.gitignore`,
/// which is the user's and is committed). Only ever appends.
async fn ensure_excluded(dir: &Path) -> CmdResult<()> {
    let o = run(dir, &["rev-parse", "--git-path", "info/exclude"]).await?.ok_or_else(not_installed)?;
    if !o.ok {
        return Err(git_failed(&o));
    }
    let rel = std::path::PathBuf::from(o.stdout.trim());
    let file = if rel.is_absolute() { rel } else { dir.join(rel) };
    let line = format!("{WORKTREE_DIR}/");
    let io = |e: std::io::Error| err(ErrorCode::EIo, format!("update the repository's exclude file: {e}"));
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    if old.lines().any(|l| l.trim() == line) {
        return Ok(());
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&file).map_err(io)?;
    let lead = if old.is_empty() || old.ends_with('\n') { "" } else { "\n" };
    write!(f, "{lead}{line}\n").map_err(io)
}

/// The first run of a task that asked for a working folder of its own: a new branch from the current commit, in
/// a new git worktree below the repository. Nothing in the user's own working folder changes (uncommitted changes
/// stay where they are and are not part of the new folder). `workspace` must be the top of the repository.
pub async fn start_task_worktree(workspace: &Path, name: &str) -> CmdResult<std::path::PathBuf> {
    let plan = plan_branch(workspace, name, false).await?;
    let st = repo_state(workspace).await?;
    let same = |a: &Path, b: &Path| matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b);
    if !same(Path::new(&st.toplevel), workspace) {
        return Err(err(ErrorCode::EInvalidState, "the working folder must be the top folder of its git repository to give a task its own worktree"));
    }
    let path = task_worktree_path(workspace, &plan.name);
    if path.exists() {
        return Err(err(ErrorCode::EInvalidState, format!("the folder {} already exists", display(&path))));
    }
    ensure_excluded(workspace).await?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| err(ErrorCode::EIo, format!("create the worktree folder: {e}")))?;
    }
    let hooks = empty_dir().await?;
    let hooks_arg = format!("core.hooksPath={}", hooks.path().display());
    let target = path.to_string_lossy().into_owned();
    let o = run_timeout(workspace, &["-c", hooks_arg.as_str(), "worktree", "add", "-q", "-b", plan.name.as_str(), target.as_str(), "HEAD"], None, WRITE_TIMEOUT)
        .await?
        .ok_or_else(not_installed)?;
    if !o.ok {
        return Err(git_failed(&o));
    }
    Ok(path)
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
