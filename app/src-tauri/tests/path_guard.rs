//! fs_guard rules (T2 §6.4). Temp dirs only.

use hermes_companion_lib::fs_guard::{check_raw, check_raw_roots, guard_read, guard_write_existing, guard_write_new, precheck};
use hermes_companion_lib::model::ErrorCode;
use std::path::{Path, PathBuf};

fn setup() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    (tmp, root)
}

fn touch(p: &Path) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, "x\n").unwrap();
}

#[test]
fn rejects_dotdot() {
    let (_t, root) = setup();
    touch(&root.join("a.md"));
    let p = root.join("sub").join("..").join("a.md");
    assert_eq!(guard_write_existing(&p, &[root.clone()]).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(guard_read(&p, &[root.clone()]).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(check_raw("skills/../../x.md").unwrap_err().code, ErrorCode::EPathDenied);
}

#[test]
fn rejects_outside_roots() {
    let (t, root) = setup();
    let outside = t.path().join("other").join("a.md");
    touch(&outside);
    assert_eq!(guard_write_existing(&outside, &[root.clone()]).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(guard_read(&outside, &[root.clone()]).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(guard_write_new(&t.path().join("other").join("b.md"), &[root]).unwrap_err().code, ErrorCode::EPathDenied);
}

#[test]
fn rejects_skills_synced_any_case() {
    let (_t, root) = setup();
    let p = root.join("Skills").join("Synced").join("x").join("SKILL.md");
    touch(&p);
    assert_eq!(guard_write_existing(&p, &[root.clone()]).unwrap_err().code, ErrorCode::EReadOnlyTarget);
    let n = root.join("skills").join("synced").join("y").join("SKILL.md");
    assert_eq!(guard_write_new(&n, &[root.clone()]).unwrap_err().code, ErrorCode::EReadOnlyTarget);
    // Reading the synced cache is fine.
    assert!(guard_read(&p, &[root]).is_ok());
}

fn make_dir_link(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(target, link).is_ok() {
            return true;
        }
        // Junctions need no privilege.
        let st = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output();
        st.map(|o| o.status.success()).unwrap_or(false)
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

#[test]
fn rejects_symlink_or_junction_escape() {
    let (t, root) = setup();
    let outside = t.path().join("outside");
    touch(&outside.join("secret.md"));
    let link = root.join("link");
    if !make_dir_link(&link, &outside) {
        eprintln!("skip: OS denied creating a symlink or junction");
        return;
    }
    let p = link.join("secret.md");
    assert_eq!(guard_write_existing(&p, &[root.clone()]).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(guard_read(&p, &[root.clone()]).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(guard_write_new(&link.join("new.md"), &[root]).unwrap_err().code, ErrorCode::EPathDenied);
    assert!(std::fs::read_to_string(outside.join("secret.md")).unwrap() == "x\n");
}

#[test]
fn rejects_ads_and_verbatim_prefix() {
    let (_t, root) = setup();
    touch(&root.join("a.md"));
    let ads = format!("{}:evil", root.join("a.md").display());
    assert_eq!(check_raw(&ads).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(guard_write_existing(Path::new(&ads), &[root.clone()]).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(check_raw(r"\\?\C:\Windows\x.md").unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(check_raw(r"\\.\PhysicalDrive0").unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(check_raw("a\0b.md").unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(check_raw("").unwrap_err().code, ErrorCode::EPathDenied);
    assert!(check_raw(r"C:\Users\x\a.md").is_ok());
}

/// Review F1: UNC / `//host` targets are refused lexically, before any filesystem call (which on
/// Windows would open an SMB session). Hosts use the reserved `.invalid` TLD so that even a
/// regression cannot reach a real server.
#[test]
fn rejects_unc_before_any_fs_access() {
    let (_t, root) = setup();
    let roots = [root.clone()];
    let uncs = [
        r"\\attacker.invalid\share\x.md",
        "//attacker.invalid/share/x.md",
        r"\/attacker.invalid\share\SKILL.md",
        r"\\attacker.invalid\share",
        r"\\attacker.invalid",
    ];
    for u in uncs {
        assert_eq!(check_raw(u).unwrap_err().code, ErrorCode::EPathDenied, "check_raw {u}");
        let p = Path::new(u);
        assert_eq!(guard_read(p, &roots).unwrap_err().code, ErrorCode::EPathDenied, "guard_read {u}");
        assert_eq!(guard_write_existing(p, &roots).unwrap_err().code, ErrorCode::EPathDenied, "write_existing {u}");
        assert_eq!(guard_write_new(p, &roots).unwrap_err().code, ErrorCode::EPathDenied, "write_new {u}");
        assert_eq!(precheck(p, &roots).unwrap_err().code, ErrorCode::EPathDenied, "precheck {u}");
    }
    // A UNC root admits only paths on the same server+share (lexical; no network access here).
    let wsl = [PathBuf::from(r"\\wsl$\Ubuntu\home\u\.hermes")];
    assert!(check_raw_roots(r"\\wsl$\Ubuntu\home\u\.hermes\skills\a\SKILL.md", &wsl).is_ok());
    assert!(check_raw_roots("//WSL$/ubuntu/home/u/.hermes/x.md", &wsl).is_ok(), "case-insensitive, either separator");
    assert_eq!(check_raw_roots(r"\\wsl$\Debian\home\u\x.md", &wsl).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(check_raw_roots(r"\\attacker.invalid\Ubuntu\x.md", &wsl).unwrap_err().code, ErrorCode::EPathDenied);
    let verbatim_root = [PathBuf::from(r"\\?\UNC\wsl$\Ubuntu\home")];
    assert!(check_raw_roots(r"\\wsl$\Ubuntu\home\x.md", &verbatim_root).is_ok());
    // Local paths are unaffected by the UNC rule.
    assert!(check_raw_roots(r"C:\Users\x\a.md", &[]).is_ok());
}

/// The lexical under-root check runs before symlink_metadata/canonicalize, for read and write guards.
#[test]
fn lexical_root_check_precedes_fs() {
    let (t, root) = setup();
    let roots = [root.clone()];
    // Nonexistent path outside the roots: refused as outside (EPathDenied), not as an I/O error
    // from canonicalize, which proves the refusal came before any filesystem call.
    let outside = t.path().join("nope").join("x.md");
    assert_eq!(guard_read(&outside, &roots).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(guard_write_existing(&outside, &roots).unwrap_err().code, ErrorCode::EPathDenied);
    assert_eq!(guard_write_new(&outside, &roots).unwrap_err().code, ErrorCode::EPathDenied);
    // Relative and root-relative candidates are never under an absolute root.
    assert_eq!(guard_read(Path::new("x.md"), &roots).unwrap_err().code, ErrorCode::EPathDenied);
    // Inside the root a missing file is an I/O error from canonicalize (the lexical gate passed).
    let inside = root.join("missing.md");
    assert_ne!(guard_read(&inside, &roots).unwrap_err().code, ErrorCode::EPathDenied);
}

#[test]
fn rejects_non_md_and_secret_names() {
    let (_t, root) = setup();
    for name in ["a.txt", ".env", "auth.json", "config.yaml", "state.db", "state.db-wal", "x.MD.bak"] {
        let p = root.join(name);
        touch(&p);
        assert_eq!(guard_write_existing(&p, &[root.clone()]).unwrap_err().code, ErrorCode::EPathDenied, "{name}");
    }
    assert_eq!(guard_write_new(&root.join("new.json"), &[root.clone()]).unwrap_err().code, ErrorCode::EPathDenied);
    // Larger than 2 MiB.
    let big = root.join("big.md");
    std::fs::write(&big, vec![b'a'; 2 * 1024 * 1024 + 1]).unwrap();
    assert_eq!(guard_write_existing(&big, &[root]).unwrap_err().code, ErrorCode::EPathDenied);
}

#[test]
fn accepts_md_inside_root() {
    let (_t, root) = setup();
    let p = root.join("skills").join("demo").join("SKILL.md");
    touch(&p);
    let c = guard_write_existing(&p, &[root.clone()]).unwrap();
    assert!(c.ends_with(Path::new("skills").join("demo").join("SKILL.md")));
    let upper = root.join("NOTES.MD");
    touch(&upper);
    assert!(guard_write_existing(&upper, &[root.clone()]).is_ok());
    let n = guard_write_new(&root.join("skills").join("new").join("deep").join("SKILL.md"), &[root.clone()]).unwrap();
    assert!(n.ends_with(Path::new("new").join("deep").join("SKILL.md")));
    assert!(guard_read(&p, &[root]).is_ok());
}

#[test]
fn rejects_root_too_broad() {
    use hermes_companion_lib::settings::validate_root;
    let home = dirs::home_dir().expect("home dir");
    assert_eq!(validate_root(&home).unwrap_err().code, ErrorCode::EConfig);
    #[cfg(windows)]
    let drive = PathBuf::from(r"C:\");
    #[cfg(not(windows))]
    let drive = PathBuf::from("/");
    assert_eq!(validate_root(&drive).unwrap_err().code, ErrorCode::EConfig);
    assert_eq!(validate_root(Path::new("relative/dir")).unwrap_err().code, ErrorCode::EConfig);
    let (_t, root) = setup();
    assert!(validate_root(&root).is_ok());
}

#[test]
fn scripts_are_writable_only_inside_the_apps_skills() {
    use hermes_companion_lib::fs_guard::{guard_write_existing_in, guard_write_new_in};
    let t = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(t.path()).unwrap();
    let skills = root.join("skills");
    let roots = [skills.clone(), root.join("work")];
    let put = |rel: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
        p
    };
    let ok = put("skills/o/scripts/orch.py");
    assert!(guard_write_existing_in(&ok, &roots, Some(&skills)).is_ok());
    assert!(guard_write_new_in(&skills.join("o/scripts/new.ps1"), &roots, Some(&skills)).is_ok());
    // Without a skills folder, outside it, not in a skill, a denied name, or not a text type: refused.
    assert!(guard_write_existing(&ok, &roots).is_err());
    for rel in ["work/a.py", "skills/loose.py", "skills/o/config.yaml", "skills/o/auth.json", "skills/o/tool.exe"] {
        let p = put(rel);
        assert_eq!(guard_write_existing_in(&p, &roots, Some(&skills)).unwrap_err().code, ErrorCode::EPathDenied, "{rel}");
    }
}
