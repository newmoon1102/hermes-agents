//! "Đăng nhập Claude Code": runs the CLI's own `claude auth login`, which opens Anthropic's sign-in page in the
//! browser and keeps the token itself. The app reads none of its output and passes nothing to it. On Windows it
//! runs in a console window of its own, so the person sees the link and can paste a code when the browser cannot
//! finish by itself.

use crate::model::*;
use std::path::Path;
#[cfg(not(windows))]
use std::process::Stdio;
use std::time::Duration;
use tokio::sync::Notify;

/// Longest wait for the person to finish in the browser.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

fn fail(code: ErrorCode, message: &str) -> CommandError {
    CommandError::new(code, message)
}

pub async fn sign_in(settings: &AppSettings, cancel: &Notify) -> Result<(), CommandError> {
    run(&super::spawn::program(settings)?, cancel, LOGIN_TIMEOUT).await
}

/// Ordinary system variables that opening a browser needs, on top of what every CLI run gets. None holds a secret.
const BROWSER_ENV: &[&str] = &[
    "WINDIR", "SYSTEMDRIVE", "COMSPEC", "PATHEXT", "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMW6432", "PROGRAMDATA", "ALLUSERSPROFILE",
    "HOMEDRIVE", "HOMEPATH", "USERNAME", "BROWSER", "DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS",
];

fn browser_env<I: IntoIterator<Item = (String, String)>>(vars: I) -> Vec<(String, String)> {
    vars.into_iter().filter(|(k, _)| BROWSER_ENV.contains(&k.to_ascii_uppercase().as_str())).collect()
}

/// `cmd /c start /wait` opens the window and waits for it. The inner `cmd /c` closes it at the end, also for a
/// `claude.cmd` launcher. The path is refused if `cmd` would read a part of it as a command.
#[cfg_attr(not(windows), allow(dead_code))]
fn window_args(prog: &Path) -> Result<Vec<String>, CommandError> {
    let p = prog.display().to_string();
    if p.contains(['&', '|', '<', '>', '^', '%', '!', '"', '(', ')']) {
        return Err(fail(ErrorCode::EConfig, "the path to claude has characters cmd.exe would interpret; run `claude auth login` in a terminal"));
    }
    Ok(["/c", "start", "Claude Code", "/wait", "cmd", "/c", &p, "auth", "login"].map(String::from).to_vec())
}

#[cfg(windows)]
fn command(prog: &Path) -> Result<tokio::process::Command, CommandError> {
    let comspec = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
    let mut cmd = super::spawn::base_command(Path::new(&comspec));
    cmd.args(window_args(prog)?);
    Ok(cmd)
}

#[cfg(not(windows))]
fn command(prog: &Path) -> Result<tokio::process::Command, CommandError> {
    let mut cmd = super::spawn::base_command(prog);
    cmd.args(["auth", "login"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    Ok(cmd)
}

/// Returns once the CLI ends: `Ok` for a sign-in, an error when it failed, was cancelled or took too long. A
/// cancelled or late process is killed with its group.
pub(crate) async fn run(prog: &Path, cancel: &Notify, timeout: Duration) -> Result<(), CommandError> {
    let mut cmd = command(prog)?;
    cmd.envs(browser_env(std::env::vars()));
    let mut child = cmd.spawn().map_err(|_| super::spawn::not_found_error())?;
    let group = super::spawn::GroupKill(child.id());
    let status = tokio::select! {
        s = child.wait() => s.map_err(|e| fail(ErrorCode::EIo, &format!("the sign-in could not be followed: {e}")))?,
        _ = cancel.notified() => return Err(fail(ErrorCode::EInvalidState, "cancelled")),
        _ = tokio::time::sleep(timeout) => return Err(fail(ErrorCode::ETimeout, "the sign-in was not finished in time")),
    };
    group.done();
    if status.success() { Ok(()) } else { Err(fail(ErrorCode::EAuth, "`claude auth login` did not succeed")) }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fake(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn the_window_command_and_the_extra_variables() {
        let args = window_args(Path::new("C:\\Program Files\\claude\\claude.exe")).unwrap();
        assert_eq!(args.join(" "), "/c start Claude Code /wait cmd /c C:\\Program Files\\claude\\claude.exe auth login");
        assert!(window_args(Path::new("C:\\a&b\\claude.cmd")).is_err());
        let vars = ["ProgramFiles", "windir", "ANTHROPIC_API_KEY", "GITHUB_TOKEN"].map(|k| (k.to_string(), "x".to_string()));
        let kept: Vec<String> = browser_env(vars).into_iter().map(|v| v.0).collect();
        assert_eq!(kept, ["ProgramFiles", "windir"]);
    }

    #[tokio::test]
    async fn success_failure_timeout_and_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let long = Duration::from_secs(20);
        let n = Notify::new();
        let ok = fake(dir.path(), "ok", "[ \"$1 $2\" = 'auth login' ]");
        assert!(run(&ok, &n, long).await.is_ok());
        let bad = fake(dir.path(), "bad", "exit 1");
        assert_eq!(run(&bad, &n, long).await.unwrap_err().code, ErrorCode::EAuth);
        let slow = fake(dir.path(), "slow", "sleep 30");
        assert_eq!(run(&slow, &n, Duration::from_millis(200)).await.unwrap_err().code, ErrorCode::ETimeout);
        n.notify_one();
        assert_eq!(run(&slow, &n, long).await.unwrap_err().message, "cancelled");
    }
}
