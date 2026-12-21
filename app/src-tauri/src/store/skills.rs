//! `skills/<name>/SKILL.md`: frontmatter `name`, `description`, then the body.

use super::{read_text_opt, write_file};
use crate::agent::{valid_skill_name, SkillStore};
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::util::{mtime_rfc3339, Clock};
use std::path::PathBuf;
use std::sync::Mutex;

pub const BODY_MAX_BYTES: usize = 64 * 1024;
pub const DESCRIPTION_MAX: usize = 1024;

pub struct FileSkillStore {
    dir: PathBuf,
    clock: Clock,
    lock: Mutex<()>,
}

/// (name, description, body) from SKILL.md text. Missing frontmatter -> empty description, whole text as body.
pub fn parse(text: &str) -> (String, String, String) {
    let t = text.replace("\r\n", "\n");
    let Some(rest) = t.strip_prefix("---\n") else { return (String::new(), String::new(), t) };
    let (head, body) = match rest.find("\n---\n") {
        Some(i) => (&rest[..i], &rest[i + 5..]),
        None => match rest.strip_suffix("\n---") {
            Some(h) => (h, ""),
            None => return (String::new(), String::new(), t),
        },
    };
    let (mut name, mut desc) = (String::new(), String::new());
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let v = v.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
            match k.trim() {
                "name" => name = v,
                "description" => desc = v,
                _ => {}
            }
        }
    }
    (name, desc, body.strip_prefix('\n').unwrap_or(body).to_string())
}

impl FileSkillStore {
    pub fn new(agent_home: impl Into<PathBuf>, clock: Clock) -> Self {
        FileSkillStore { dir: agent_home.into().join("skills"), clock, lock: Mutex::new(()) }
    }

    fn file(&self, name: &str) -> CmdResult<PathBuf> {
        valid_skill_name(name)?;
        Ok(self.dir.join(name).join("SKILL.md"))
    }

    /// Entries sorted by name; directories with invalid names or without SKILL.md are skipped.
    pub fn infos(&self) -> CmdResult<Vec<SkillInfo>> {
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(CommandError::io("list skills", &e)),
        };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if valid_skill_name(&name).is_err() {
                continue;
            }
            let path = e.path().join("SKILL.md");
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            if !meta.is_file() {
                continue;
            }
            let text = read_text_opt(&path).ok().flatten().unwrap_or_default();
            let (_, description, _) = parse(&text);
            out.push(SkillInfo { name, description, size_bytes: meta.len(), updated_at: mtime_rfc3339(&meta) });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn doc(&self, name: &str) -> CmdResult<SkillDoc> {
        let path = self.file(name)?;
        let text = read_text_opt(&path)?.ok_or_else(|| err(ErrorCode::ENotFound, format!("skill '{name}' not found")))?;
        let (_, description, body) = parse(&text);
        Ok(SkillDoc { name: name.to_string(), description, body, path: path.to_string_lossy().to_string() })
    }

    /// Create or update; an existing SKILL.md is backed up first.
    pub fn save_doc(&self, name: &str, description: &str, body: &str) -> CmdResult<SkillDoc> {
        let path = self.file(name)?;
        let desc = description.split_whitespace().collect::<Vec<_>>().join(" ");
        if desc.is_empty() || desc.chars().count() > DESCRIPTION_MAX {
            return Err(err(ErrorCode::EParse, format!("description must be 1..{DESCRIPTION_MAX} characters")));
        }
        if body.len() > BODY_MAX_BYTES {
            return Err(err(ErrorCode::ELimit, format!("skill body is {} bytes; the limit is {BODY_MAX_BYTES}", body.len())));
        }
        let text = format!("---\nname: {name}\ndescription: {desc}\n---\n\n{body}");
        {
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            write_file(&path, text.as_bytes(), true, &self.clock)?;
        }
        self.doc(name)
    }
}

impl SkillStore for FileSkillStore {
    fn list(&self) -> CmdResult<Vec<(String, String)>> {
        Ok(self.infos()?.into_iter().map(|i| (i.name, i.description)).collect())
    }

    fn view(&self, name: &str) -> CmdResult<String> {
        let path = self.file(name)?;
        read_text_opt(&path)?.ok_or_else(|| err(ErrorCode::ENotFound, format!("skill '{name}' not found")))
    }

    fn save(&self, name: &str, description: &str, body: &str) -> CmdResult<String> {
        Ok(self.save_doc(name, description, body)?.path)
    }
}
