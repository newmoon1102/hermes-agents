//! The repositories offered when a task is given: the allowed folders and what is just below them. Real git.

use hermes_companion_lib::agent::git::{list_repos, task_branch_name};
use std::path::{Path, PathBuf};
use std::process::Command;

fn git_present() -> bool {
    Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn g(dir: &Path, args: &[&str]) {
    let o = Command::new("git").args(["-c", "commit.gpgsign=false"]).args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn repo(p: &Path) {
    std::fs::create_dir_all(p).unwrap();
    g(p, &["init", "-q", "-b", "main"]);
    g(p, &["config", "user.name", "T"]);
    g(p, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(p.join("a.txt"), "x\n").unwrap();
    g(p, &["add", "."]);
    g(p, &["commit", "-q", "-m", "first"]);
}

#[tokio::test]
async fn repositories_are_found_one_and_two_levels_down_and_what_is_not_one_is_not_listed() {
    if !git_present() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    repo(&root.join("alpha"));
    repo(&root.join("group").join("beta"));
    repo(&root.join("a").join("b").join("too-deep"));
    repo(&root.join("node_modules").join("dep"));
    repo(&root.join(".hidden").join("h"));
    std::fs::create_dir_all(root.join("plain").join("sub")).unwrap();
    std::fs::write(root.join("alpha").join("a.txt"), "changed\n").unwrap();
    std::fs::write(root.join("alpha").join("new.txt"), "new\n").unwrap();
    g(&root.join("group").join("beta"), &["checkout", "-q", "-b", "feature/x"]);

    let repos = list_repos(&[PathBuf::from(&root)]).await;
    let names: Vec<(&str, Option<&str>, u32)> = repos.iter().map(|r| (r.name.as_str(), r.branch.as_deref(), r.changes)).collect();
    assert_eq!(names, [("alpha", Some("main"), 2), ("beta", Some("feature/x"), 0)]);
    assert!(repos.iter().all(|r| r.root == root.to_string_lossy()));
    // A repository that is an allowed folder itself is listed once, with itself as its folder.
    let own = list_repos(&[root.join("alpha")]).await;
    assert_eq!(own.len(), 1);
    assert_eq!((own[0].name.as_str(), own[0].path.clone()), ("alpha", own[0].root.clone()));
    // A folder inside a repository is a repository too (git says so); nothing outside the folders is searched.
    let inner = list_repos(&[root.join("alpha")]).await;
    assert!(inner.iter().all(|r| r.path.starts_with(&*root.join("alpha").to_string_lossy())));
    // Nothing: no folders, a missing folder.
    assert!(list_repos(&[]).await.is_empty());
    assert!(list_repos(&[root.join("missing")]).await.is_empty());
}

#[test]
fn branch_names_are_valid_unique_and_ascii() {
    assert_eq!(task_branch_name("Fix the parser, now!", "0123456789abcdef"), "hermes/fix-the-parser-now-01234567");
    assert_eq!(task_branch_name("Sửa lỗi đăng nhập", "abcdef12-0000"), "hermes/s-a-l-i-ng-nh-p-abcdef12");
    assert_eq!(task_branch_name("日本語", "abcdef12"), "hermes/task-abcdef12");
    assert_eq!(task_branch_name("  --  ", "abcdef12"), "hermes/task-abcdef12");
    let long = task_branch_name(&"word ".repeat(30), "abcdef12");
    assert!(long.len() <= "hermes/".len() + 40 + 9 && !long.contains("--") && long.ends_with("-abcdef12"), "{long}");
    for t in ["a..b", "x.lock", "a b c", "-x", "a/b", "a@{b"] {
        let n = task_branch_name(t, "abcdef12");
        assert!(n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '/') && !n.contains("//") && !n.ends_with('/'), "{n}");
    }
}
