//! Loose JSON -> typed summaries. Payload shapes are UNVERIFIED (T1 §5 Q4), so several key aliases
//! are tried and the original object is kept in `raw`.

use crate::model::*;
use serde_json::Value;

fn str_of(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        match v.get(*k) {
            Some(Value::String(s)) => return Some(s.clone()),
            Some(Value::Number(n)) => return Some(n.to_string()),
            _ => {}
        }
    }
    None
}

fn u64_of(v: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| v.get(*k).and_then(|x| x.as_u64()))
}

fn bool_of(v: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|k| v.get(*k).and_then(|x| x.as_bool()))
}

/// The list inside a payload: the payload itself if it is an array, else the first array under a
/// known key.
pub fn list_of<'a>(v: &'a Value, keys: &[&str]) -> Vec<&'a Value> {
    if let Some(a) = v.as_array() {
        return a.iter().collect();
    }
    for k in keys {
        if let Some(a) = v.get(*k).and_then(|x| x.as_array()) {
            return a.iter().collect();
        }
    }
    Vec::new()
}

pub fn sessions(v: &Value) -> Vec<SessionSummary> {
    list_of(v, &["items", "sessions", "data", "results"])
        .into_iter()
        .filter_map(|s| {
            let id = str_of(s, &["id", "session_id", "sessionId"])?;
            Some(SessionSummary {
                id,
                title: str_of(s, &["title", "name"]),
                updated_at: str_of(s, &["updated_at", "updatedAt", "last_active"]),
                message_count: u64_of(s, &["message_count", "messageCount", "messages"]),
                source: str_of(s, &["source", "platform"]),
                raw: s.clone(),
            })
        })
        .collect()
}

fn content_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()).map(|s| s.to_string()).or_else(|| p.as_str().map(|s| s.to_string())))
            .collect::<Vec<_>>()
            .join(""),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn messages(v: &Value) -> Vec<SessionMessage> {
    list_of(v, &["items", "messages", "data", "results"])
        .into_iter()
        .map(|m| SessionMessage {
            role: str_of(m, &["role", "author"]).unwrap_or_else(|| "unknown".into()),
            content: m.get("content").map(content_text).unwrap_or_default(),
            created_at: str_of(m, &["created_at", "createdAt", "timestamp", "ts"]),
            raw: m.clone(),
        })
        .collect()
}

pub fn jobs(v: &Value) -> Vec<CronJob> {
    let list = list_of(v, &["jobs", "items", "data", "results"]);
    let list: Vec<Value> = if list.is_empty() {
        // Some stores keep jobs as an object keyed by id.
        match v.get("jobs").and_then(|j| j.as_object()).or_else(|| v.as_object()) {
            Some(map) => map
                .iter()
                .filter(|(_, j)| j.is_object())
                .map(|(k, j)| {
                    let mut j = j.clone();
                    if j.get("id").is_none() {
                        j["id"] = Value::String(k.clone());
                    }
                    j
                })
                .collect(),
            None => Vec::new(),
        }
    } else {
        list.into_iter().cloned().collect()
    };
    list.into_iter()
        .filter_map(|j| {
            let id = str_of(&j, &["id", "job_id", "jobId", "name"])?;
            Some(CronJob {
                id,
                name: str_of(&j, &["name", "title"]),
                schedule: str_of(&j, &["schedule", "cron", "expression"]),
                enabled: bool_of(&j, &["enabled", "active"]),
                last_run_at: str_of(&j, &["last_run_at", "lastRunAt", "last_run"]),
                next_run_at: str_of(&j, &["next_run_at", "nextRunAt", "next_run"]),
                raw: j.clone(),
            })
        })
        .collect()
}

/// (name, enabled) pairs from a skills payload.
pub fn skill_names(v: &Value) -> Vec<(String, Option<bool>)> {
    list_of(v, &["skills", "items", "data", "results"])
        .into_iter()
        .filter_map(|s| match s {
            Value::String(n) => Some((n.clone(), None)),
            o => str_of(o, &["name", "id"]).map(|n| (n, bool_of(o, &["enabled", "active"]))),
        })
        .collect()
}
