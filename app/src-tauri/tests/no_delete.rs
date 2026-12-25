//! T2 §5.7 step 8: no code path in src/ calls remove_file or remove_dir* on user data.
//! Temp-file cleanup is tempfile's own drop guard (not a call in src/), so zero matches are allowed.

use std::path::Path;

fn scan(dir: &Path, hits: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            scan(&p, hits);
        } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
            let text = std::fs::read_to_string(&p).unwrap();
            for (i, line) in text.lines().enumerate() {
                if line.contains("remove_file") || line.contains("remove_dir") {
                    hits.push(format!("{}:{}: {}", p.display(), i + 1, line.trim()));
                }
            }
        }
    }
}

#[test]
fn no_remove_calls_in_src() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut hits = Vec::new();
    scan(&src, &mut hits);
    assert!(hits.is_empty(), "delete calls found:\n{}", hits.join("\n"));
}

#[test]
fn no_delete_or_drop_statements_in_the_database_code() {
    fn walk(dir: &Path, hits: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, hits);
            } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
                for (i, line) in std::fs::read_to_string(&p).unwrap().lines().enumerate() {
                    let up = line.to_uppercase();
                    if up.contains("DELETE FROM") || up.contains("DROP TABLE") || up.contains("DROP INDEX") {
                        hits.push(format!("{}:{}: {}", p.display(), i + 1, line.trim()));
                    }
                }
            }
        }
    }
    let mut hits = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut hits);
    assert!(hits.is_empty(), "the app never deletes data, also not in SQLite:\n{}", hits.join("\n"));
}
