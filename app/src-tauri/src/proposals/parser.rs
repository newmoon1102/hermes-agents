//! Proposal parser for learning-reviewer P-blocks and skill-curator A-blocks (T2 §5.1-5.3).
//! Linear single pass per line, no regex. Unparseable blocks are kept with issues, never dropped.

use crate::error::{err, CmdResult};
use crate::model::*;
use std::collections::HashSet;

pub struct ParseOutput {
    pub format: ProposalFormat,
    pub title: String,
    pub blocks: Vec<ProposalBlock>,
    pub issues: Vec<ParseIssue>,
}

/// Decode file bytes: strip a UTF-8 BOM; invalid UTF-8 is `E_PARSE`.
pub fn decode(bytes: &[u8]) -> CmdResult<String> {
    let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8(b.to_vec()).map_err(|e| err(ErrorCode::EParse, "file is not valid UTF-8").with_detail(e.to_string()))
}

fn issue(line: usize, block_id: Option<&str>, severity: Severity, code: &str, message: impl Into<String>) -> ParseIssue {
    ParseIssue { line: line as u32, block_id: block_id.map(|s| s.to_string()), severity, code: code.to_string(), message: message.into() }
}

/// `<` followed by an ASCII lowercase letter and a later `>` on the same line.
pub fn has_placeholder(s: &str) -> bool {
    for line in s.lines() {
        let b = line.as_bytes();
        for (i, c) in b.iter().enumerate() {
            if *c == b'<' && i + 1 < b.len() && b[i + 1].is_ascii_lowercase() && b[i + 1..].contains(&b'>') {
                return true;
            }
        }
    }
    false
}

/// Separator occurrences: (byte start, byte len, canonical em dash?).
fn find_seps(s: &str) -> Vec<(usize, usize, bool)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if !s.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let rest = &s[i..];
        if rest.starts_with(" \u{2014} ") {
            out.push((i, " \u{2014} ".len(), true));
            i += " \u{2014} ".len();
        } else if rest.starts_with(" \u{2013} ") {
            out.push((i, " \u{2013} ".len(), false));
            i += " \u{2013} ".len();
        } else if rest.starts_with(" -- ") {
            out.push((i, 4, false));
            i += 4;
        } else {
            i += 1;
        }
    }
    out
}

/// Strip exactly one surrounding pair of backticks, straight double quotes or curly quotes.
pub fn strip_one_pair(s: &str) -> String {
    let t = s.trim();
    for (o, c) in [("`", "`"), ("\"", "\""), ("\u{201C}", "\u{201D}")] {
        if t.len() >= o.len() + c.len() && t.starts_with(o) && t.ends_with(c) {
            return t[o.len()..t.len() - c.len()].to_string();
        }
    }
    t.to_string()
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len()).map(|p| p.eq_ignore_ascii_case(prefix)).unwrap_or(false)
}

#[derive(Debug, Clone)]
struct RawField {
    label: String,
    note: Option<String>,
    inline: String,
    cont: Vec<String>,
    fenced: Option<String>,
    line: usize,
}

impl RawField {
    fn value(&self) -> String {
        if let Some(f) = &self.fenced {
            return f.clone();
        }
        match (self.inline.is_empty(), self.cont.is_empty()) {
            (_, true) => self.inline.clone(),
            (true, false) => self.cont.join("\n"),
            (false, false) => format!("{}\n{}", self.inline, self.cont.join("\n")),
        }
    }
}

struct Heading {
    block_id: String,
    letter: char,
    kind: Option<ProposalKind>,
    kind_raw: String,
    qualifier: Option<String>,
    target: Option<String>,
    issues: Vec<ParseIssue>,
}

fn parse_heading(text: &str, line: usize) -> Heading {
    let mut h = Heading { block_id: format!("L{line}"), letter: '?', kind: None, kind_raw: String::new(), qualifier: None, target: None, issues: Vec::new() };
    let mut chars = text.char_indices();
    let letter = match chars.next() {
        Some((_, c)) if c == 'P' || c == 'A' => c,
        _ => {
            h.issues.push(issue(line, None, Severity::Error, "E_HEADING", "heading is neither '### P<n> — target — kind' nor '### A<n> — kind'"));
            return h;
        }
    };
    let digits_end = text[1..].find(|c: char| !c.is_ascii_digit()).map(|i| i + 1).unwrap_or(text.len());
    if digits_end == 1 {
        h.issues.push(issue(line, None, Severity::Error, "E_HEADING", "block id has no number"));
        return h;
    }
    h.block_id = text[..digits_end].to_string();
    h.letter = letter;
    let id = h.block_id.clone();
    let rest = &text[digits_end..];
    let seps = find_seps(rest);
    let first = match seps.first() {
        Some(s) if s.0 == 0 => *s,
        _ => {
            h.issues.push(issue(line, Some(&id), Severity::Error, "E_HEADING", "missing ' — ' separator after the block id"));
            return h;
        }
    };
    let after = &rest[first.1..];
    let mut used_noncanonical = !first.2;
    if letter == 'P' {
        let seps2 = find_seps(after);
        let Some(last) = seps2.last().copied() else {
            h.issues.push(issue(line, Some(&id), Severity::Error, "E_HEADING", "P heading needs '— target — kind'"));
            return h;
        };
        used_noncanonical |= !last.2;
        let target_raw = after[..last.0].trim();
        let kind_raw = after[last.0 + last.1..].trim();
        h.target = Some(strip_backticks_once(target_raw));
        h.kind_raw = kind_raw.to_string();
        if has_placeholder(target_raw) {
            h.issues.push(issue(line, Some(&id), Severity::Error, "E_PLACEHOLDER", "target contains a template placeholder"));
        }
        if target_raw.is_empty() {
            h.issues.push(issue(line, Some(&id), Severity::Error, "E_HEADING", "empty target"));
        }
        h.kind = match kind_raw.to_lowercase().as_str() {
            "patch" => Some(ProposalKind::Patch),
            "reference" => Some(ProposalKind::Reference),
            "new skill" => Some(ProposalKind::NewSkill),
            "memory" => Some(ProposalKind::Memory),
            _ => None,
        };
        if h.kind.is_none() {
            h.issues.push(issue(line, Some(&id), Severity::Error, "E_KIND", format!("unknown kind '{kind_raw}' (expected patch | reference | new skill | memory)")));
            if has_placeholder(kind_raw) {
                h.issues.push(issue(line, Some(&id), Severity::Error, "E_PLACEHOLDER", "kind contains a template placeholder"));
            }
        }
    } else {
        let text_after = after.trim();
        let kinds = [
            ("fix description", ProposalKind::FixDescription),
            ("fix agent", ProposalKind::FixAgent),
            ("merge", ProposalKind::Merge),
            ("split", ProposalKind::Split),
        ];
        for (k, kind) in kinds {
            if starts_with_ci(text_after, k) {
                let next = text_after[k.len()..].chars().next();
                if next.map(|c| !c.is_alphanumeric()).unwrap_or(true) {
                    h.kind = Some(kind);
                    h.kind_raw = text_after[..k.len()].to_string();
                    let q = text_after[k.len()..].trim();
                    h.qualifier = if q.is_empty() { None } else { Some(q.to_string()) };
                    break;
                }
            }
        }
        if h.kind.is_none() {
            h.kind_raw = text_after.to_string();
            h.issues.push(issue(line, Some(&id), Severity::Error, "E_KIND", format!("unknown kind '{text_after}' (expected merge | fix description | split | fix agent)")));
        }
        if has_placeholder(text_after) {
            h.issues.push(issue(line, Some(&id), Severity::Error, "E_PLACEHOLDER", "heading contains a template placeholder"));
        }
    }
    if used_noncanonical {
        h.issues.push(issue(line, Some(&id), Severity::Warning, "W_SEP", "separator should be ' — ' (em dash)"));
    }
    h
}

fn strip_backticks_once(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('`') && t.ends_with('`') {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn split_label(label_full: &str) -> (String, Option<String>) {
    let t = label_full.trim();
    if t.ends_with(')') {
        if let Some(i) = t.rfind(" (") {
            return (t[..i].trim().to_string(), Some(t[i + 2..t.len() - 1].to_string()));
        }
    }
    (t.to_string(), None)
}

/// Parse a field line `- Label (note): value`. None if it is not a field.
fn parse_field_line(l: &str, line: usize) -> Option<RawField> {
    let s = l.strip_prefix("- ")?;
    let i = s.find(':')?;
    let label_full = &s[..i];
    let n = label_full.trim().chars().count();
    if n == 0 || n > 60 {
        return None;
    }
    let (label, note) = split_label(label_full);
    Some(RawField { label, note, inline: s[i + 1..].trim().to_string(), cont: Vec::new(), fenced: None, line })
}

fn leading_spaces(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn strip_indent(l: &str, n: usize) -> String {
    let k = leading_spaces(l).min(n);
    l[k..].to_string()
}

/// Parse a whole document. Only an unknown format fails the whole document.
pub fn parse(text: &str, doc_id: &str) -> CmdResult<ParseOutput> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    // Fence state: a line whose trimmed start is ``` toggles; delimiters count as fenced.
    let mut fenced = vec![false; lines.len()];
    let mut open = false;
    for (i, l) in lines.iter().enumerate() {
        if l.trim_start().starts_with("```") {
            fenced[i] = true;
            open = !open;
        } else {
            fenced[i] = open;
        }
    }
    let is_sep_title = |rest: &str| {
        let r = rest.trim_start();
        r.starts_with('\u{2014}') || r.starts_with('\u{2013}') || r.starts_with("--")
    };
    let h1 = (0..lines.len()).find(|&i| !fenced[i] && lines[i].starts_with("# "));
    let mut format = None;
    let mut title = String::new();
    if let Some(i) = h1 {
        let l = lines[i];
        title = l[2..].trim().to_string();
        if let Some(r) = l.strip_prefix("# Learning review") {
            if is_sep_title(r) {
                format = Some(ProposalFormat::LearningReviewer);
            }
        }
        if let Some(r) = l.strip_prefix("# Skill library audit") {
            if is_sep_title(r) {
                format = Some(ProposalFormat::SkillCurator);
            }
        }
    }
    let find_section = |name: &str| (0..lines.len()).find(|&i| !fenced[i] && lines[i].trim_end().eq_ignore_ascii_case(name));
    let learn_sec = find_section("## Proposals");
    let cur_sec = find_section("## Actions (ranked)");
    if format.is_none() {
        format = match (learn_sec, cur_sec) {
            (Some(_), _) => Some(ProposalFormat::LearningReviewer),
            (None, Some(_)) => Some(ProposalFormat::SkillCurator),
            _ => None,
        };
    }
    let Some(format) = format else {
        return Err(err(ErrorCode::EParse, "unknown proposal format"));
    };
    if title.is_empty() {
        title = "(untitled)".to_string();
    }
    let mut issues = Vec::new();
    let mut blocks = Vec::new();
    let sec = match format {
        ProposalFormat::LearningReviewer => learn_sec,
        ProposalFormat::SkillCurator => cur_sec,
    };
    let Some(sec) = sec else {
        let name = if format == ProposalFormat::LearningReviewer { "## Proposals" } else { "## Actions (ranked)" };
        issues.push(issue(h1.map(|i| i + 1).unwrap_or(1), None, Severity::Warning, "W_NO_SECTION", format!("section '{name}' not found; no blocks parsed")));
        return Ok(ParseOutput { format, title, blocks, issues });
    };
    let sec_end = (sec + 1..lines.len())
        .find(|&i| !fenced[i] && (lines[i].starts_with("## ") || lines[i].starts_with("# ")))
        .unwrap_or(lines.len());
    let heads: Vec<usize> = (sec + 1..sec_end).filter(|&i| !fenced[i] && lines[i].starts_with("### ")).collect();
    let first_head = heads.first().copied().unwrap_or(sec_end);
    for i in sec + 1..first_head {
        if !lines[i].trim().is_empty() {
            issues.push(issue(i + 1, None, Severity::Warning, "W_STRAY_TEXT", "text outside any block"));
        }
    }
    let mut seen: HashSet<String> = HashSet::new();
    for (bi, &h) in heads.iter().enumerate() {
        let end = heads.get(bi + 1).copied().unwrap_or(sec_end);
        blocks.push(parse_block(&lines, h, end, format, doc_id, &mut seen));
    }
    Ok(ParseOutput { format, title, blocks, issues })
}

fn parse_block(lines: &[&str], h: usize, end: usize, format: ProposalFormat, doc_id: &str, seen: &mut HashSet<String>) -> ProposalBlock {
    let line_no = h + 1;
    let head = parse_heading(lines[h]["### ".len()..].trim_end(), line_no);
    let id = head.block_id.clone();
    let mut issues = head.issues;
    let expected_letter = if format == ProposalFormat::LearningReviewer { 'P' } else { 'A' };
    if head.letter != '?' && head.letter != expected_letter {
        issues.push(issue(line_no, Some(&id), Severity::Error, "E_HEADING", format!("'{}' blocks are not valid in this document format", head.letter)));
    }
    if !seen.insert(id.clone()) {
        issues.push(issue(line_no, Some(&id), Severity::Error, "E_DUP_ID", format!("block id {id} appears more than once")));
    }
    // Fields.
    let mut fields: Vec<RawField> = Vec::new();
    let mut j = h + 1;
    while j < end {
        let l = lines[j];
        if l.trim().is_empty() {
            j += 1;
            continue;
        }
        if l.starts_with("- ") {
            match parse_field_line(l, j + 1) {
                Some(mut f) => {
                    // Fenced value on the following line(s).
                    if f.inline.is_empty() {
                        let k = j + 1;
                        if k < end && lines[k].trim_start().starts_with("```") {
                            let indent = leading_spaces(lines[k]);
                            let mut content = Vec::new();
                            let mut m = k + 1;
                            let mut closed = false;
                            while m < end {
                                if lines[m].trim_start().starts_with("```") {
                                    closed = true;
                                    break;
                                }
                                content.push(strip_indent(lines[m], indent));
                                m += 1;
                            }
                            if !closed {
                                issues.push(issue(k + 1, Some(&id), Severity::Error, "E_FENCE_UNCLOSED", "code fence is not closed inside the block"));
                            }
                            f.fenced = Some(content.join("\n"));
                            fields.push(f);
                            j = m + 1;
                            continue;
                        }
                    }
                    fields.push(f);
                }
                None => issues.push(issue(j + 1, Some(&id), Severity::Warning, "W_STRAY_TEXT", "bullet is not a 'Label: value' field")),
            }
            j += 1;
            continue;
        }
        if l.starts_with("  ") || l.starts_with('\t') {
            match fields.last_mut() {
                Some(f) => f.cont.push(if l.starts_with('\t') { l[1..].to_string() } else { strip_indent(l, 2) }),
                None => issues.push(issue(j + 1, Some(&id), Severity::Warning, "W_STRAY_TEXT", "indented text before any field")),
            }
            j += 1;
            continue;
        }
        issues.push(issue(j + 1, Some(&id), Severity::Warning, "W_STRAY_TEXT", "text that is not part of a field"));
        j += 1;
    }
    let last_nonblank = (h..end).rev().find(|&i| !lines[i].trim().is_empty()).unwrap_or(h);
    let raw = lines[h..=last_nonblank].join("\n");

    // Placeholders in field values.
    for f in &fields {
        if has_placeholder(&f.value()) {
            issues.push(issue(f.line, Some(&id), Severity::Error, "E_PLACEHOLDER", format!("field '{}' contains a template placeholder", f.label)));
        }
    }

    let count = |name: &str| fields.iter().filter(|f| f.label.eq_ignore_ascii_case(name)).count();
    let get = |name: &str| fields.iter().find(|f| f.label.eq_ignore_ascii_case(name));
    let (required, expected): (&[&str], &[&str]) = if format == ProposalFormat::LearningReviewer {
        (&["Signal", "Evidence", "Old", "New"], &[])
    } else {
        (&["Members", "Why", "Proposed result"], &["Knowledge at risk"])
    };
    for r in required {
        match count(r) {
            0 => issues.push(issue(line_no, Some(&id), Severity::Error, "E_MISSING_FIELD", format!("required field '{r}' is missing"))),
            1 => {}
            _ => issues.push(issue(line_no, Some(&id), Severity::Error, "E_DUP_FIELD", format!("field '{r}' appears more than once"))),
        }
    }
    for e in expected {
        if count(e) == 0 {
            issues.push(issue(line_no, Some(&id), Severity::Warning, "W_MISSING_FIELD", format!("expected field '{e}' is missing")));
        }
    }
    for f in &fields {
        let known = required.iter().chain(expected.iter()).any(|r| f.label.eq_ignore_ascii_case(r));
        if !known {
            issues.push(issue(f.line, Some(&id), Severity::Warning, "W_EXTRA_FIELD", format!("extra field '{}' kept", f.label)));
        }
    }

    let mut old = None;
    let mut new_text = None;
    let mut signal = None;
    let mut evidence = None;
    if format == ProposalFormat::LearningReviewer {
        signal = get("Signal").map(|f| f.value());
        evidence = get("Evidence").map(|f| f.value());
        if let Some(f) = get("Old") {
            match old_spec(f) {
                Ok(o) => old = Some(o),
                Err((code, msg)) => issues.push(issue(f.line, Some(&id), Severity::Error, code, msg)),
            }
        }
        if let Some(f) = get("New") {
            if f.fenced.is_some() {
                new_text = f.fenced.clone();
            } else if !f.cont.is_empty() {
                issues.push(issue(f.line, Some(&id), Severity::Error, "E_OLD_MULTILINE", "multi-line New must use a fenced code block"));
            } else {
                new_text = Some(strip_one_pair(&f.inline));
            }
        }
    }

    let out_fields: Vec<ProposalField> = fields
        .iter()
        .map(|f| ProposalField { label: f.label.clone(), label_note: f.note.clone(), value: f.value(), line: f.line as u32 })
        .collect();
    let has_error = issues.iter().any(|i| i.severity == Severity::Error);
    let applicable = !has_error && format == ProposalFormat::LearningReviewer && head.letter == 'P' && head.kind.is_some();
    ProposalBlock {
        block_ref: format!("{doc_id}#{id}"),
        block_id: id,
        format,
        kind: head.kind,
        kind_raw: head.kind_raw,
        qualifier: head.qualifier,
        target: head.target,
        signal,
        evidence,
        old,
        new_text,
        fields: out_fields,
        start_line: line_no as u32,
        end_line: (last_nonblank + 1) as u32,
        raw,
        applicable,
        status: if has_error { BlockStatus::Invalid } else { BlockStatus::Pending },
        issues,
    }
}

fn old_spec(f: &RawField) -> Result<OldSpec, (&'static str, String)> {
    if let Some(t) = &f.fenced {
        return Ok(OldSpec::Exact { text: t.clone() });
    }
    if !f.cont.is_empty() {
        return Err(("E_OLD_MULTILINE", "multi-line Old must use a fenced code block".to_string()));
    }
    let v = f.inline.trim();
    let prefix = "new section after ";
    if starts_with_ci(v, prefix) {
        let heading = strip_one_pair(v[prefix.len()..].trim());
        let heading = heading.trim_matches('\'').to_string();
        if heading.is_empty() {
            return Err(("E_MISSING_FIELD", "'new section after' needs a heading".to_string()));
        }
        return Ok(OldSpec::SectionAfter { heading });
    }
    let unq = strip_one_pair(v);
    let lower = unq.to_lowercase();
    if lower == "new entry" {
        return Ok(OldSpec::NewEntry);
    }
    if lower == "new file" || lower == "none" {
        return Ok(OldSpec::NewFile);
    }
    if unq.is_empty() {
        return Err(("E_MISSING_FIELD", "Old is empty".to_string()));
    }
    Ok(OldSpec::Exact { text: unq })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn learning(body: &str) -> String {
        format!("# Learning review — test\n## Summary\nx\n## Proposals\n{body}\n## Dropped candidates\n")
    }

    #[test]
    fn sep_en_dash_warns() {
        let doc = learning("### P1 \u{2013} `a.md` \u{2013} patch\n- Signal: 1\n- Evidence: x:1\n- Old: `a`\n- New: `b`\n");
        let out = parse(&doc, "d").unwrap();
        let b = &out.blocks[0];
        assert!(b.issues.iter().any(|i| i.code == "W_SEP"));
        assert_eq!(b.status, BlockStatus::Pending);
        assert!(b.applicable);
    }

    #[test]
    fn dup_id_invalid() {
        let blk = "### P1 — `a.md` — patch\n- Signal: 1\n- Evidence: x:1\n- Old: `a`\n- New: `b`\n";
        let out = parse(&learning(&format!("{blk}{blk}")), "d").unwrap();
        assert_eq!(out.blocks.len(), 2);
        assert_eq!(out.blocks[0].status, BlockStatus::Pending);
        assert_eq!(out.blocks[1].status, BlockStatus::Invalid);
        assert!(out.blocks[1].issues.iter().any(|i| i.code == "E_DUP_ID"));
    }

    #[test]
    fn missing_field_invalid() {
        let out = parse(&learning("### P1 — `a.md` — patch\n- Signal: 1\n- Old: `a`\n- New: `b`\n"), "d").unwrap();
        assert!(out.blocks[0].issues.iter().any(|i| i.code == "E_MISSING_FIELD"));
        assert!(!out.blocks[0].applicable);
    }

    #[test]
    fn fenced_old_verbatim() {
        let body = "### P1 — `a.md` — patch\n- Signal: 1\n- Evidence: x:1\n- Old:\n  ```md\n  line one\n    indented\n  ### not a heading\n  ```\n- New: `b`\n";
        let out = parse(&learning(body), "d").unwrap();
        let b = &out.blocks[0];
        assert_eq!(b.old, Some(OldSpec::Exact { text: "line one\n  indented\n### not a heading".into() }));
        assert_eq!(out.blocks.len(), 1);
        assert!(b.applicable, "{:?}", b.issues);
    }

    #[test]
    fn backtick_strip_one_pair() {
        assert_eq!(strip_one_pair("``x``"), "`x`");
        assert_eq!(strip_one_pair("\"q\""), "q");
        assert_eq!(strip_one_pair("\u{201C}q\u{201D}"), "q");
        let out = parse(&learning("### P1 — ``a.md`` — patch\n- Signal: 1\n- Evidence: x:1\n- Old: `a`\n- New: `b`\n"), "d").unwrap();
        assert_eq!(out.blocks[0].target.as_deref(), Some("`a.md`"));
    }

    #[test]
    fn crlf_input_line_numbers() {
        let doc = learning("### P1 — `a.md` — patch\n- Signal: 1\n- Evidence: x:1\n- Old: `a`\n- New: `b`\n").replace('\n', "\r\n");
        let out = parse(&doc, "d").unwrap();
        let b = &out.blocks[0];
        assert_eq!(b.start_line, 5);
        assert_eq!(b.fields[2].line, 8);
        assert_eq!(b.old, Some(OldSpec::Exact { text: "a".into() }));
    }

    #[test]
    fn fence_content_ignored() {
        let doc = "# Learning review — t\n```\n## Proposals\n### P1 — a — patch\n```\n";
        let out = parse(doc, "d").unwrap();
        assert!(out.blocks.is_empty());
        assert!(out.issues.iter().any(|i| i.code == "W_NO_SECTION"));
    }

    #[test]
    fn label_note_split() {
        let f = parse_field_line("- Proposed result (EN, ~560 ký tự):", 1).unwrap();
        assert_eq!(f.label, "Proposed result");
        assert_eq!(f.note.as_deref(), Some("EN, ~560 ký tự"));
    }
}
