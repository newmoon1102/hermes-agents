//! In-memory implementations of the store traits (tests, and the placeholder until T5's file stores).

use super::{validate_session_id, MemoryStore, NewSuggestion, SessionStore, SkillStore};
use crate::error::{err, CmdResult};
use crate::model::ErrorCode;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Mutex;

pub const MEMORY_CAP: usize = 8000;
pub const USER_CAP: usize = 4000;

#[derive(Default)]
pub struct MemSessionStore {
    pub sessions: Mutex<BTreeMap<String, (String, String, Vec<Value>)>>,
    pub todos: Mutex<BTreeMap<String, Vec<crate::model::TodoItem>>>,
}

impl SessionStore for MemSessionStore {
    fn load(&self, id: &str) -> CmdResult<Option<Vec<Value>>> {
        validate_session_id(id)?;
        Ok(self.sessions.lock().unwrap_or_else(|p| p.into_inner()).get(id).map(|s| s.2.clone()))
    }

    fn save(&self, id: &str, title: &str, model: &str, messages: &[Value]) -> CmdResult<()> {
        validate_session_id(id)?;
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.to_string(), (title.to_string(), model.to_string(), messages.to_vec()));
        Ok(())
    }

    fn load_todos(&self, id: &str) -> CmdResult<Vec<crate::model::TodoItem>> {
        validate_session_id(id)?;
        Ok(self.todos.lock().unwrap_or_else(|p| p.into_inner()).get(id).cloned().unwrap_or_default())
    }

    fn save_todos(&self, id: &str, todos: &[crate::model::TodoItem]) -> CmdResult<()> {
        validate_session_id(id)?;
        self.todos.lock().unwrap_or_else(|p| p.into_inner()).insert(id.to_string(), todos.to_vec());
        Ok(())
    }
}

#[derive(Default)]
pub struct MemMemoryStore {
    pub memory: Mutex<String>,
    pub user: Mutex<String>,
    pub suggested: Mutex<Vec<NewSuggestion>>,
}

impl MemMemoryStore {
    fn slot(&self, target: &str) -> CmdResult<(&Mutex<String>, usize)> {
        match target {
            "memory" => Ok((&self.memory, MEMORY_CAP)),
            "user" => Ok((&self.user, USER_CAP)),
            _ => Err(err(ErrorCode::EParse, "target must be \"memory\" or \"user\"")),
        }
    }
}

impl MemoryStore for MemMemoryStore {
    fn suggest(&self, new: NewSuggestion) -> CmdResult<String> {
        let mut all = self.suggested.lock().unwrap_or_else(|p| p.into_inner());
        all.push(new);
        Ok(format!("{:016}", all.len()))
    }

    fn read(&self, target: &str) -> CmdResult<String> {
        let (m, _) = self.slot(target)?;
        Ok(m.lock().unwrap_or_else(|p| p.into_inner()).clone())
    }

    fn add(&self, target: &str, text: &str) -> CmdResult<String> {
        let (m, cap) = self.slot(target)?;
        let mut cur = m.lock().unwrap_or_else(|p| p.into_inner());
        let next = if cur.trim().is_empty() { text.trim().to_string() } else { format!("{}\n§\n{}", cur.trim_end(), text.trim()) };
        if next.chars().count() > cap {
            return Err(err(ErrorCode::ELimit, format!("{target} memory would exceed {cap} characters")));
        }
        *cur = next;
        Ok(format!("Saved to {target} memory ({} of {cap} characters used).", cur.chars().count()))
    }
}

#[derive(Default)]
pub struct MemSkillStore {
    pub skills: Mutex<BTreeMap<String, (String, String)>>,
}

impl SkillStore for MemSkillStore {
    fn list(&self) -> CmdResult<Vec<(String, String)>> {
        Ok(self.skills.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|(k, v)| (k.clone(), v.0.clone())).collect())
    }

    fn view(&self, name: &str) -> CmdResult<String> {
        match self.skills.lock().unwrap_or_else(|p| p.into_inner()).get(name) {
            Some((d, b)) => Ok(format!("---\nname: {name}\ndescription: {d}\n---\n{b}")),
            None => Err(err(ErrorCode::ENotFound, format!("skill '{name}' not found"))),
        }
    }

    fn save(&self, name: &str, description: &str, body: &str) -> CmdResult<String> {
        self.skills.lock().unwrap_or_else(|p| p.into_inner()).insert(name.to_string(), (description.to_string(), body.to_string()));
        Ok(format!("skills/{name}/SKILL.md"))
    }
}
