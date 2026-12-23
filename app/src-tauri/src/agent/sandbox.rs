//! Optional container sandbox for `run_command`: the command runs in a throw-away Docker/Podman
//! container that sees one workspace root and, unless allowed, no network. When the container
//! cannot start the command fails; there is no path from here to the host shell.

use super::shell::{self, End, Finished, ShellOutput};
use crate::cli::stream::mask_secrets;
use crate::error::{err, CmdResult};
use crate::fs_guard::{display_path, is_within};
use crate::model::{AppSettings, CommandError, ErrorCode};
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::time::Duration;
use tokio::process::Command;

const MAX_REASON_CHARS: usize = 300;
/// Longest wait for each clean-up call to the engine.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Everything the user approves about where a command runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    pub engine: String,
    pub image: String,
    pub network: bool,
    pub memory_mb: u32,
    /// Canonical workspace root (the only mount) and canonical working directory inside it.
    pub root: PathBuf,
    pub cwd: PathBuf,
    /// Mount source as the engine expects it, and the working directory in the container.
    pub source: String,
    pub workdir: String,
}

fn unavailable(reason: impl std::fmt::Display) -> CommandError {
    err(ErrorCode::EShell, format!("sandbox unavailable: {reason}"))
}

/// The sandbox for a command in `cwd` (already guarded), or `None` when the setting is off.
/// Settings are validated again because settings.json can be edited by hand.
pub fn plan(s: &AppSettings, canonical_roots: &[PathBuf], cwd: &Path) -> CmdResult<Option<Sandbox>> {
    if !s.shell_sandbox {
        return Ok(None);
    }
    crate::settings::validate_sandbox(s).map_err(|e| unavailable(e.message))?;
    // With nested roots the innermost one exposes the least.
    let root = canonical_roots
        .iter()
        .filter(|r| is_within(cwd, r))
        .max_by_key(|r| r.components().count())
        .ok_or_else(|| unavailable("the working directory is in no allowed workspace folder"))?;
    let text = |p: &Path| p.to_str().map(str::to_string).ok_or_else(|| unavailable("the workspace path is not valid Unicode"));
    let (source, workdir) = mount_paths(&text(root)?, &text(cwd)?, cfg!(windows))?;
    Ok(Some(Sandbox {
        engine: s.sandbox_engine.clone(),
        image: s.sandbox_image.clone(),
        network: s.sandbox_network,
        memory_mb: s.sandbox_memory_mb,
        root: root.clone(),
        cwd: cwd.to_path_buf(),
        source,
        workdir,
    }))
}

/// Map canonical host paths to (mount source, working directory in the container).
/// `windows` selects the path syntax, so both can be tested anywhere.
pub fn mount_paths(root: &str, cwd: &str, windows: bool) -> CmdResult<(String, String)> {
    let plain = |p: &str| if windows { display_path(Path::new(p)) } else { p.to_string() };
    let (root, cwd) = (plain(root), plain(cwd));
    // `--mount` takes one CSV record: these characters could add or change mount options.
    if root.chars().any(|c| matches!(c, ',' | '"') || c.is_control()) {
        return Err(unavailable("the workspace path contains a comma, a quote or a control character").with_detail(root));
    }
    let parts = |p: &str| -> Vec<String> {
        p.split(|c| c == '/' || (windows && c == '\\')).filter(|s| !s.is_empty()).map(str::to_string).collect()
    };
    let (r, c) = (parts(&root), parts(&cwd));
    if r.len() <= usize::from(windows) {
        return Err(unavailable("a whole drive cannot be mounted").with_detail(root));
    }
    let same = |a: &String, b: &String| if windows { a.to_lowercase() == b.to_lowercase() } else { a == b };
    if c.len() < r.len() || !r.iter().zip(&c).all(|(a, b)| same(a, b)) {
        return Err(unavailable("the working directory is outside the mounted folder").with_detail(cwd));
    }
    let workdir = std::iter::once("/work").chain(c[r.len()..].iter().map(String::as_str)).collect::<Vec<_>>().join("/");
    Ok((root, workdir))
}

impl Sandbox {
    fn on_off(&self) -> &'static str {
        if self.network { "on" } else { "off" }
    }

    /// First line of the approval card.
    pub fn card_line(&self) -> String {
        format!("sandbox: {} {}; network {}; memory {} MB; mounts {} as /work", self.engine, self.image, self.on_off(), self.memory_mb, self.source)
    }

    /// Extra header line of the command output.
    pub fn header_line(&self) -> String {
        format!("sandbox: {} {}, network {}, memory {} MB", self.engine, self.image, self.on_off(), self.memory_mb)
    }

    /// Arguments of the engine for one command (no shell is involved on the host).
    pub fn run_args(&self, name: &str, command: &str) -> Vec<String> {
        let memory = format!("{}m", self.memory_mb);
        let mount = format!("type=bind,source={},target=/work", self.source);
        let mut a = vec!["run", "--rm", "--name", name];
        if !self.network {
            a.extend(["--network", "none"]);
        }
        a.extend(["--memory", &memory, "--memory-swap", &memory, "--pids-limit", "256"]);
        a.extend(["--cap-drop", "ALL", "--security-opt", "no-new-privileges"]);
        a.extend(["--read-only", "--tmpfs", "/tmp:rw,size=256m"]);
        a.extend(["--mount", &mount, "-w", &self.workdir]);
        a.extend([self.image.as_str(), "sh", "-c", command]);
        a.into_iter().map(str::to_string).collect()
    }

    /// The approved paths must still be what they were: a folder replaced by a link would mount something else.
    fn recheck(&self) -> CmdResult<()> {
        for p in [&self.root, &self.cwd] {
            if std::fs::canonicalize(p).ok().as_ref() != Some(p) {
                return Err(unavailable("the folder changed since approval").with_detail(display_path(p)));
            }
        }
        Ok(())
    }

    /// Run `command` in a new container. Every failure to start it is an error, never a host run.
    pub async fn run(&self, command: &str, timeout: Duration) -> CmdResult<ShellOutput> {
        self.recheck()?;
        let name = format!("hermes-sbx-{}", uuid::Uuid::new_v4().simple());
        let mut cmd = Command::from(engine_command(&self.engine));
        cmd.args(self.run_args(&name, command));
        let child = shell::spawn(&mut cmd).map_err(|e| unavailable(format!("could not start {}: {e}", self.engine)))?;
        // Armed until the container is known to be gone; also covers a stopped run (dropped future).
        let mut guard = ContainerGuard { engine: self.engine.clone(), name, armed: true };
        let done = shell::drive(child, timeout).await?;
        match done.end {
            End::Exit(code) => {
                if let Some(line) = engine_failure(code, &done) {
                    return Err(unavailable(line));
                }
                guard.armed = false;
            }
            // The client is dead by now, so it cannot start the container after this clean-up.
            End::TimedOut => {
                guard.clean_up().await;
                guard.armed = false;
            }
            End::Signal => {}
        }
        Ok(shell::render(done, timeout, Some(&self.header_line())))
    }
}

/// The engine client with the same environment allowlist as a host command. It does not start in the
/// workspace, so a relative PATH entry cannot pick up a program from there.
fn engine_command(engine: &str) -> StdCommand {
    let mut c = StdCommand::new(engine);
    c.env_clear().envs(shell::child_env(std::env::vars()));
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c
}

/// If the engine itself failed (the command never ran): its reason, masked and capped.
/// A command may also exit with 125..127 (`sh` uses 127 for an unknown program), so 126 and 127
/// need the engine's own error prefix, and any normal output means the command did run.
fn engine_failure(code: i32, done: &Finished) -> Option<String> {
    if !(125..=127).contains(&code) || !done.stdout_is_empty() {
        return None;
    }
    let stderr = done.stderr_text();
    let mut lines = stderr.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.clone().next();
    let from_engine = lines.find(|l| {
        l.starts_with("docker: ") || (l.starts_with("Error: ") && (code == 125 || ["OCI", "crun", "runc", "executable file"].iter().any(|w| l.contains(w))))
    });
    let line = from_engine.or(if code == 125 { first } else { None })?;
    Some(mask_secrets(line).chars().take(MAX_REASON_CHARS).collect())
}

/// Removes the container when the client did not end normally: killing the client alone leaves it running.
struct ContainerGuard {
    engine: String,
    name: String,
    armed: bool,
}

impl ContainerGuard {
    fn command(&self, args: &[&str]) -> StdCommand {
        let mut c = engine_command(&self.engine);
        c.args(args).arg(&self.name);
        c
    }

    async fn clean_up(&self) {
        for args in [&["kill"][..], &["rm", "-f"]] {
            let mut c = Command::from(self.command(args));
            if let Ok(mut child) = c.kill_on_drop(true).spawn() {
                let _ = tokio::time::timeout(CLEANUP_TIMEOUT, child.wait()).await;
            }
        }
    }
}

impl Drop for ContainerGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // `kill` is started here so that it happens even if the app exits now; the waiting must not block.
        let kill = self.command(&["kill"]).spawn();
        let mut rm = self.command(&["rm", "-f"]);
        let _ = std::thread::Builder::new().name("sandbox-cleanup".into()).spawn(move || {
            if let Ok(mut k) = kill {
                let _ = k.wait();
            }
            let _ = rm.status();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(root: &str, cwd: &str, windows: bool) -> Sandbox {
        let (source, workdir) = mount_paths(root, cwd, windows).unwrap();
        Sandbox { engine: "docker".into(), image: "node:22".into(), network: false, memory_mb: 512, root: root.into(), cwd: cwd.into(), source, workdir }
    }

    #[test]
    fn exact_arguments_without_network() {
        let args = sandbox("/home/u/ws", "/home/u/ws/a b/c", false).run_args("hermes-sbx-1", "echo \"$HOME\"; ls");
        let want = [
            "run", "--rm", "--name", "hermes-sbx-1", "--network", "none", "--memory", "512m", "--memory-swap", "512m", "--pids-limit", "256",
            "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--read-only", "--tmpfs", "/tmp:rw,size=256m",
            "--mount", "type=bind,source=/home/u/ws,target=/work", "-w", "/work/a b/c", "node:22", "sh", "-c", "echo \"$HOME\"; ls",
        ];
        assert_eq!(args, want);
        assert!(!args.iter().any(|a| a == "-e" || a == "-v" || a.starts_with("--env") || a == "--privileged"));
    }

    #[test]
    fn network_setting_only_drops_the_network_flag() {
        let mut s = sandbox("/ws", "/ws", false);
        let off = s.run_args("n", "x");
        s.network = true;
        let on = s.run_args("n", "x");
        assert!(!on.iter().any(|a| a.contains("network") || a == "none"));
        let without: Vec<_> = off.iter().filter(|a| *a != "--network" && *a != "none").cloned().collect();
        assert_eq!(on, without);
        assert_eq!(s.header_line(), "sandbox: docker node:22, network on, memory 512 MB");
    }

    #[test]
    fn working_directory_mapping() {
        let m = |r: &str, c: &str, w| mount_paths(r, c, w).unwrap();
        assert_eq!(m("/ws", "/ws", false), ("/ws".into(), "/work".into()));
        assert_eq!(m("/ws", "/ws/x/y", false).1, "/work/x/y");
        // A backslash is an ordinary character on Unix.
        assert_eq!(m("/ws", r"/ws/x\y", false).1, r"/work/x\y");
        assert_eq!(m(r"\\?\C:\Users\me\ws", r"\\?\C:\Users\me\ws\src\app", true), (r"C:\Users\me\ws".into(), "/work/src/app".into()));
        assert_eq!(m(r"C:\ws", r"\\?\c:\WS", true).1, "/work");
        assert_eq!(m(r"\\?\UNC\srv\share\ws", r"\\?\UNC\srv\share\ws\a", true), (r"\\srv\share\ws".into(), "/work/a".into()));
    }

    #[test]
    fn unsafe_mount_sources_are_refused() {
        for (root, cwd, w) in [
            ("/ws,readonly=false", "/ws,readonly=false", false),
            ("/a\nb", "/a\nb", false),
            ("/a\"b", "/a\"b", false),
            (r"C:\a,b", r"C:\a,b", true),
            ("/", "/etc", false),
            (r"\\?\C:\", r"\\?\C:\Windows", true),
            ("/ws", "/ws2", false),
            ("/ws/a", "/ws", false),
        ] {
            let e = mount_paths(root, cwd, w).unwrap_err();
            assert!(e.code == ErrorCode::EShell && e.message.starts_with("sandbox unavailable: "), "{root}: {}", e.message);
        }
    }

    #[test]
    fn plan_is_off_by_default_validates_and_picks_the_innermost_root() {
        let mut s = crate::settings::default_settings();
        let roots = [PathBuf::from("/ws"), PathBuf::from("/ws/inner"), PathBuf::from("/other")];
        assert_eq!(plan(&s, &roots, Path::new("/ws")).unwrap(), None);
        s.shell_sandbox = true;
        assert!(plan(&s, &roots, Path::new("/ws")).unwrap_err().message.starts_with("sandbox unavailable: "), "no image");
        s.sandbox_image = "alpine".into();
        s.sandbox_engine = "/tmp/evil".into();
        assert!(plan(&s, &roots, Path::new("/ws")).is_err());
        s.sandbox_engine = "podman".into();
        assert!(plan(&s, &roots, Path::new("/elsewhere")).is_err());
        #[cfg(unix)]
        {
            let p = plan(&s, &roots, Path::new("/ws/inner/x")).unwrap().unwrap();
            assert_eq!((p.source.as_str(), p.workdir.as_str()), ("/ws/inner", "/work/x"));
            assert_eq!(p.card_line(), "sandbox: podman alpine; network off; memory 1024 MB; mounts /ws/inner as /work");
        }
    }

    #[test]
    fn engine_failures_are_told_apart_from_command_results() {
        let f = |code, out: &str, er: &str| engine_failure(code, &Finished::for_test(End::Exit(code), out, er));
        let pull = "Unable to find image 'x' locally\ndocker: Error response from daemon: pull access denied\nSee 'docker run --help'.";
        assert_eq!(f(125, "", pull).unwrap(), "docker: Error response from daemon: pull access denied");
        assert_eq!(f(125, "", "something new\n").unwrap(), "something new");
        assert!(f(127, "", "docker: Error response from daemon: exec: \"sh\": executable file not found in $PATH").is_some());
        assert!(f(127, "", "Error: crun: executable file `sh` not found in $PATH").is_some());
        // Ordinary results of a command that ran.
        assert_eq!(f(127, "", "sh: 1: nope: not found"), None);
        assert_eq!(f(126, "", "Error: my script failed"), None);
        assert_eq!(f(125, "did run", "x"), None);
        assert_eq!(f(125, "", ""), None);
        assert_eq!(f(1, "", "docker: whatever"), None);
        // Masked and capped.
        let long = f(125, "", &format!("docker: https://u:pw@host sk-ant-abc {}", "x".repeat(900))).unwrap();
        assert!(!long.contains("pw") && !long.contains("sk-ant") && long.chars().count() == 300, "{long}");
    }
}
