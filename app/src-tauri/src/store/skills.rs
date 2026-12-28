//! `skills/<name>/SKILL.md`: frontmatter `name`, `description`, then the body.

use super::{read_text_opt, write_file};
use crate::agent::tools::neutralize_for_display;
use crate::agent::{valid_skill_name, SkillStore};
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::util::{mtime_rfc3339, Clock};
use super::skill_import::{validate_rel_path, validate_view_path, Package};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const BODY_MAX_BYTES: usize = 64 * 1024;
pub const DESCRIPTION_MAX: usize = 1024;
/// `skill_view` with `file`: largest supporting file returned.
pub const VIEW_FILE_MAX_BYTES: u64 = 200 * 1024;
/// How many supporting files `skill_view` names in its trailing line.
pub const SUPPORT_LIST_MAX: usize = 50;
/// `skill_view` without `file`: longest SKILL.md text returned (the agent cuts tool results at 210000 characters).
pub const VIEW_TEXT_MAX_CHARS: usize = 150_000;
const SUPPORT_SCAN_MAX: usize = 2000;
const SUPPORT_DEPTH_MAX: usize = 8;

pub struct FileSkillStore {
    dir: PathBuf,
    clock: Clock,
    lock: Mutex<()>,
}

pub fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// First non-empty body line without heading/list/quote markers, whitespace collapsed.
pub fn first_body_line(body: &str) -> Option<String> {
    body.lines()
        .map(|l| l.trim().trim_start_matches(['#', '>', '-', '*', ' ']).trim())
        .find(|l| !l.is_empty())
        .map(collapse_ws)
}

/// Top-level `name` and `description` of a SKILL.md frontmatter, as found (not yet collapsed or clipped).
/// `None` = the key is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frontmatter {
    pub name: Option<String>,
    pub description: Option<String>,
    /// The frontmatter is longer than `FRONTMATTER_MAX_BYTES`; it was not read.
    pub oversized: bool,
}

fn is_blank(l: &str) -> bool {
    l.trim().is_empty()
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

/// Block scalar (`|` literal or `>` folded, optional `-`/`+` chomping and indentation digit).
fn block_scalar(header: &str, cont: &[&str]) -> String {
    let folded = header.starts_with('>');
    let mut chomp = '\0';
    let mut explicit: Option<usize> = None;
    for c in header[1..].chars() {
        match c {
            '-' | '+' => chomp = c,
            '1'..='9' => explicit = Some(c as usize - '0' as usize),
            _ => break,
        }
    }
    let indent = explicit.or_else(|| cont.iter().find(|l| !is_blank(l)).map(|l| indent_of(l))).unwrap_or(0);
    // Lines indented less than the block end it.
    let mut lines: Vec<&str> = Vec::new();
    for l in cont {
        if is_blank(l) || indent_of(l) >= indent {
            lines.push(if l.len() >= indent && is_blank(l) { "" } else { &l[indent.min(l.len())..] });
        } else {
            break;
        }
    }
    let mut text = String::new();
    if folded {
        let mut prev_text = false;
        let mut pending_breaks = 0usize;
        for l in &lines {
            if l.is_empty() {
                pending_breaks += 1;
                continue;
            }
            if !text.is_empty() {
                if pending_breaks > 0 {
                    text.push_str(&"\n".repeat(pending_breaks));
                } else if prev_text {
                    text.push(' ');
                }
            }
            pending_breaks = 0;
            text.push_str(l);
            prev_text = true;
        }
        text.push_str(&"\n".repeat(pending_breaks));
    } else {
        text = lines.join("\n");
    }
    let core = text.trim_end_matches('\n').to_string();
    match chomp {
        '-' => core,
        '+' => format!("{core}\n"),
        _ if core.is_empty() => core,
        _ => format!("{core}\n"),
    }
}

/// A block-scalar header is exactly `|` or `>` with an optional chomping (`+`/`-`) and/or indentation digit.
/// Anything else that starts with `>` or `|` (`> note`, `| pipe`) is plain text.
fn is_block_header(v: &str) -> bool {
    let mut it = v.chars();
    if !matches!(it.next(), Some('|' | '>')) {
        return false;
    }
    let (mut chomp, mut digit) = (false, false);
    for c in it {
        match c {
            '+' | '-' if !chomp => chomp = true,
            '1'..='9' if !digit => digit = true,
            _ => return false,
        }
    }
    true
}

/// `n` hex digits from the front of `it` (only consumed when all `n` are present).
fn hex_escape(it: &mut std::iter::Peekable<std::str::CharIndices<'_>>, n: usize) -> Option<char> {
    let mut probe = it.clone();
    let mut v = 0u32;
    for _ in 0..n {
        let (_, c) = probe.next()?;
        v = v.checked_mul(16)? + c.to_digit(16)?;
    }
    let ch = char::from_u32(v)?;
    *it = probe;
    Some(ch)
}

/// Quoted scalar starting at `first` (which begins with the quote), possibly continued on `cont` lines.
/// It is a quoted scalar only when the closing quote is the last thing of its line, or is followed only by a
/// ` # comment`; `None` otherwise (missing closing quote, or other text after it), and the caller then takes
/// the value as plain text.
/// Double quotes decode `\\ \" \/ \n \t \r \0 \<space> \_ \N \L \P \e \a \b \v \f \xNN \uNNNN \UNNNNNNNN` (an invalid escape stays as typed);
/// single quotes decode only `''`. One pass over the text: each line is scanned once.
fn quoted_scalar(first: &str, cont: &[&str]) -> Option<String> {
    let q = first.chars().next()?;
    let mut out = String::new();
    let mut line: &str = &first[1..];
    let mut next = 0usize;
    loop {
        let mut it = line.char_indices().peekable();
        let mut glue = true; // a space between lines, unless the line ended with `\`
        while let Some((i, c)) = it.next() {
            if q == '"' && c == '\\' {
                let Some((_, e)) = it.next() else {
                    glue = false;
                    break;
                };
                match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    '"' | '\\' | '/' | ' ' => out.push(e),
                    '_' => out.push('\u{a0}'),
                    'N' => out.push('\u{85}'),
                    'L' => out.push('\u{2028}'),
                    'P' => out.push('\u{2029}'),
                    'e' => out.push('\u{1b}'),
                    'a' => out.push('\u{7}'),
                    'b' => out.push('\u{8}'),
                    'v' => out.push('\u{b}'),
                    'f' => out.push('\u{c}'),
                    'x' | 'u' | 'U' => {
                        let n = match e {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        match hex_escape(&mut it, n) {
                            Some(ch) => out.push(ch),
                            None => {
                                out.push('\\');
                                out.push(e);
                            }
                        }
                    }
                    o => {
                        out.push('\\');
                        out.push(o);
                    }
                }
            } else if c == q {
                if q == '\'' && it.peek().map(|&(_, n)| n) == Some('\'') {
                    it.next();
                    out.push('\'');
                } else {
                    let rest = &line[i + c.len_utf8()..];
                    // nothing after the closing quote, or only a ` # comment`
                    return if rest.trim().is_empty() || is_comment_tail(rest) { Some(out) } else { None };
                }
            } else {
                out.push(c);
            }
        }
        // not closed on this line: fold the next non-blank one in
        loop {
            let l = cont.get(next)?;
            next += 1;
            if !is_blank(l) {
                line = l.trim_start();
                break;
            }
        }
        if glue {
            out.push(' ');
        }
    }
}

/// True when `s` is whitespace followed by a `#` comment (a comment needs a space before the `#`).
fn is_comment_tail(s: &str) -> bool {
    s.starts_with([' ', '\t']) && s.trim_start().starts_with('#')
}

/// Cut a ` #...` / `\t#...` comment from a plain value (only used for `name`).
fn strip_plain_comment(v: &str) -> &str {
    if v.starts_with('#') {
        return "";
    }
    let b = v.as_bytes();
    for i in 0..b.len() {
        if b[i] == b'#' && i > 0 && (b[i - 1] == b' ' || b[i - 1] == b'\t') {
            return v[..i].trim_end();
        }
    }
    v
}

/// `plain_comments`: a ` #...` comment ends a plain value (the `name` key). Plain descriptions stay verbatim.
fn scalar_value(rest: &str, cont: &[&str], plain_comments: bool) -> String {
    let rest = rest.trim();
    // a block header may be followed by a comment
    let head = rest.char_indices().find(|&(i, c)| c == '#' && i > 0 && rest[..i].ends_with([' ', '\t'])).map(|(i, _)| rest[..i].trim_end());
    // `> # text` with no indented lines after it is legacy plain text, not a block header (kept whole).
    if let Some(h) = head {
        if is_block_header(h) && cont.iter().any(|l| !l.trim().is_empty()) {
            return block_scalar(h, cont);
        }
    }
    if is_block_header(rest) {
        return block_scalar(rest, cont);
    }
    if rest.starts_with('"') || rest.starts_with('\'') {
        if let Some(v) = quoted_scalar(rest, cont) {
            return v;
        }
    }
    // Plain: verbatim to the end of the line (no comment stripping, so `#12` and `#tag` survive), possibly
    // continued on indented lines (whole-line comments are skipped).
    let mut parts: Vec<&str> = Vec::new();
    if !rest.is_empty() {
        parts.push(rest);
    }
    for l in cont {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        parts.push(t);
    }
    let v = parts.join(" ");
    if plain_comments {
        strip_plain_comment(&v).to_string()
    } else {
        v
    }
}

/// Largest frontmatter (opening `---` through closing `---`) that is read.
pub const FRONTMATTER_MAX_BYTES: usize = 64 * 1024;

/// Split SKILL.md text into frontmatter and body. BOM and CRLF are tolerated. Without a closing `---`
/// the text has no frontmatter. Only the top-level keys `name` and `description` are read; nested
/// mappings (`metadata:` ...) and every other key are skipped whole, so an indented `name:` is never taken.
/// A frontmatter over `FRONTMATTER_MAX_BYTES` is not parsed: `oversized` is set and nothing is read from it.
pub fn parse_frontmatter(text: &str) -> (Frontmatter, String) {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let mut lines = t.split('\n');
    let first = lines.next().unwrap_or("");
    if first.trim_end() != "---" {
        return (Frontmatter::default(), t);
    }
    let mut head: Vec<&str> = Vec::new();
    let mut closed = false;
    let mut consumed = first.len() + 1;
    for l in lines.by_ref() {
        consumed += l.len() + 1;
        if l.trim_end() == "---" {
            closed = true;
            break;
        }
        // keep scanning for the closing line (cheap), but stop collecting lines once over the cap
        if consumed <= FRONTMATTER_MAX_BYTES {
            head.push(l);
        }
    }
    if !closed {
        return (Frontmatter::default(), t);
    }
    if consumed > FRONTMATTER_MAX_BYTES {
        return (Frontmatter { oversized: true, ..Frontmatter::default() }, t);
    }
    let body = if consumed >= t.len() { "" } else { &t[consumed..] };
    let body = body.strip_prefix('\n').unwrap_or(body).to_string();

    let mut fm = Frontmatter::default();
    let mut i = 0usize;
    while i < head.len() {
        let l = head[i];
        i += 1;
        if l.is_empty() || l.starts_with(|c: char| c.is_whitespace() || c == '#' || c == '-') {
            continue;
        }
        let Some((key, rest)) = l.split_once(':') else { continue };
        if !(rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
            continue;
        }
        // everything indented (or blank) after the key belongs to it
        let from = i;
        while i < head.len() && (is_blank(head[i]) || head[i].starts_with([' ', '\t'])) {
            i += 1;
        }
        let key = key.trim();
        if key == "name" || key == "description" {
            let slot = if key == "name" { &mut fm.name } else { &mut fm.description };
            if slot.is_none() {
                *slot = Some(scalar_value(rest, &head[from..i], key == "name"));
            }
        }
    }
    (fm, body)
}

/// Double-quoted, single-line YAML scalar: `\\`, `\"`, `\n`, `\t` and control characters (`\xNN`) are escaped,
/// everything else is written as is. `scalar_value` reads it back to the same text.
pub fn yaml_double_quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            c if c.is_control() => o.push_str(&format!("\\x{:02X}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// (name, description, body) from SKILL.md text; the description is one line (whitespace collapsed).
/// Missing frontmatter or key -> empty string.
pub fn parse(text: &str) -> (String, String, String) {
    let (fm, body) = parse_frontmatter(text);
    (fm.name.map(|n| n.trim().to_string()).unwrap_or_default(), collapse_ws(&fm.description.unwrap_or_default()), body)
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
            let (_, description, body) = parse(&text);
            // Imported SKILL.md files are kept as uploaded, so a missing description falls back to the first text line.
            let description = if description.is_empty() { first_body_line(&body).unwrap_or_default() } else { description };
            let description: String = description.chars().take(DESCRIPTION_MAX).collect();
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
        let text = format!("---\nname: {name}\ndescription: {}\n---\n\n{body}", yaml_double_quote(&desc));
        {
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            write_file(&path, text.as_bytes(), true, &self.clock)?;
        }
        self.doc(name)
    }
}

/// Lower-cased one char for one char, so indices into the result are indices into the original.
fn fold(s: &str) -> Vec<char> {
    s.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

fn find_at(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

const SNIPPET_BEFORE: usize = 30;
const SNIPPET_AFTER: usize = 70;
pub const SEARCH_QUERY_MAX: usize = 200;

impl FileSkillStore {
    /// Skills whose name, description or body contains `query` (case-insensitive), by name. Where more than one
    /// field matches, the name wins over the description over the body. Only SKILL.md is read.
    pub fn search(&self, query: &str) -> CmdResult<Vec<crate::model::SkillHit>> {
        let q = query.trim();
        if q.chars().count() > SEARCH_QUERY_MAX {
            return Err(err(ErrorCode::ELimit, format!("search text is longer than {SEARCH_QUERY_MAX} characters")));
        }
        let needle = fold(q);
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for info in self.infos()? {
            if find_at(&fold(&info.name), &needle).is_some() {
                out.push(crate::model::SkillHit { name: info.name, field: "name".into(), snippet: None });
                continue;
            }
            let Some(text) = read_text_opt(&self.file(&info.name)?)? else { continue };
            let (_, description, body) = parse(&text);
            if find_at(&fold(&description), &needle).is_some() {
                out.push(crate::model::SkillHit { name: info.name, field: "description".into(), snippet: None });
                continue;
            }
            let chars: Vec<char> = body.chars().collect();
            if let Some(i) = find_at(&fold(&body), &needle) {
                let from = i.saturating_sub(SNIPPET_BEFORE);
                let to = (i + needle.len() + SNIPPET_AFTER).min(chars.len());
                let mid: String = chars[from..to].iter().collect();
                let mid = collapse_ws(&mid);
                let snippet = format!("{}{}{}", if from > 0 { "…" } else { "" }, mid, if to < chars.len() { "…" } else { "" });
                out.push(crate::model::SkillHit { name: info.name, field: "body".into(), snippet: Some(snippet) });
            }
        }
        Ok(out)
    }

    /// "Delete" of a skill: its folder moves to `skills-archive/<name>.<timestamp>` next to `skills/`, so it leaves the
    /// list and the agent but nothing is removed from the disk (the app never deletes files). Returns the new place.
    pub fn archive(&self, name: &str) -> CmdResult<PathBuf> {
        let src = self.skill_dir(name)?;
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        if is_symlink(&src) || !src.join("SKILL.md").is_file() {
            return Err(err(ErrorCode::ENotFound, format!("skill '{name}' not found")));
        }
        let root = self.dir.parent().unwrap_or(&self.dir).join("skills-archive");
        std::fs::create_dir_all(&root).map_err(|e| CommandError::io("create the skills archive folder", &e))?;
        let stamp = (self.clock)().format("%Y%m%dT%H%M%S").to_string();
        let mut dest = root.join(format!("{name}.{stamp}"));
        let mut n = 1;
        while dest.exists() {
            dest = root.join(format!("{name}.{stamp}-{n}"));
            n += 1;
        }
        std::fs::rename(&src, &dest).map_err(|e| CommandError::io("move the skill to the archive", &e))?;
        Ok(dest)
    }
}

/// The copies this app leaves next to a file: `<file>.bak.<stamp>` (also `.undone.` and `.rewound.`), where the
/// stamp is `YYYYMMDDThhmmss` (saves and imports) or `YYYYMMDD-hhmmss` (proposals, file tools, checkpoints), with
/// an optional `-<n>`. A packaged file that merely has `.bak.` in its name does not match.
pub fn is_app_backup(fname: &str) -> bool {
    [".bak.", ".undone.", ".rewound."].iter().any(|tag| fname.rfind(tag).is_some_and(|i| i > 0 && is_stamp(&fname[i + tag.len()..])))
}

fn is_stamp(s: &str) -> bool {
    let digits = |b: &[u8]| !b.is_empty() && b.iter().all(u8::is_ascii_digit);
    let b = s.as_bytes();
    if b.len() < 15 || !digits(&b[..8]) || !matches!(b[8], b'T' | b'-') || !digits(&b[9..15]) {
        return false;
    }
    b.len() == 15 || (b[15] == b'-' && digits(&b[16..]))
}

fn is_symlink(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

impl FileSkillStore {
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// `skills/<name>` (name validated).
    pub fn skill_dir(&self, name: &str) -> CmdResult<PathBuf> {
        valid_skill_name(name)?;
        Ok(self.dir.join(name))
    }

    /// Every target path of the package must be reachable without crossing a symlink and must not
    /// replace a folder. Returns whether the skill folder already exists.
    pub fn import_preflight(&self, pkg: &Package) -> CmdResult<bool> {
        if is_symlink(&self.dir) {
            return Err(err(ErrorCode::EPathDenied, "the skills folder is a symbolic link"));
        }
        let base = self.skill_dir(&pkg.name)?;
        let exists = match std::fs::symlink_metadata(&base) {
            Ok(m) if m.file_type().is_symlink() => return Err(err(ErrorCode::EPathDenied, format!("skills/{} is a symbolic link", pkg.name))),
            Ok(m) if !m.is_dir() => return Err(err(ErrorCode::EPathDenied, format!("skills/{} exists and is not a folder", pkg.name))),
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(CommandError::io("check skill folder", &e)),
        };
        if exists {
            for (rel, _) in &pkg.files {
                validate_rel_path(rel)?;
                let mut cur = base.clone();
                let parts: Vec<&str> = rel.split('/').collect();
                for (i, part) in parts.iter().enumerate() {
                    cur.push(part);
                    match std::fs::symlink_metadata(&cur) {
                        Ok(m) if m.file_type().is_symlink() => {
                            return Err(err(ErrorCode::EPathDenied, format!("'{rel}' would be written through a symbolic link")))
                        }
                        Ok(m) if i + 1 < parts.len() && !m.is_dir() => {
                            return Err(err(ErrorCode::EPathDenied, format!("'{rel}' needs a folder where a file already exists")))
                        }
                        Ok(m) if i + 1 == parts.len() && !m.is_file() => {
                            return Err(err(ErrorCode::EPathDenied, format!("'{rel}' would replace a folder")))
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                        Err(e) => return Err(CommandError::io("check skill path", &e)),
                    }
                }
            }
        }
        Ok(exists)
    }

    /// Write the package under `skills/<name>/`: existing files are backed up (`<file>.bak.<ts>`) then replaced
    /// atomically, files of an older version that are not in the package stay. SKILL.md goes last so a new skill
    /// only shows up in the list once everything else is in place. The caller has audited the intent.
    pub fn install_package(&self, pkg: &Package) -> CmdResult<()> {
        self.install_package_with(pkg, &mut |path, bytes, clock| write_file(path, bytes, true, clock))
    }

    /// `install_package` with the file writer replaced (tests inject a failing write). A failure names the
    /// files already written, so a half-finished overwrite is never silent.
    #[doc(hidden)]
    pub fn install_package_with(&self, pkg: &Package, writer: &mut dyn FnMut(&Path, &[u8], &Clock) -> CmdResult<()>) -> CmdResult<()> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.import_preflight(pkg)?;
        let base = self.skill_dir(&pkg.name)?;
        let (skill_md, rest): (Vec<_>, Vec<_>) = pkg.files.iter().partition(|(p, _)| p == "SKILL.md");
        let mut written: Vec<&str> = Vec::new();
        for (rel, bytes) in rest.into_iter().chain(skill_md) {
            if let Err(mut e) = writer(&base.join(rel), bytes, &self.clock) {
                let list: Vec<&str> = written.iter().copied().take(10).collect();
                let more = if written.len() > 10 { format!(", +{} more", written.len() - 10) } else { String::new() };
                let done = if written.is_empty() { "no file was written before the error".to_string() } else { format!("already written: {}{more}", list.join(", ")) };
                e.message = format!(
                    "could not write '{rel}': {}; {} of {} files written before the error ({done}); earlier versions of replaced files are kept as .bak files",
                    e.message,
                    written.len(),
                    pkg.files.len()
                );
                return Err(e);
            }
            written.push(rel.as_str());
        }
        Ok(())
    }

    /// Relative paths of every readable file in the skill except the root SKILL.md and backups, sorted.
    pub fn supporting_files(&self, name: &str) -> CmdResult<Vec<String>> {
        let base = self.skill_dir(name)?;
        let mut out = Vec::new();
        let mut stack: Vec<(PathBuf, String, usize)> = vec![(base, String::new(), 0)];
        let mut visited = 0usize;
        while let Some((dir, prefix, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                visited += 1;
                if visited > SUPPORT_SCAN_MAX {
                    break;
                }
                let Ok(ft) = e.file_type() else { continue };
                let fname = e.file_name().to_string_lossy().to_string();
                let rel = if prefix.is_empty() { fname.clone() } else { format!("{prefix}/{fname}") };
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    if depth + 1 < SUPPORT_DEPTH_MAX {
                        stack.push((e.path(), rel, depth + 1));
                    }
                } else if ft.is_file() && rel != "SKILL.md" && !is_app_backup(&fname) && validate_view_path(&rel).is_ok() {
                    out.push(rel);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// `SKILL.md` and then every supporting file, with sizes, for the skill's file tree.
    pub fn file_list(&self, name: &str) -> CmdResult<Vec<SkillFile>> {
        let base = self.skill_dir(name)?;
        if !self.file(name)?.is_file() {
            return Err(err(ErrorCode::ENotFound, format!("skill '{name}' not found")));
        }
        Ok(std::iter::once("SKILL.md".to_string())
            .chain(self.supporting_files(name)?)
            .map(|path| {
                let size_bytes = std::fs::symlink_metadata(base.join(&path)).map(|m| m.len()).unwrap_or(0);
                SkillFile { path, size_bytes }
            })
            .collect())
    }

    /// New text for a supporting file that is already there and is text (`SKILL.md` is saved by `save_doc`). The
    /// previous version is kept as a `.bak` copy; a file with CRLF line endings keeps them. Returns the file's path
    /// and the text as written.
    pub fn save_file(&self, name: &str, file: &str, content: &str) -> CmdResult<(PathBuf, String)> {
        // Only what the file tree lists: no new files, no links, no backup copies.
        if !self.supporting_files(name)?.iter().any(|f| f == file) {
            return Err(err(ErrorCode::ENotFound, format!("'{file}' is not an editable file of skill '{name}'")));
        }
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let old = self.view_file(name, file)?;
        let text = if old.contains("\r\n") { content.replace("\r\n", "\n").replace('\n', "\r\n") } else { content.to_string() };
        if text.contains('\0') {
            return Err(err(ErrorCode::EParse, "the text holds a NUL character"));
        }
        if text.len() as u64 > VIEW_FILE_MAX_BYTES {
            return Err(err(ErrorCode::ELimit, format!("'{file}' would be {} bytes; the limit is {VIEW_FILE_MAX_BYTES}", text.len())));
        }
        let path = self.skill_dir(name)?.join(file);
        if text != old {
            // Written through a new file, which would otherwise lose an executable bit.
            let permissions = std::fs::metadata(&path).map_err(|e| CommandError::io("read skill file", &e))?.permissions();
            write_file(&path, text.as_bytes(), true, &self.clock)?;
            std::fs::set_permissions(&path, permissions).map_err(|e| CommandError::io("set file permissions", &e))?;
        }
        Ok((path, text))
    }

    /// Text of one supporting file: relative path validated, no symlink on the way, inside the skill folder,
    /// UTF-8 text only, at most `VIEW_FILE_MAX_BYTES`.
    pub fn view_file(&self, name: &str, file: &str) -> CmdResult<String> {
        validate_view_path(file)?;
        let base = self.skill_dir(name)?;
        if !base.is_dir() {
            return Err(err(ErrorCode::ENotFound, format!("skill '{name}' not found")));
        }
        let mut cur = base.clone();
        for part in file.split('/') {
            cur.push(part);
            match std::fs::symlink_metadata(&cur) {
                Ok(m) if m.file_type().is_symlink() => return Err(err(ErrorCode::EPathDenied, format!("'{file}' is or goes through a symbolic link"))),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(err(ErrorCode::ENotFound, format!("'{file}' not found in skill '{name}'"))),
                Err(e) => return Err(CommandError::io("read skill file", &e)),
            }
        }
        let canon = std::fs::canonicalize(&cur).map_err(|e| CommandError::io("resolve skill file", &e))?;
        let canon_base = std::fs::canonicalize(&base).map_err(|e| CommandError::io("resolve skill folder", &e))?;
        if !canon.starts_with(&canon_base) {
            return Err(err(ErrorCode::EPathDenied, "file is outside the skill folder"));
        }
        let meta = std::fs::metadata(&canon).map_err(|e| CommandError::io("read skill file", &e))?;
        if !meta.is_file() {
            return Err(err(ErrorCode::EParse, format!("'{file}' is not a file")));
        }
        if meta.len() > VIEW_FILE_MAX_BYTES {
            return Err(err(ErrorCode::ELimit, format!("'{file}' is {} bytes; the limit is {VIEW_FILE_MAX_BYTES}", meta.len())));
        }
        let bytes = std::fs::read(&canon).map_err(|e| CommandError::io("read skill file", &e))?;
        match String::from_utf8(bytes) {
            Ok(t) if !t.contains('\0') => Ok(t),
            _ => Err(err(ErrorCode::EParse, format!("'{file}' is not a UTF-8 text file; binary files cannot be viewed"))),
        }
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

    fn view_parts(&self, name: &str) -> CmdResult<(String, Option<String>)> {
        let text = self.view(name)?;
        let files = self.supporting_files(name).unwrap_or_default();
        // The list comes last and the tool result is cut at its end, so cap the text, not the list.
        let text = if text.chars().count() > VIEW_TEXT_MAX_CHARS {
            let cut: String = text.chars().take(VIEW_TEXT_MAX_CHARS).collect();
            format!("{cut}\n...[SKILL.md cut at {VIEW_TEXT_MAX_CHARS} characters]")
        } else {
            text
        };
        if files.is_empty() {
            return Ok((text, None));
        }
        let shown: Vec<String> = files.iter().take(SUPPORT_LIST_MAX).map(|s| neutralize_for_display(s)).collect();
        let more = if files.len() > SUPPORT_LIST_MAX { format!(" (+{} more)", files.len() - SUPPORT_LIST_MAX) } else { String::new() };
        Ok((text, Some(format!("Supporting files: {}{more}", shown.join(", ")))))
    }

    fn view_with(&self, name: &str, file: Option<&str>) -> CmdResult<String> {
        match file {
            Some(f) => self.view_file(name, f),
            None => {
                let (text, files) = self.view_parts(name)?;
                Ok(match files {
                    Some(l) => format!("{}\n\n{l}", text.trim_end_matches('\n')),
                    None => text,
                })
            }
        }
    }

    fn save(&self, name: &str, description: &str, body: &str) -> CmdResult<String> {
        Ok(self.save_doc(name, description, body)?.path)
    }
}
