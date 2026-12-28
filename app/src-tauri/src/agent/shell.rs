//! Host shell (contract section 7; the container variant is sandbox.rs): `sh -c` (Unix) / `cmd /C` (Windows), cleared environment,
//! no stdin, capped output, timeout with kill, `kill_on_drop` plus a process-group kill guard so a
//! stopped run leaves no running shell. Nothing here deletes files.

use crate::error::{err, CmdResult};
use crate::model::ErrorCode;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

pub const OUTPUT_CAP: usize = 20_000;
pub const MAX_TIMEOUT_SECS: u64 = 300;
const TRUNC_MARK: &str = "...[truncated]";
/// Bytes kept per stream before dropping (the rest is drained and discarded).
const KEEP_BYTES: usize = OUTPUT_CAP * 4;

#[derive(Debug, Clone)]
pub struct ShellOutput {
    pub text: String,
    pub is_error: bool,
}

/// min(requested or default, 300) seconds, at least 1.
pub fn effective_timeout(requested: Option<u64>, default_secs: u32) -> Duration {
    Duration::from_secs(requested.unwrap_or(default_secs as u64).clamp(1, MAX_TIMEOUT_SECS))
}

/// Variables that may be forwarded to the child (and never one that looks like a secret).
/// `APPDATA` and `LOCALAPPDATA` are where Windows tools (Python's install manager, npm, pip) keep their settings.
const FORWARD: &[&str] = &["PATH", "SYSTEMROOT", "TEMP", "TMP", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "LANG"];

pub fn is_secret_env_name(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    u.starts_with("ANTHROPIC") || ["KEY", "TOKEN", "SECRET", "PASSWORD"].iter().any(|w| u.contains(w))
}

/// The child environment: only the forwarded names, minus anything secret-looking.
pub fn child_env<I: IntoIterator<Item = (String, String)>>(vars: I) -> Vec<(String, String)> {
    vars.into_iter()
        .filter(|(k, _)| FORWARD.contains(&k.to_ascii_uppercase().as_str()) && !is_secret_env_name(k))
        .collect()
}

struct Capture {
    buf: Vec<u8>,
    dropped: bool,
}

async fn read_capped<R: AsyncRead + Unpin>(mut r: R, cap: &mut Capture) {
    let mut chunk = [0u8; 8192];
    loop {
        match r.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = KEEP_BYTES.saturating_sub(cap.buf.len());
                if room > 0 {
                    cap.buf.extend_from_slice(&chunk[..n.min(room)]);
                }
                if n > room {
                    cap.dropped = true;
                }
            }
        }
    }
}

fn cap_chars(s: &str, max: usize) -> (String, bool) {
    if s.chars().count() <= max {
        (s.to_string(), false)
    } else {
        (s.chars().take(max).collect(), true)
    }
}

/// Kills the whole process group of the child when dropped while armed (abort / panic paths).
struct GroupKill {
    pid: Option<u32>,
}

impl GroupKill {
    fn kill_now(&mut self) {
        if let Some(pid) = self.pid.take() {
            kill_group(pid);
        }
    }

    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for GroupKill {
    fn drop(&mut self) {
        self.kill_now();
    }
}

#[cfg(unix)]
fn kill_group(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(windows)]
fn kill_group(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(any(unix, windows)))]
fn kill_group(_pid: u32) {}

fn build_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(command);
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new("sh");
        c.arg("-c").arg(command);
        c.process_group(0);
        c
    }
}

/// How a child process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    Exit(i32),
    Signal,
    TimedOut,
}

pub(super) struct Finished {
    pub end: End,
    out: Capture,
    er: Capture,
}

impl Finished {
    pub fn stdout_is_empty(&self) -> bool {
        self.out.buf.is_empty()
    }

    pub fn stdout_bytes(&self) -> &[u8] {
        &self.out.buf
    }

    /// True when output was dropped because it exceeded the keep limit.
    pub fn output_cut(&self) -> bool {
        self.out.dropped
    }

    pub fn stderr_text(&self) -> String {
        decode(&self.er.buf, oem_code_page())
    }

    #[cfg(test)]
    pub fn for_test(end: End, out: &str, er: &str) -> Self {
        let cap = |s: &str| Capture { buf: s.as_bytes().to_vec(), dropped: false };
        Finished { end, out: cap(out), er: cap(er) }
    }
}

/// Start `cmd` (which must be its own process group on Unix) with no stdin and captured output.
pub(super) fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn()
}

/// Collect the output until the child ends or `timeout` passes; its process group is killed on
/// timeout and when this future is dropped.
pub(super) async fn drive(mut child: Child, timeout: Duration) -> CmdResult<Finished> {
    let mut guard = GroupKill { pid: child.id() };
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(err(ErrorCode::EShell, "could not capture command output"));
    };
    let mut out = Capture { buf: Vec::new(), dropped: false };
    let mut er = Capture { buf: Vec::new(), dropped: false };
    let res = {
        let work = async { tokio::join!(read_capped(stdout, &mut out), read_capped(stderr, &mut er), child.wait()) };
        tokio::time::timeout(timeout, work).await
    };
    let end = match res {
        Ok((_, _, status)) => {
            guard.disarm();
            match status {
                Ok(s) => s.code().map_or(End::Signal, End::Exit),
                Err(e) => return Err(err(ErrorCode::EShell, format!("waiting for the command failed: {e}"))),
            }
        }
        Err(_) => {
            guard.kill_now();
            let _ = child.kill().await;
            End::TimedOut
        }
    };
    Ok(Finished { end, out, er })
}

/// The code page `cmd` and most console programs write in on this Windows (932 for Japanese, 1258 for Vietnamese).
#[cfg(windows)]
fn oem_code_page() -> Option<u32> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetOEMCP() -> u32;
    }
    // SAFETY: takes no arguments, only reads a system setting.
    Some(unsafe { GetOEMCP() })
}

#[cfg(not(windows))]
fn oem_code_page() -> Option<u32> {
    None
}

/// Output of a command as text. Each line is read as UTF-8 and, when it is not, in the system's code page: one
/// stream can hold both (a `cmd` message next to the output of a UTF-8 program). The US and Western European DOS
/// pages (437, 850) are not supported; their accented letters stay unreadable.
fn decode(bytes: &[u8], code_page: Option<u32>) -> String {
    use encoding_rs as e;
    let legacy = code_page.and_then(|cp| {
        Some(match cp {
            866 => e::IBM866,
            874 => e::WINDOWS_874,
            932 => e::SHIFT_JIS,
            936 => e::GBK,
            949 => e::EUC_KR,
            950 => e::BIG5,
            1250 => e::WINDOWS_1250,
            1251 => e::WINDOWS_1251,
            1252 => e::WINDOWS_1252,
            1253 => e::WINDOWS_1253,
            1254 => e::WINDOWS_1254,
            1255 => e::WINDOWS_1255,
            1256 => e::WINDOWS_1256,
            1257 => e::WINDOWS_1257,
            1258 => e::WINDOWS_1258,
            _ => return None,
        })
    });
    let Some(legacy) = legacy else { return String::from_utf8_lossy(bytes).into_owned() };
    bytes
        .split_inclusive(|b| *b == b'\n')
        .map(|line| match std::str::from_utf8(line) {
            Ok(s) => s.into(),
            // Only the last character is incomplete: UTF-8 output cut at the size limit.
            Err(x) if x.error_len().is_none() && !line.ends_with(b"\n") => String::from_utf8_lossy(line),
            Err(_) => legacy.decode_without_bom_handling(line).0,
        })
        .collect()
}

/// The text for the model: how it ended, an optional extra header line, then the capped output.
pub(super) fn render(done: Finished, timeout: Duration, extra: Option<&str>) -> ShellOutput {
    let Finished { end, out, er } = done;
    let mut header = match end {
        End::Exit(c) => format!("exit code: {c}"),
        End::Signal => "terminated by a signal".to_string(),
        End::TimedOut => format!("timed out after {}s and was killed", timeout.as_secs()),
    };
    if let Some(line) = extra {
        header.push('\n');
        header.push_str(line);
    }
    let (so, so_cut) = cap_chars(&decode(&out.buf, oem_code_page()), OUTPUT_CAP);
    let (se, se_cut) = cap_chars(&decode(&er.buf, oem_code_page()), OUTPUT_CAP);
    let (mut text, cut) = cap_chars(&format!("{header}\n--- stdout ---\n{so}\n--- stderr ---\n{se}"), OUTPUT_CAP);
    if cut || so_cut || se_cut || out.dropped || er.dropped {
        text.push('\n');
        text.push_str(TRUNC_MARK);
    }
    ShellOutput { text, is_error: end != End::Exit(0) }
}

/// Run `command` in `cwd` on the host (the caller already checked cwd against the allowed roots).
pub async fn run(command: &str, cwd: &Path, timeout: Duration) -> CmdResult<ShellOutput> {
    run_with_env(command, cwd, timeout, &[]).await
}

/// Like [`run`], with extra variables set after the filtered ones (used by hooks to say which tool was called).
pub async fn run_with_env(command: &str, cwd: &Path, timeout: Duration, extra: &[(String, String)]) -> CmdResult<ShellOutput> {
    let mut cmd = build_command(command);
    cmd.current_dir(cwd).env_clear().envs(child_env(std::env::vars())).envs(extra.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let child = spawn(&mut cmd).map_err(|e| err(ErrorCode::EShell, format!("could not start the command: {e}")))?;
    Ok(render(drive(child, timeout).await?, timeout, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_filter_forwards_only_safe_names() {
        let vars = vec![
            ("PATH".to_string(), "/bin".to_string()),
            ("HOME".to_string(), "/h".to_string()),
            ("ANTHROPIC_API_KEY".to_string(), "sk".to_string()),
            ("MY_TOKEN".to_string(), "t".to_string()),
            ("LANG".to_string(), "C".to_string()),
            ("OTHER".to_string(), "x".to_string()),
            ("AppData".to_string(), "r".to_string()),
            ("LOCALAPPDATA".to_string(), "l".to_string()),
        ];
        let out = child_env(vars);
        let names: Vec<&str> = out.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["PATH", "HOME", "LANG", "AppData", "LOCALAPPDATA"]);
    }

    #[test]
    fn output_in_the_windows_code_page_is_readable() {
        let japanese = "指定されたパスが見つかりません。\r\n";
        let mut bytes = encoding_rs::SHIFT_JIS.encode(japanese).0.into_owned();
        assert!(decode(&bytes, None).contains('\u{fffd}'), "what the app showed before");
        assert_eq!(decode(&bytes, Some(932)), japanese);
        // A UTF-8 line in the same stream stays as it is, also when the size limit cut its last character.
        bytes.extend_from_slice("Đã xong\n".as_bytes());
        bytes.extend_from_slice(&"ệ".as_bytes()[..2]);
        assert_eq!(decode(&bytes, Some(932)), format!("{japanese}Đã xong\n\u{fffd}"));
        assert_eq!(decode(b"ok\n", Some(437)), "ok\n");
    }

    #[test]
    fn timeout_is_clamped() {
        assert_eq!(effective_timeout(None, 60).as_secs(), 60);
        assert_eq!(effective_timeout(Some(9999), 60).as_secs(), 300);
        assert_eq!(effective_timeout(Some(0), 60).as_secs(), 1);
    }
}
