//! "Đăng nhập Claude Code": runs the CLI's own `claude auth login`, which opens Anthropic's sign-in page in the
//! browser and keeps the token itself. The app reads none of its output and passes nothing to it.

use crate::model::*;
use std::path::Path;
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

/// Returns once the CLI ends: `Ok` for a sign-in, an error when it failed, was cancelled or took too long. A
/// cancelled or late process is killed with its group.
pub(crate) async fn run(prog: &Path, cancel: &Notify, timeout: Duration) -> Result<(), CommandError> {
    let mut cmd = super::spawn::base_command(prog);
    cmd.args(["auth", "login"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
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
