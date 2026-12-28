//! `.skill` export: the package reads back with this app's importer and follows Claude's rules.

use hermes_companion_lib::store::skill_export::build_export;
use hermes_companion_lib::store::skill_import::{parse_package, run_import};
use hermes_companion_lib::store::skills::FileSkillStore;
use hermes_companion_lib::audit::AuditLog;
use std::io::Read;

mod common;

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

fn store(home: &std::path::Path) -> FileSkillStore {
    FileSkillStore::new(home, common::fixed_clock())
}

fn put(home: &std::path::Path, rel: &str, bytes: &[u8]) {
    let p = home.join("skills").join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn zipped(bytes: &[u8], name: &str) -> String {
    let mut ar = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    ar.by_name(name).unwrap().read_to_string(&mut text).unwrap();
    text
}

#[test]
fn an_exported_skill_imports_back_with_its_files_and_text() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("a");
    put(&home, "bao-cao/SKILL.md", "---\nname: bao-cao\ndescription: \"Viết báo cáo: tuần\"\n---\n\nBước 1.\n".as_bytes());
    put(&home, "bao-cao/scripts/run.py", b"print(1)\n");
    put(&home, "bao-cao/assets/logo.bin", &[0, 159, 146, 150]);
    put(&home, "bao-cao/SKILL.md.bak.20260101T000000", b"old");
    let out = build_export(&store(&home), "bao-cao").unwrap();
    assert_eq!(out.files, ["SKILL.md", "assets/logo.bin", "scripts/run.py"]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);

    let pkg = parse_package("bao-cao.skill", &out.bytes).unwrap();
    assert_eq!((pkg.name.as_str(), pkg.description.as_str()), ("bao-cao", "Viết báo cáo: tuần"));

    // Into a second, empty home, through the same path the upload dialog uses.
    let other = store(&tmp.path().join("b"));
    let audit = AuditLog::new(tmp.path().join("audit.jsonl"));
    let report = run_import(&other, &audit, "bao-cao.skill", &b64(&out.bytes), false, false).unwrap();
    assert!(report.installed);
    let doc = other.doc("bao-cao").unwrap();
    assert_eq!((doc.description.as_str(), doc.body.as_str()), ("Viết báo cáo: tuần", "Bước 1.\n"));
    assert_eq!(std::fs::read(tmp.path().join("b/skills/bao-cao/assets/logo.bin")).unwrap(), [0, 159, 146, 150]);
}

#[test]
fn the_exported_copy_follows_claudes_rules_and_the_original_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let original = "\u{feff}---\r\nname: Old Name\r\ndescription: Use when: a <tag> appears\r\nlicense: MIT\r\nmetadata:\r\n  owner: me\r\nversion: 2\r\n---\r\nText.\r\n";
    put(tmp.path(), "x/SKILL.md", original.as_bytes());
    put(tmp.path(), "x/ghi chú.txt", b"n");
    put(tmp.path(), "x/node_modules/a.js", b"n");
    put(tmp.path(), "x/sub/SKILL.md", b"n");
    let out = build_export(&store(tmp.path()), "x").unwrap();
    assert_eq!(out.files, ["SKILL.md"]);
    assert_eq!(zipped(&out.bytes, "x/SKILL.md"), "---\nname: x\ndescription: \"Use when: a ‹tag› appears\"\nlicense: MIT\nmetadata:\n  owner: me\n---\n\nText.\n");
    let all = out.warnings.join("\n");
    for expected in ["'<' and '>'", "left out of the exported copy: version", "ghi chú.txt", "node_modules", "sub/SKILL.md"] {
        assert!(all.contains(expected), "{expected}: {all}");
    }
    assert_eq!(std::fs::read_to_string(tmp.path().join("skills/x/SKILL.md")).unwrap(), original);
}

#[test]
fn a_missing_skill_or_one_over_the_limits_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(build_export(&store(tmp.path()), "none").is_err());
    assert!(build_export(&store(tmp.path()), "../x").is_err());
    put(tmp.path(), "big/SKILL.md", b"---\ndescription: d\n---\nt\n");
    put(tmp.path(), "big/blob.bin", &vec![0; 2 * 1024 * 1024 + 1]);
    assert!(build_export(&store(tmp.path()), "big").unwrap_err().message.contains("blob.bin"));
}

#[test]
fn the_file_list_leads_with_skill_md_and_every_entry_can_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    put(tmp.path(), "x/SKILL.md", b"---\ndescription: d\n---\nt\n");
    put(tmp.path(), "x/assets/logo.bin", &[0, 159]);
    put(tmp.path(), "x/SKILL.md.bak.20260101T000000", b"old");
    let s = store(tmp.path());
    let list: Vec<(String, u64)> = s.file_list("x").unwrap().into_iter().map(|f| (f.path, f.size_bytes)).collect();
    assert_eq!(list, [("SKILL.md".to_string(), 25), ("assets/logo.bin".to_string(), 2)]);
    assert!(s.view_file("x", "SKILL.md").unwrap().starts_with("---\n"));
    assert!(s.view_file("x", "assets/logo.bin").is_err());
    assert!(s.file_list("none").is_err());
}

#[test]
fn a_supporting_file_is_saved_with_a_backup_and_its_line_endings() {
    let tmp = tempfile::tempdir().unwrap();
    put(tmp.path(), "x/SKILL.md", b"---\ndescription: d\n---\nt\n");
    put(tmp.path(), "x/scripts/run.bat", b"echo one\r\necho two\r\n");
    put(tmp.path(), "x/logo.bin", &[0, 159]);
    let s = store(tmp.path());
    let (path, text) = s.save_file("x", "scripts/run.bat", "echo 1\necho 2\n").unwrap();
    assert_eq!(text, "echo 1\r\necho 2\r\n");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let backups: Vec<_> = std::fs::read_dir(tmp.path().join("skills/x/scripts")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("run.bat.bak")).collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read(backups[0].path()).unwrap(), b"echo one\r\necho two\r\n");
    // The copy is not part of the skill, and only listed text files can be written.
    assert_eq!(s.supporting_files("x").unwrap(), ["logo.bin", "scripts/run.bat"]);
    let backup = format!("scripts/{}", backups[0].file_name().to_string_lossy());
    for refused in ["SKILL.md", "new.txt", "../x/SKILL.md", "logo.bin", backup.as_str()] {
        assert!(s.save_file("x", refused, "y").is_err(), "{refused}");
    }
    assert!(!tmp.path().join("skills/x/new.txt").exists());
    assert!(s.save_file("x", "scripts/run.bat", &"a".repeat(200 * 1024 + 1)).is_err());
}

#[test]
fn no_backup_copy_goes_into_the_package_or_the_file_list() {
    let tmp = tempfile::tempdir().unwrap();
    put(tmp.path(), "x/SKILL.md", b"---\ndescription: d\n---\nt\n");
    put(tmp.path(), "x/scripts/run.py", b"print()");
    for backup in ["run.py.bak.20261228T101010", "run.py.bak.20261228-101010", "run.py.bak.20261228-101010-2", "run.py.undone.20261228-101010", "run.py.rewound.20261228-101010"] {
        put(tmp.path(), &format!("x/scripts/{backup}"), b"old");
    }
    put(tmp.path(), "x/SKILL.md.bak.20261228-101010", b"old");
    put(tmp.path(), "x/notes.BAK", b"by hand");
    let s = store(tmp.path());
    let export = build_export(&s, "x").unwrap();
    assert_eq!(export.files, ["SKILL.md", "scripts/run.py"]);
    // Only the hand-made one is mentioned, and the tree still shows it.
    assert_eq!(export.warnings.len(), 1, "{:?}", export.warnings);
    assert_eq!(s.supporting_files("x").unwrap(), ["notes.BAK", "scripts/run.py"]);
}
