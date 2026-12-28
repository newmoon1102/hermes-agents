//! Clean-up hints for memory, and requests the user keeps repeating. Word comparison only (no model call), so it
//! finds close wording, not equal meaning. Nothing is changed here: the user acts on a hint or dismisses it.

use super::notes::{self, Note, NoteKind};
use crate::util::sha256_hex;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Share of common words from which two texts count as saying nearly the same.
const CLOSE: f32 = 0.6;
/// A note this old that no answer named is worth a look.
pub const UNUSED_DAYS: i64 = 60;
/// Chats with a close first message before a request counts as repeated, and how far back they are looked for.
pub const REPEATS: usize = 3;
pub const REPEAT_DAYS: i64 = 30;
/// Hints shown at once.
const MAX_HINTS: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Hint {
    /// `old` says nearly the same as `keep`.
    Duplicate { key: String, keep: Note, old: Note },
    /// The note's folder is not a workspace folder any more.
    Orphan { key: String, note: Note },
    Unused { key: String, note: Note },
    /// The same request opened several chats.
    Repeat { key: String, prompt: String, count: u32 },
}

impl Hint {
    pub fn key(&self) -> &str {
        match self {
            Hint::Duplicate { key, .. } | Hint::Orphan { key, .. } | Hint::Unused { key, .. } | Hint::Repeat { key, .. } => key,
        }
    }
}

fn words(text: &str) -> BTreeSet<String> {
    crate::fold::plain(text).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

fn close(a: &BTreeSet<String>, b: &BTreeSet<String>) -> bool {
    if a.len() < 3 || b.len() < 3 {
        return a == b && !a.is_empty();
    }
    let common = a.intersection(b).count() as f32;
    common / (a.len() + b.len()) as f32 * 2.0 >= CLOSE + 0.15 && common / a.union(b).count() as f32 >= CLOSE
}

fn key_of(parts: &[&str]) -> String {
    sha256_hex(parts.join("\n").as_bytes())[..16].to_string()
}

/// Hints about the notes in use. `today` is `YYYY-MM-DD`.
pub fn note_hints(all: &[Note], folders: &[String], usage: &BTreeMap<String, u32>, today: &str) -> Vec<Hint> {
    let mut out = Vec::new();
    let mut taken = BTreeSet::new();
    let sets: Vec<BTreeSet<String>> = all.iter().map(|n| words(&n.text)).collect();
    for i in 0..all.len() {
        for j in i + 1..all.len() {
            let same_scope = match (&all[i].scope, &all[j].scope) {
                (None, None) => true,
                (Some(a), Some(b)) => notes::same_folder(a, b),
                _ => false,
            };
            if taken.contains(&i) || taken.contains(&j) || !same_scope || !close(&sets[i], &sets[j]) {
                continue;
            }
            // Keep the newer one (undated counts as older; a tie keeps the later entry).
            let (keep, old) = if all[i].added > all[j].added { (i, j) } else { (j, i) };
            taken.insert(old);
            let key = key_of(&["dup", &all[keep].reference, &all[old].reference]);
            out.push(Hint::Duplicate { key, keep: all[keep].clone(), old: all[old].clone() });
        }
    }
    let now = chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d").ok();
    for (i, n) in all.iter().enumerate() {
        if taken.contains(&i) {
            continue;
        }
        if n.scope.as_deref().is_some_and(|s| !folders.iter().any(|f| notes::same_folder(f, s))) {
            out.push(Hint::Orphan { key: key_of(&["orphan", &n.reference]), note: n.clone() });
            continue;
        }
        let age = n.added.as_deref().and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).zip(now).map(|(a, t)| (t - a).num_days());
        // Preferences apply without being named, so silence about them means nothing.
        if n.kind != NoteKind::Preference && age.is_some_and(|d| d > UNUSED_DAYS) && !usage.contains_key(&n.reference) {
            out.push(Hint::Unused { key: key_of(&["unused", &n.reference]), note: n.clone() });
        }
    }
    out
}

/// Requests that opened `REPEATS` or more chats. `openings` are the first messages, newest first; `scheduled` are
/// the prompts of schedules that exist, which are not suggested again.
pub fn repeat_hints(openings: &[String], scheduled: &[String]) -> Vec<Hint> {
    let mut groups: Vec<(BTreeSet<String>, String, u32)> = Vec::new();
    for text in openings {
        let t = text.trim();
        if t.chars().count() < 15 || t.chars().count() > 2000 || t.starts_with('/') || notes::looks_secret(t) {
            continue;
        }
        let set = words(t);
        match groups.iter_mut().find(|g| close(&g.0, &set)) {
            Some(g) => g.2 += 1,
            None => groups.push((set, t.to_string(), 1)),
        }
    }
    let done: Vec<BTreeSet<String>> = scheduled.iter().map(|s| words(s)).collect();
    groups
        .into_iter()
        .filter(|g| g.2 as usize >= REPEATS && !done.iter().any(|d| close(d, &g.0)))
        // The key follows the words, so a dismissed request stays dismissed when a newer chat words it a bit differently.
        .map(|(set, prompt, count)| Hint::Repeat { key: key_of(&["repeat", &set.into_iter().collect::<Vec<_>>().join(" ")]), prompt, count })
        .collect()
}

/// Leave out the dismissed ones and keep the list short.
pub fn visible(hints: Vec<Hint>, dismissed: &[String]) -> Vec<Hint> {
    hints.into_iter().filter(|h| !dismissed.iter().any(|d| d == h.key())).take(MAX_HINTS).collect()
}
