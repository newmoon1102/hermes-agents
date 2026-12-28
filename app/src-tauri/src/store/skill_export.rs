//! Skill export: a `.skill` package (zip, `<name>/SKILL.md` plus its files), the layout Claude's packager makes.
//! The package is checked with this app's own importer before it is handed out.
//!
//! Only the exported copy is adjusted to Claude's rules (frontmatter keys, name, description); the skill on disk
//! is never changed.

use super::skill_import::{parse_package, validate_rel_path, MAX_FILE_BYTES, MAX_FILES, MAX_TOTAL_BYTES};
use super::skills::{collapse_ws, first_body_line, is_app_backup, parse_frontmatter, yaml_double_quote, FileSkillStore, DESCRIPTION_MAX};
use crate::error::{err, CmdResult};
use crate::model::*;
use std::io::{Cursor, Write};
use std::path::Path;

/// Frontmatter keys Claude accepts besides `name` and `description`.
const KEPT_KEYS: [&str; 4] = ["license", "allowed-tools", "metadata", "compatibility"];

#[derive(Debug)]
pub struct Export {
    pub bytes: Vec<u8>,
    /// Paths inside the skill folder, `SKILL.md` first.
    pub files: Vec<String>,
    pub warnings: Vec<String>,
}

/// SKILL.md as Claude accepts it: `name` equal to the folder, a quoted one-line description without angle
/// brackets, the other keys Claude knows kept as written, and the text unchanged.
fn portable_skill_md(name: &str, text: &str, warnings: &mut Vec<String>) -> CmdResult<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let (fm, body) = parse_frontmatter(&text);
    if fm.oversized {
        return Err(err(ErrorCode::ELimit, "the frontmatter of SKILL.md is too large"));
    }
    let mut desc = collapse_ws(&fm.description.unwrap_or_default());
    if desc.is_empty() {
        desc = first_body_line(&body).ok_or_else(|| err(ErrorCode::EParse, "SKILL.md has no description and no text to take one from"))?;
        warnings.push("SKILL.md had no description; its first line of text is used".to_string());
    }
    if desc.contains(['<', '>']) {
        desc = desc.replace('<', "‹").replace('>', "›");
        warnings.push("'<' and '>' in the description were replaced; Claude does not accept them".to_string());
    }
    if desc.chars().count() > DESCRIPTION_MAX {
        desc = desc.chars().take(DESCRIPTION_MAX).collect();
        warnings.push(format!("the description was cut to {DESCRIPTION_MAX} characters"));
    }
    if name.contains("claude") || name.contains("anthropic") {
        warnings.push("the name contains 'claude' or 'anthropic'; claude.ai may refuse it".to_string());
    }

    let mut kept = String::new();
    let mut dropped: Vec<String> = Vec::new();
    let lines: Vec<&str> = text.split('\n').collect();
    let head_end = match lines.first() {
        Some(l) if l.trim_end() == "---" => lines.iter().skip(1).position(|l| l.trim_end() == "---").map(|i| i + 1),
        _ => None,
    };
    if let Some(end) = head_end {
        // A top-level key owns every following line up to the next top-level key.
        let (mut keep, mut seen) = (false, Vec::new());
        for l in &lines[1..end] {
            let top = !l.is_empty() && !l.starts_with([' ', '\t', '-', '#']);
            if top {
                let key = l.split(':').next().unwrap_or("").trim();
                keep = KEPT_KEYS.contains(&key) && !seen.contains(&key);
                seen.push(key);
                if !keep && key != "name" && key != "description" && !KEPT_KEYS.contains(&key) {
                    dropped.push(key.chars().take(40).collect());
                }
            }
            if keep {
                kept.push_str(l);
                kept.push('\n');
            }
        }
    }
    if !dropped.is_empty() {
        warnings.push(format!("frontmatter keys Claude does not accept were left out of the exported copy: {}", dropped.join(", ")));
    }
    Ok(format!("---\nname: {name}\ndescription: {}\n{kept}---\n\n{body}", yaml_double_quote(&desc)))
}

/// Folders and files Claude's packager leaves out, and nested SKILL.md files it refuses.
fn left_out(rel: &str, is_dir: bool) -> bool {
    let last = rel.rsplit('/').next().unwrap_or(rel);
    if is_dir {
        last == "__pycache__" || last == "node_modules" || rel == "evals"
    } else {
        last == ".DS_Store" || last.ends_with(".pyc") || last.to_ascii_lowercase().ends_with(".bak") || (rel != "SKILL.md" && last.eq_ignore_ascii_case("SKILL.md"))
    }
}

fn collect(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<(String, Vec<u8>)>, warnings: &mut Vec<String>) -> CmdResult<()> {
    let rd = std::fs::read_dir(dir).map_err(|e| CommandError::io("read the skill folder", &e))?;
    let mut entries: Vec<_> = rd.collect::<Result<_, _>>().map_err(|e| CommandError::io("read the skill folder", &e))?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let fname = e.file_name().to_string_lossy().to_string();
        let rel = if prefix.is_empty() { fname.clone() } else { format!("{prefix}/{fname}") };
        let ft = e.file_type().map_err(|e| CommandError::io("read the skill folder", &e))?;
        if rel == "SKILL.md" || is_app_backup(&fname) {
            continue;
        }
        if ft.is_symlink() || !(ft.is_dir() || ft.is_file()) {
            warnings.push(format!("'{rel}' is a link and was not exported"));
        } else if left_out(&rel, ft.is_dir()) {
            warnings.push(format!("'{rel}' was not exported (Claude's packager leaves it out)"));
        } else if ft.is_dir() {
            if depth >= 8 {
                return Err(err(ErrorCode::ELimit, format!("'{rel}' is nested too deeply to export")));
            }
            collect(&e.path(), &rel, depth + 1, out, warnings)?;
        } else if validate_rel_path(&rel).is_err() {
            warnings.push(format!("'{rel}' was not exported: the file name is not allowed in a package (use ASCII letters, digits, '.', '_' and '-')"));
        } else {
            let size = e.metadata().map_err(|e| CommandError::io("read a skill file", &e))?.len();
            if size > MAX_FILE_BYTES as u64 || out.len() >= MAX_FILES {
                return Err(err(ErrorCode::ELimit, format!("cannot export: '{rel}' goes over the package limits ({MAX_FILES} files, {MAX_FILE_BYTES} bytes each)")));
            }
            out.push((rel, std::fs::read(e.path()).map_err(|e| CommandError::io("read a skill file", &e))?));
        }
    }
    Ok(())
}

pub fn build_export(store: &FileSkillStore, name: &str) -> CmdResult<Export> {
    let dir = store.skill_dir(name)?;
    let skill_md = dir.join("SKILL.md");
    let plain = |p: &Path, want_dir: bool| std::fs::symlink_metadata(p).map(|m| if want_dir { m.is_dir() } else { m.is_file() }).unwrap_or(false);
    if !plain(&dir, true) || !plain(&skill_md, false) {
        return Err(err(ErrorCode::ENotFound, format!("skill '{name}' not found")));
    }
    let mut warnings = Vec::new();
    let text = std::fs::read_to_string(&skill_md).map_err(|e| CommandError::io("read SKILL.md", &e))?;
    let mut files = vec![("SKILL.md".to_string(), portable_skill_md(name, &text, &mut warnings)?.into_bytes())];
    collect(&dir, "", 0, &mut files, &mut warnings)?;
    if files.iter().map(|(_, b)| b.len()).sum::<usize>() > MAX_TOTAL_BYTES {
        return Err(err(ErrorCode::ELimit, format!("cannot export: the skill is larger than {MAX_TOTAL_BYTES} bytes")));
    }

    let zip_err = |e: &dyn std::fmt::Display| err(ErrorCode::EIo, format!("could not build the package: {e}"));
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(0o644);
    for (rel, bytes) in &files {
        zip.start_file(format!("{name}/{rel}"), options).map_err(|e| zip_err(&e))?;
        zip.write_all(bytes).map_err(|e| zip_err(&e))?;
    }
    let bytes = zip.finish().map_err(|e| zip_err(&e))?.into_inner();

    // A package this app cannot import back is not handed out.
    let back = parse_package(&format!("{name}.skill"), &bytes)?;
    if back.name != name || back.files.len() != files.len() {
        return Err(err(ErrorCode::EParse, "the package did not read back as the same skill; nothing was saved"));
    }
    Ok(Export { bytes, files: files.into_iter().map(|(p, _)| p).collect(), warnings })
}
