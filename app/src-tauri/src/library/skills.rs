//! Skill scan: `skills/<category>/<name>/SKILL.md` (plus `.hub` and `pending/skills`, read-only).

use super::rel_string;
use crate::model::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Minimal top-level `key: value` frontmatter reader. Folded/multi-line values are kept as raw text.
pub fn frontmatter(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    if lines.next().map(|l| l.trim_end()) != Some("---") {
        return out;
    }
    let mut current: Option<String> = None;
    for line in lines {
        let t = line.trim_end();
        if t == "---" || t == "..." {
            break;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(k) = &current {
                let e = out.entry(k.clone()).or_insert_with(String::new);
                if !e.is_empty() {
                    e.push(' ');
                }
                e.push_str(line.trim());
            }
            continue;
        }
        if let Some(i) = t.find(':') {
            let key = t[..i].trim().to_string();
            let mut val = t[i + 1..].trim().to_string();
            if val == ">" || val == "|" || val == ">-" || val == "|-" {
                val.clear();
            }
            if val.len() >= 2 && ((val.starts_with('"') && val.ends_with('"')) || (val.starts_with('\'') && val.ends_with('\''))) {
                val = val[1..val.len() - 1].to_string();
            }
            out.insert(key.clone(), val);
            current = Some(key);
        }
    }
    out
}

fn walk_skill_files(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let p = e.path();
        if ft.is_dir() {
            walk_skill_files(&p, depth + 1, out);
        } else if ft.is_file() && e.file_name().to_string_lossy() == "SKILL.md" {
            out.push(p);
        }
    }
}

pub fn scan(home: &Path) -> SkillList {
    let mut warnings = Vec::new();
    let skills_root = home.join("skills");
    let mut items = Vec::new();
    if !skills_root.is_dir() {
        warnings.push(format!("không tìm thấy thư mục skills: {}", skills_root.display()));
    }
    let mut files = Vec::new();
    walk_skill_files(&skills_root, 1, &mut files);
    let pending_root = home.join("pending").join("skills");
    let mut pending = Vec::new();
    walk_skill_files(&pending_root, 1, &mut pending);
    for (root, list, pending_flag) in [(&skills_root, files, false), (&pending_root, pending, true)] {
        for f in list {
            let text = match std::fs::read(&f) {
                Ok(b) => String::from_utf8_lossy(&b).to_string(),
                Err(e) => {
                    warnings.push(format!("{}: {e}", f.display()));
                    continue;
                }
            };
            let fm = frontmatter(&text);
            let skill_dir = f.parent().unwrap_or(root);
            let rel_in_root = skill_dir.strip_prefix(root).unwrap_or(skill_dir);
            let comps: Vec<String> = rel_in_root.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
            let category = if comps.len() >= 2 { Some(comps[..comps.len() - 1].join("/")) } else { None };
            let dir_name = comps.last().cloned().unwrap_or_default();
            let read_only = pending_flag
                || comps.first().map(|c| c == ".hub").unwrap_or(false)
                || crate::fs_guard::is_synced_skill_path(&f);
            items.push(SkillEntry {
                name: fm.get("name").filter(|n| !n.is_empty()).cloned().unwrap_or(dir_name),
                category,
                rel_path: rel_string(&f, home),
                description: fm.get("description").filter(|d| !d.is_empty()).cloned(),
                version: fm.get("version").filter(|d| !d.is_empty()).cloned(),
                size_bytes: std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0),
                enabled: None,
                read_only,
            });
        }
    }
    SkillList { root: crate::fs_guard::display_path(&skills_root), items, api_names: None, warnings }
}

/// Merge API names (enabled flags) into the disk list.
pub fn merge_api(list: &mut SkillList, api: Vec<(String, Option<bool>)>) {
    for item in list.items.iter_mut() {
        if let Some((_, en)) = api.iter().find(|(n, _)| n == &item.name) {
            item.enabled = *en;
        }
    }
    list.api_names = Some(api.into_iter().map(|(n, _)| n).collect());
}
