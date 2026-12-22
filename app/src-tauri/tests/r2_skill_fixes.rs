//! Review round 2 fixes for skills: lenient frontmatter (F1), linear scanning and size cap (F2),
//! hidden characters (F3), escapes in double-quoted values (F5), `skill_view` path rules (F6).

use hermes_companion_lib::agent::SkillStore;
use hermes_companion_lib::model::*;
use hermes_companion_lib::store::skill_import::*;
use hermes_companion_lib::store::skills::{collapse_ws, parse, FileSkillStore};
use hermes_companion_lib::util::Clock;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn clock() -> Clock {
    Arc::new(|| chrono::Local.timestamp_opt(1_700_000_000, 0).unwrap())
}
use chrono::TimeZone;

fn store() -> (tempfile::TempDir, FileSkillStore) {
    let tmp = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(tmp.path()).unwrap().join("agent");
    std::fs::create_dir_all(&home).unwrap();
    let s = FileSkillStore::new(&home, clock());
    (tmp, s)
}

fn desc_of(fm: &str) -> String {
    parse(&format!("---\nname: x\n{fm}---\nbody\n")).1
}

fn nasty() -> Vec<String> {
    let mut v: Vec<String> = [
        "Fix issue #12 in repo",
        "#hashtag first",
        "C # code",
        "\"Foo\" skill for bar",
        "'x' and 'y' tools",
        "\"fully quoted\"",
        "'single quoted'",
        "\"",
        "'",
        "\"leading only",
        "trailing only\"",
        "> quote style",
        ">",
        "|",
        "| pipe",
        ">- folded",
        "key: value: more",
        "Use when: the user says \"hi\" # not a comment",
        "back\\slash \\n \\\\ \\x41 \\u0041",
        "C:\\dir\\file",
        "tab\tinside",
        "Trích xuất văn bản từ PDF — dùng khi người dùng nhắc đến tệp",
        "日本語の説明: 設計書を読む #メモ",
        "emoji 🎉 and ünïcödé",
        "- dash start",
        "? question",
        "[flow] {map}",
        "`code` & *star* !bang %pct @at",
        "a --- b",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.push("x".repeat(1024));
    v.push(format!("\"{}\"", "y".repeat(1022)));
    v
}

// ---------------------------------------------------------------- F1

#[test]
fn r2_f1_round_trip_save_doc_then_read_returns_the_same_text() {
    let (_t, s) = store();
    for (i, d) in nasty().iter().enumerate() {
        let name = format!("t{i}");
        let want = collapse_ws(d);
        let doc = s.save_doc(&name, d, "# Body heading\ntext").unwrap();
        assert_eq!(doc.description, want, "doc() for {d:?}");
        assert!(doc.body.contains("# Body heading\ntext"), "{:?}", doc.body);
        let info = s.infos().unwrap().into_iter().find(|x| x.name == name).unwrap();
        assert_eq!(info.description, want, "infos() for {d:?}");
        // and through the listing the agent prompt uses
        let listed = s.list().unwrap().into_iter().find(|(n, _)| *n == name).unwrap();
        assert_eq!(listed.1, want, "list() for {d:?}");
    }
}

#[test]
fn r2_f1_new_saves_are_written_double_quoted_on_one_line() {
    let (_t, s) = store();
    let doc = s.save_doc("q", "He said \"hi\" \\ # ok", "b").unwrap();
    let raw = std::fs::read_to_string(&doc.path).unwrap();
    assert!(raw.contains("description: \"He said \\\"hi\\\" \\\\ # ok\"\n"), "{raw}");
    assert_eq!(raw.lines().count(), 6, "{raw}"); // ---, name, description, ---, blank, body
}

#[test]
fn r2_f1_legacy_unquoted_files_parse_to_the_same_text_as_before_the_upgrade() {
    // the previous version wrote `description: {desc}` verbatim
    for d in nasty() {
        let legacy_wrote_quote_pair = (d.starts_with('"') && d.ends_with('"') && d.len() > 1) || (d.starts_with('\'') && d.ends_with('\'') && d.len() > 1);
        let pure_marker = matches!(d.as_str(), ">" | "|");
        if legacy_wrote_quote_pair || pure_marker || d.contains('\\') && d.starts_with('"') {
            continue; // these were already ambiguous under the old parser (quotes at both ends were trimmed)
        }
        assert_eq!(desc_of(&format!("description: {d}\n")), collapse_ws(&d), "legacy {d:?}");
    }
    // spot checks named in the review
    assert_eq!(desc_of("description: Fix issue #12 in repo\n"), "Fix issue #12 in repo");
    assert_eq!(desc_of("description: \"Foo\" skill for bar\n"), "\"Foo\" skill for bar");
    assert_eq!(desc_of("description: 'x' and 'y' tools\n"), "'x' and 'y' tools");
    assert_eq!(desc_of("description: > quote style\n"), "> quote style");
    assert_eq!(desc_of("description: | pipe\n"), "| pipe");
    assert_eq!(desc_of("description: #hashtag first\n"), "#hashtag first");
    // a fully quoted legacy line loses only its two quotes, as before
    assert_eq!(desc_of("description: \"quoted\"\n"), "quoted");
}

#[test]
fn r2_f1_quote_rules_block_headers_and_nested_keys() {
    // closing quote last -> quoted; text after it -> plain verbatim
    assert_eq!(desc_of("description: \"a b\"   \n"), "a b");
    assert_eq!(desc_of("description: \"a\" b\n"), "\"a\" b");
    assert_eq!(desc_of("description: \"never closed\n"), "\"never closed");
    assert_eq!(desc_of("description: 'it''s'\n"), "it's");
    // block scalars only for an exact header
    for h in ["|", ">", "|-", ">+", "|2", ">-1", ">2+"] {
        assert_eq!(desc_of(&format!("description: {h}\n  one\n  two\n")), "one two", "{h}");
    }
    for plain in [">>", "|x", "> note", ">-- x", "|--"] {
        assert_eq!(desc_of(&format!("description: {plain}\n")), plain, "{plain}");
    }
    // top-level keys only
    assert_eq!(desc_of("description: top\nmetadata:\n  description: nested\n"), "top");
}

// ---------------------------------------------------------------- F2

#[test]
fn r2_f2_unterminated_quote_is_linear_and_the_frontmatter_is_capped() {
    // inside the cap: an unclosed quote followed by many lines
    let mut fm = String::from("description: \"x\n");
    while fm.len() < 60 * 1024 {
        fm.push_str("  a\n");
    }
    let t = Instant::now();
    let d = desc_of(&fm);
    assert!(t.elapsed() < Duration::from_secs(2), "60 KiB took {:?}", t.elapsed());
    assert!(d.starts_with("\"x a a"), "{}", &d[..20]);

    // 2 MiB hostile input: closed frontmatter far over the cap
    let mut big = String::from("---\nname: x\ndescription: \"x\n");
    while big.len() < 2 * 1024 * 1024 - 64 {
        big.push_str("  a\n");
    }
    big.push_str("---\nbody\n");
    let t = Instant::now();
    let (n, d, _) = parse(&big);
    assert!(t.elapsed() < Duration::from_secs(2), "2 MiB took {:?}", t.elapsed());
    assert_eq!((n.as_str(), d.as_str()), ("", ""), "list: an oversized frontmatter counts as none");
    // the same file without the closing line is simply text
    let t = Instant::now();
    let _ = parse(&big[..big.len() - 9]);
    assert!(t.elapsed() < Duration::from_secs(2));

    // import: a readable error
    let e = parse_package("big.md", big.as_bytes()).unwrap_err();
    assert_eq!(e.code, ErrorCode::ELimit);
    assert!(e.message.contains("frontmatter") && e.message.contains("64 KiB"), "{}", e.message);

    // just under the cap still works
    let ok = format!("---\nname: x\ndescription: \"{}\"\n---\nb\n", "y".repeat(60 * 1024));
    assert_eq!(parse_package("a.md", ok.as_bytes()).unwrap().description.chars().count(), 1024);
}

// ---------------------------------------------------------------- F3

#[test]
fn r2_f3_tag_characters_and_other_invisibles_are_warned_and_escaped() {
    // only the character under test; no U+200B anywhere
    let cases: Vec<(char, &str)> = vec![
        ('\u{E0041}', "<U+E0041>"),
        ('\u{E0001}', "<U+E0001>"),
        ('\u{E007F}', "<U+E007F>"),
        ('\u{2060}', "<U+2060>"),
        ('\u{2064}', "<U+2064>"),
        ('\u{00AD}', "<U+00AD>"),
        ('\u{FEFF}', "<U+FEFF>"),
        ('\u{180E}', "<U+180E>"),
        ('\u{034F}', "<U+034F>"),
        ('\u{3164}', "<U+3164>"),
        ('\u{E0100}', "<U+E0100>"),
    ];
    for (c, esc) in cases {
        let in_body = format!("---\nname: s\ndescription: plain\n---\nhello{c}there\n");
        let p = parse_package("s.md", in_body.as_bytes()).unwrap();
        assert!(p.warnings.iter().any(|w| w.contains("hidden")), "body {c:?}: {:?}", p.warnings);
        let in_desc = format!("---\nname: s\ndescription: hi{c}{c} there\n---\nbody\n");
        let p = parse_package("s.md", in_desc.as_bytes()).unwrap();
        assert!(p.warnings.iter().any(|w| w.contains("description contains")), "desc {c:?}: {:?}", p.warnings);
        assert!(p.description.contains(esc) && !p.description.contains(c), "{c:?}: {}", p.description);
        assert_eq!(neutralize(&format!("a{c}b")), format!("a{esc}b"));
    }
    // ordinary text is untouched
    assert_eq!(neutralize("Tiếng Việt 日本語 é"), "Tiếng Việt 日本語 é");
}

fn neutralize(s: &str) -> String {
    hermes_companion_lib::agent::tools::neutralize_for_display(s)
}

// ---------------------------------------------------------------- F5

#[test]
fn r2_f5_double_quoted_escapes_are_decoded() {
    assert_eq!(desc_of("description: \"Tr\\xEDch xu\\u1EA5t\"\n"), "Trích xuất");
    assert_eq!(desc_of("description: \"\\u65E5\\u672C\\u8A9E \\U0001F389\"\n"), "日本語 🎉");
    assert_eq!(desc_of("description: \"a\\tb\\nc\\\\d\\/e\\\"f\\r\\0\"\n"), "a b c\\d/e\"f \0");
    // invalid escapes stay as typed
    assert_eq!(desc_of("description: \"\\xZZ \\u12 \\q\"\n"), "\\xZZ \\u12 \\q");
    // single quotes decode only ''
    assert_eq!(desc_of("description: 'a\\xEDb ''c'''\n"), "a\\xEDb 'c'");
    // the hidden-character check runs on the decoded value
    let md = "---\nname: s\ndescription: \"hi\\U000E0041\"\n---\nbody\n";
    let p = parse_package("s.md", md.as_bytes()).unwrap();
    assert!(p.warnings.iter().any(|w| w.contains("description contains")), "{:?}", p.warnings);
    assert!(p.description.contains("<U+E0041>"), "{}", p.description);
}

// ---------------------------------------------------------------- F6

#[test]
fn r2_f6_skill_view_reads_and_lists_hand_made_files_with_spaces_and_accents() {
    let (_t, s) = store();
    s.save_doc("hand", "d", "b").unwrap();
    let dir = s.skill_dir("hand").unwrap();
    std::fs::create_dir_all(dir.join("tài liệu")).unwrap();
    std::fs::write(dir.join("my notes.md"), "NOTES").unwrap();
    std::fs::write(dir.join("tài liệu").join("ghi chú.md"), "VN").unwrap();
    std::fs::write(dir.join("a.md"), "A").unwrap();
    let v = s.view_with("hand", None).unwrap();
    for n in ["a.md", "my notes.md", "tài liệu/ghi chú.md"] {
        assert!(v.contains(n), "{n} missing: {v}");
    }
    assert_eq!(s.view_with("hand", Some("my notes.md")).unwrap(), "NOTES");
    assert_eq!(s.view_with("hand", Some("tài liệu/ghi chú.md")).unwrap(), "VN");

    // the safety rules stay
    for bad in ["../x", "a/../../x", "/etc/passwd", "C:/x", "a\\b", "x\0y", "a\u{202e}b.md", "a\u{200b}b.md", "a\u{e0041}b", "a\u{1b}b", "CON", "", "a//b", "./a", "trail "] {
        assert_eq!(s.view_with("hand", Some(bad)).unwrap_err().code, ErrorCode::EPathDenied, "{bad:?}");
    }
    // a file with a hidden character in its name is not listed
    #[cfg(unix)]
    {
        std::fs::write(dir.join("evil\u{202e}.md"), "x").unwrap();
        assert!(!s.supporting_files("hand").unwrap().iter().any(|n| n.contains('\u{202e}')));
    }
    // packaged paths stay ASCII-only
    assert!(validate_rel_path("my notes.md").is_err());
    assert!(validate_rel_path("tài.md").is_err());
    assert!(validate_view_path("my notes.md").is_ok());
}
