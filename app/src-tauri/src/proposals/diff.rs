//! Unified diff hunks (3 lines of context) via `similar`.

use crate::model::{DiffHunk, DiffLine, DiffOp};
use similar::{ChangeTag, TextDiff};

pub fn hunks(old: &str, new: &str) -> Vec<DiffHunk> {
    let diff = TextDiff::from_lines(old, new);
    let mut out = Vec::new();
    for group in diff.grouped_ops(3) {
        if group.is_empty() {
            continue;
        }
        let header = similar::udiff::UnifiedHunkHeader::new(&group).to_string();
        let mut lines = Vec::new();
        for op in &group {
            for ch in diff.iter_changes(op) {
                let op = match ch.tag() {
                    ChangeTag::Equal => DiffOp::Context,
                    ChangeTag::Insert => DiffOp::Add,
                    ChangeTag::Delete => DiffOp::Remove,
                };
                let text = ch.value().trim_end_matches('\n').trim_end_matches('\r').to_string();
                lines.push(DiffLine {
                    op,
                    old_line: ch.old_index().map(|i| i as u32 + 1),
                    new_line: ch.new_index().map(|i| i as u32 + 1),
                    text,
                });
            }
        }
        out.push(DiffHunk { header, lines });
    }
    out
}
