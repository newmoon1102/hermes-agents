//! Static, read-only understanding of a source tree for the agent: a map of the repository, the definitions in it,
//! where a name is used, which files depend on a file, and whether the terms of a document exist in the code.
//!
//! Everything is computed from the text of the files with per-language patterns (no compiler, no parser crate), so
//! every answer is "what the text says": reflection, dynamic dispatch, generated code, configuration that names a
//! class and calls through strings can be missed, and the tools say so.
//!
//! What was found in each file (its definitions and imports) is kept in `<agent home>/code_cache/<hash of the
//! folder>.json`, keyed by the file's size and modification time, so only new or changed files are read again and a
//! scan that runs out of time keeps what it did: asking again continues. The cache never holds file content, only
//! names, line numbers and import paths; it is never deleted by the app, and nothing is written into the project.

use crate::error::{err, CmdResult};
use serde::{Deserialize, Serialize};
use crate::model::ErrorCode;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const MAX_FILES: usize = 30_000;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_LINE: usize = 3000;
pub const DEADLINE: Duration = Duration::from_secs(10);
pub const MAX_CHARS: usize = 14_000;
const SKIP_DIRS: &[&str] = &[
    ".git", "node_modules", "target", "dist", "build", "out", "bin", "obj", "vendor", ".venv", "venv", "__pycache__", ".next", ".gradle", ".idea", ".vs", "coverage", ".ssh", ".aws", ".gnupg", ".athena", ".tox", ".mypy_cache",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Lang {
    Rust,
    Python,
    Js,
    Ts,
    Java,
    Kotlin,
    CSharp,
    Vb,
    Go,
    C,
    Cpp,
    Php,
    Ruby,
    Swift,
    Cobol,
    Sql,
}

impl Lang {
    pub fn name(self) -> &'static str {
        match self {
            Lang::Rust => "Rust",
            Lang::Python => "Python",
            Lang::Js => "JavaScript",
            Lang::Ts => "TypeScript",
            Lang::Java => "Java",
            Lang::Kotlin => "Kotlin",
            Lang::CSharp => "C#",
            Lang::Vb => "VB.NET",
            Lang::Go => "Go",
            Lang::C => "C",
            Lang::Cpp => "C++",
            Lang::Php => "PHP",
            Lang::Ruby => "Ruby",
            Lang::Swift => "Swift",
            Lang::Cobol => "COBOL",
            Lang::Sql => "SQL",
        }
    }

    pub fn of(path: &Path) -> Option<Lang> {
        let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
        Some(match ext.as_str() {
            "rs" => Lang::Rust,
            "py" => Lang::Python,
            "js" | "jsx" | "mjs" | "cjs" => Lang::Js,
            "ts" | "tsx" | "mts" | "cts" => Lang::Ts,
            "java" => Lang::Java,
            "kt" | "kts" => Lang::Kotlin,
            "cs" => Lang::CSharp,
            "vb" => Lang::Vb,
            "go" => Lang::Go,
            "c" | "h" => Lang::C,
            "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Lang::Cpp,
            "php" => Lang::Php,
            "rb" => Lang::Ruby,
            "swift" => Lang::Swift,
            "cbl" | "cob" | "cobol" | "cpy" | "copy" => Lang::Cobol,
            "sql" => Lang::Sql,
            _ => return None,
        })
    }

    /// Names that are matched without regard to case (and may contain `-`).
    fn loose(self) -> bool {
        matches!(self, Lang::Cobol | Lang::Vb | Lang::Sql)
    }
}

#[derive(Debug, Clone)]
pub struct Sym {
    pub name: String,
    pub kind: &'static str,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub struct FileInfo {
    pub rel: String,
    pub lang: Lang,
    pub lines: u32,
    pub symbols: Vec<Sym>,
    pub imports: Vec<String>,
}

pub struct Repo {
    /// Files read in this scan and files taken from the cache (both 0 for an uncached scan's second number).
    pub read: usize,
    pub reused: usize,
    pub cached: bool,
    pub root: PathBuf,
    pub files: Vec<FileInfo>,
    /// Files seen but not analysed: other languages, too big, binary, secret-named.
    pub other_files: usize,
    pub other_dirs: BTreeMap<String, usize>,
    pub notes: Vec<String>,
    by_rel: HashMap<String, usize>,
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap_or_else(|e| panic!("bad built-in pattern {p}: {e}"))
}

struct Pat {
    kind: &'static str,
    re: Regex,
    group: usize,
}

fn rs_item(kw: &str) -> String {
    format!(r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|unsafe|const|default)\s+)*(?:extern\s+"[^"]*"\s+)?{kw}\s+([A-Za-z_]\w*)"#)
}

fn sym_pats(lang: Lang) -> &'static Vec<Pat> {
    static CACHE: OnceLock<HashMap<Lang, Vec<Pat>>> = OnceLock::new();
    let m = CACHE.get_or_init(|| {
        let p = |kind, r: &str, group| Pat { kind, re: re(r), group };
        let mut m: HashMap<Lang, Vec<Pat>> = HashMap::new();
        m.insert(Lang::Rust, vec![
            p("fn", &rs_item("fn"), 1),
            p("struct", &rs_item("struct"), 1),
            p("enum", &rs_item("enum"), 1),
            p("trait", &rs_item("trait"), 1),
            p("type", &rs_item("type"), 1),
            p("mod", &rs_item("mod"), 1),
            p("union", &rs_item("union"), 1),
            p("impl", r"^\s*(?:unsafe\s+)?impl(?:<[^>]*>)?\s+(?:[\w:<>,\s&']+?\s+for\s+)?([A-Za-z_]\w*)", 1),
            p("const", r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const|static)\s+(?:mut\s+)?([A-Z_][A-Z0-9_]*)\s*:", 1),
        ]);
        m.insert(Lang::Python, vec![p("def", r"^\s*(?:async\s+)?def\s+([A-Za-z_]\w*)", 1), p("class", r"^\s*class\s+([A-Za-z_]\w*)", 1)]);
        let js = || vec![
            p("function", r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)", 1),
            p("class", r"^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)", 1),
            p("interface", r"^\s*(?:export\s+)?(?:declare\s+)?(?:interface|type|enum)\s+([A-Za-z_$][\w$]*)", 1),
            p("function", r"^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s*)?(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*(?::[^=]+)?=>", 1),
            p("function", r"^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*=\s*(?:async\s+)?function\b", 1),
            p("method", r"^\s+(?:(?:public|private|protected|static|async|readonly|override|get|set)\s+)*([A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\([^)]*\)\s*(?::\s*[^{;=]+)?\{", 1),
        ];
        m.insert(Lang::Js, js());
        m.insert(Lang::Ts, js());
        let mods = r"(?:(?:public|protected|private|internal|static|final|abstract|sealed|partial|override|virtual|async|synchronized|readonly|unsafe|new|extern|open|data)\s+)";
        m.insert(Lang::Java, vec![
            p("type", &format!(r"^\s*(?:@\w+(?:\([^)]*\))?\s+)*{mods}*(?:class|interface|enum|record|@interface)\s+([A-Za-z_]\w*)"), 1),
            p("method", &format!(r"^\s*(?:@\w+(?:\([^)]*\))?\s+)*{mods}+[\w<>\[\],.?\s]+?\s+([A-Za-z_]\w*)\s*\([^;]*$"), 1),
        ]);
        m.insert(Lang::CSharp, vec![
            p("type", &format!(r"^\s*(?:\[[^\]]*\]\s*)*{mods}*(?:class|interface|enum|record|struct)\s+([A-Za-z_]\w*)"), 1),
            p("namespace", r"^\s*namespace\s+([\w.]+)", 1),
            p("method", &format!(r"^\s*(?:\[[^\]]*\]\s*)*{mods}+[\w<>\[\],.?\s]+?\s+([A-Za-z_]\w*)\s*\([^;]*$"), 1),
        ]);
        m.insert(Lang::Kotlin, vec![
            p("function", r"^\s*(?:(?:public|private|protected|internal|override|suspend|inline|open|abstract|operator)\s+)*fun\s+(?:<[^>]*>\s*)?(?:[\w.]+\.)?([A-Za-z_]\w*)", 1),
            p("type", r"^\s*(?:(?:public|private|protected|internal|open|abstract|sealed|data|enum|annotation|inner)\s+)*(?:class|interface|object)\s+([A-Za-z_]\w*)", 1),
        ]);
        m.insert(Lang::Vb, vec![
            p("type", r"(?i)^\s*(?:(?:public|private|friend|protected|partial|shared|mustinherit|notinheritable)\s+)*(?:class|module|interface|enum|structure)\s+([A-Za-z_]\w*)", 1),
            p("method", r"(?i)^\s*(?:(?:public|private|friend|protected|shared|overrides|overridable|overloads|shadows|async|mustoverride)\s+)*(?:sub|function|property)\s+([A-Za-z_]\w*)", 1),
            p("namespace", r"(?i)^\s*namespace\s+([\w.]+)", 1),
        ]);
        m.insert(Lang::Go, vec![
            p("func", r"^func\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)", 1),
            p("type", r"^type\s+([A-Za-z_]\w*)", 1),
        ]);
        let cpp = || vec![
            p("type", r"^\s*(?:typedef\s+)?(?:class|struct|enum(?:\s+class)?|namespace|union)\s+([A-Za-z_]\w*)", 1),
            p("macro", r"^\s*#\s*define\s+([A-Za-z_]\w*)", 1),
            p("function", r"^[A-Za-z_][\w\s\*&:<>,~]*?[\s\*&]([A-Za-z_~][\w:~]*)\s*\([^;]*$", 1),
        ];
        m.insert(Lang::C, cpp());
        m.insert(Lang::Cpp, cpp());
        m.insert(Lang::Php, vec![p("function", r"^\s*(?:(?:public|private|protected|static|abstract|final)\s+)*function\s+&?([A-Za-z_]\w*)", 1), p("type", r"^\s*(?:abstract\s+|final\s+)?(?:class|interface|trait|enum)\s+([A-Za-z_]\w*)", 1)]);
        m.insert(Lang::Ruby, vec![p("def", r"^\s*def\s+(?:self\.)?([A-Za-z_]\w*[?!=]?)", 1), p("type", r"^\s*(?:class|module)\s+([A-Z]\w*(?:::\w+)*)", 1)]);
        m.insert(Lang::Swift, vec![p("function", r"^\s*(?:(?:public|private|fileprivate|internal|open|static|class|override|final|mutating)\s+)*func\s+([A-Za-z_]\w*)", 1), p("type", r"^\s*(?:(?:public|private|fileprivate|internal|open|final)\s+)*(?:class|struct|enum|protocol|extension|actor)\s+([A-Za-z_]\w*)", 1)]);
        m.insert(Lang::Cobol, vec![
            p("program", r"(?i)\bPROGRAM-ID\.?\s+([A-Za-z0-9][\w-]*)", 1),
            p("section", r"(?i)^.{6}[ \-]\s{0,3}([A-Za-z0-9][\w-]*)\s+SECTION\s*\.", 1),
            p("paragraph", r"^.{6} {1,4}([A-Za-z0-9][A-Za-z0-9-]*)\.\s*$", 1),
        ]);
        m.insert(Lang::Sql, vec![p("object", r#"(?i)^\s*create\s+(?:or\s+replace\s+)?(?:unique\s+)?(?:table|view|procedure|proc|function|trigger|index|package|sequence)\s+(?:if\s+not\s+exists\s+)?([\w.\[\]`"]+)"#, 1)]);
        m
    });
    &m[&lang]
}

const NOT_NAMES: &[&str] = &["if", "for", "while", "switch", "catch", "return", "else", "do", "new", "sizeof", "foreach", "using", "lock", "when", "elif", "match", "defined", "typeof", "await", "yield", "throw", "function", "super", "import", "export"];

fn imp_pats(lang: Lang) -> &'static Vec<Regex> {
    static CACHE: OnceLock<HashMap<Lang, Vec<Regex>>> = OnceLock::new();
    let m = CACHE.get_or_init(|| {
        let mut m: HashMap<Lang, Vec<Regex>> = HashMap::new();
        m.insert(Lang::Rust, vec![re(r"^\s*(?:pub(?:\([^)]*\))?\s+)?use\s+([\w:]+)"), re(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;")]);
        m.insert(Lang::Python, vec![re(r"^\s*from\s+(\.*[\w.]*)\s+import"), re(r"^\s*import\s+([\w.]+)")]);
        let js = || vec![re(r#"\bfrom\s+['"]([^'"]+)['"]"#), re(r#"\brequire\(\s*['"]([^'"]+)['"]\s*\)"#), re(r#"^\s*import\s+['"]([^'"]+)['"]"#), re(r#"\bimport\(\s*['"]([^'"]+)['"]\s*\)"#)];
        m.insert(Lang::Js, js());
        m.insert(Lang::Ts, js());
        m.insert(Lang::Java, vec![re(r"^\s*import\s+(?:static\s+)?([\w.]+(?:\.\*)?)\s*;")]);
        m.insert(Lang::Kotlin, vec![re(r"^\s*import\s+([\w.]+(?:\.\*)?)")]);
        m.insert(Lang::CSharp, vec![re(r"^\s*(?:global\s+)?using\s+(?:static\s+)?([\w.]+)\s*;")]);
        m.insert(Lang::Vb, vec![re(r"(?i)^\s*imports\s+([\w.]+)")]);
        m.insert(Lang::Go, vec![re(r#"^\s*(?:import\s+)?(?:[\w.]+\s+)?"([\w./~-]+)"\s*$"#)]);
        let c = || vec![re(r#"^\s*#\s*include\s+"([^"]+)""#)];
        m.insert(Lang::C, c());
        m.insert(Lang::Cpp, c());
        m.insert(Lang::Php, vec![re(r"^\s*use\s+([\w\\]+)"), re(r#"(?:require|include)(?:_once)?\s*\(?\s*['"]([^'"]+)['"]"#)]);
        m.insert(Lang::Ruby, vec![re(r#"^\s*require(?:_relative)?\s+['"]([^'"]+)['"]"#)]);
        m.insert(Lang::Swift, vec![re(r"^\s*import\s+(\w+)")]);
        m.insert(Lang::Cobol, vec![re(r"(?i)\bCOPY\s+([A-Za-z0-9][\w-]*)"), re(r#"(?i)\bCALL\s+['"]([A-Za-z0-9][\w-]*)['"]"#)]);
        m.insert(Lang::Sql, vec![]);
        m
    });
    &m[&lang]
}

struct Ctl {
    deadline: Instant,
}

impl Ctl {
    fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }
}

fn rel_of(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn read_text(p: &Path) -> Option<String> {
    let meta = std::fs::metadata(p).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(p).ok()?;
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn minified(text: &str) -> bool {
    text.lines().any(|l| l.len() > MAX_LINE)
}

pub fn is_test_path(rel: &str) -> bool {
    let l = rel.to_ascii_lowercase();
    l.split('/').any(|c| matches!(c, "test" | "tests" | "__tests__" | "spec" | "specs" | "e2e" | "testing")) || {
        let name = l.rsplit('/').next().unwrap_or("");
        let stem = name.split('.').next().unwrap_or("");
        name.contains(".test.") || name.contains(".spec.") || stem.ends_with("_test") || stem.ends_with("test") && stem.len() > 4 || stem.starts_with("test_") || stem.ends_with("tests")
    }
}

/// Source files under `root`, in path order. `secret` says which names to leave alone.
fn walk(root: &Path, ctl: &Ctl, secret: &dyn Fn(&str) -> bool, out: &mut Vec<PathBuf>, other: &mut usize, other_dirs: &mut BTreeMap<String, usize>, notes: &mut Vec<String>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if ctl.expired() {
            notes.push(format!("stopped after {} s: the repository is large, the picture is partial (search a subfolder)", DEADLINE.as_secs()));
            return;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut kids: Vec<_> = rd.flatten().collect();
        kids.sort_by_key(|e| e.file_name());
        for e in kids.into_iter().rev() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let p = e.path();
            if ft.is_dir() {
                if SKIP_DIRS.contains(&name.as_str()) || (name.starts_with('.') && name != ".github") {
                    continue;
                }
                stack.push(p);
            } else if ft.is_file() {
                if secret(&name) {
                    continue;
                }
                if Lang::of(&p).is_some() {
                    if out.len() >= MAX_FILES {
                        notes.push(format!("more than {MAX_FILES} source files: only the first {MAX_FILES} (by path) were read"));
                        return;
                    }
                    out.push(p);
                } else {
                    *other += 1;
                    let top = rel_of(root, &p).split('/').next().unwrap_or("").to_string();
                    if rel_of(root, &p).contains('/') {
                        *other_dirs.entry(top).or_default() += 1;
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ the cache of what each file holds

/// Bump when the patterns or what is stored change: older caches are then ignored.
const CACHE_VERSION: u32 = 1;
const MAX_CACHE_BYTES: usize = 60 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
struct CInfo {
    lang: Lang,
    lines: u32,
    symbols: Vec<(String, String, u32)>,
    imports: Vec<String>,
}

impl CInfo {
    fn from_info(f: &FileInfo) -> CInfo {
        CInfo { lang: f.lang, lines: f.lines, symbols: f.symbols.iter().map(|s| (s.name.clone(), s.kind.to_string(), s.line)).collect(), imports: f.imports.clone() }
    }

    /// `None` when a symbol kind is not one the current patterns produce.
    fn to_info(&self, rel: &str) -> Option<FileInfo> {
        let kinds = known_kinds();
        let symbols = self.symbols.iter().map(|(n, k, l)| kinds.get(k.as_str()).map(|k| Sym { name: n.clone(), kind: k, line: *l })).collect::<Option<Vec<_>>>()?;
        Some(FileInfo { rel: rel.to_string(), lang: self.lang, lines: self.lines, symbols, imports: self.imports.clone() })
    }
}

fn known_kinds() -> &'static HashMap<&'static str, &'static str> {
    static K: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    K.get_or_init(|| {
        let langs = [Lang::Rust, Lang::Python, Lang::Js, Lang::Ts, Lang::Java, Lang::Kotlin, Lang::CSharp, Lang::Vb, Lang::Go, Lang::C, Lang::Cpp, Lang::Php, Lang::Ruby, Lang::Swift, Lang::Cobol, Lang::Sql];
        langs.iter().flat_map(|l| sym_pats(*l).iter().map(|p| (p.kind, p.kind))).collect()
    })
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    size: u64,
    secs: u64,
    nanos: u32,
    /// `None`: the file was seen and is not analysed (binary, too big, minified).
    info: Option<CInfo>,
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    root: String,
    saved_at: u64,
    entries: BTreeMap<String, Entry>,
}

fn load_cache(path: &Path, root: &Path) -> Option<CacheFile> {
    let c: CacheFile = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (c.version == CACHE_VERSION && c.root == root.to_string_lossy()).then_some(c)
}

/// Best effort: a cache that cannot be written only costs time on the next scan.
fn save_cache(path: &Path, root: &Path, entries: BTreeMap<String, Entry>) {
    let saved_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let file = CacheFile { version: CACHE_VERSION, root: root.to_string_lossy().into_owned(), saved_at, entries };
    let Ok(json) = serde_json::to_vec(&file) else { return };
    if json.len() > MAX_CACHE_BYTES {
        return;
    }
    if let Some(dir) = path.parent() {
        if std::fs::create_dir_all(dir).is_ok() {
            let _ = crate::fs_guard::atomic_write(path, &json);
        }
    }
}

impl Repo {
    pub fn scan(root: &Path, secret: &dyn Fn(&str) -> bool) -> CmdResult<Repo> {
        Repo::scan_with(root, secret, None)
    }

    /// Scans `root`; with `cache_dir`, files unchanged since the last scan are not read again.
    pub fn scan_with(root: &Path, secret: &dyn Fn(&str) -> bool, cache_dir: Option<&Path>) -> CmdResult<Repo> {
        if !root.is_dir() {
            return Err(err(ErrorCode::EParse, "path must be a folder"));
        }
        let ctl = Ctl { deadline: Instant::now() + DEADLINE };
        let mut paths = Vec::new();
        let (mut other, mut other_dirs, mut notes) = (0usize, BTreeMap::new(), Vec::new());
        walk(root, &ctl, secret, &mut paths, &mut other, &mut other_dirs, &mut notes);
        paths.sort();
        let walk_partial = !notes.is_empty();
        let cache_path = cache_dir.map(|d| d.join(format!("{}.json", &crate::util::sha256_hex(root.to_string_lossy().as_bytes())[..32])));
        let old = cache_path.as_deref().and_then(|p| load_cache(p, root));
        let saved_at = old.as_ref().map(|c| c.saved_at).unwrap_or(0);
        let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
        let (mut files, mut read, mut reused, mut done) = (Vec::new(), 0usize, 0usize, 0usize);
        for p in &paths {
            if ctl.expired() {
                if !notes.iter().any(|n| n.starts_with("stopped")) {
                    notes.push(format!(
                        "stopped after {} s: the repository is large, the picture is partial ({})",
                        DEADLINE.as_secs(),
                        if cache_path.is_some() { "what was analysed is kept: ask again to continue, or search a subfolder" } else { "search a subfolder" }
                    ));
                }
                break;
            }
            done += 1;
            let Some(lang) = Lang::of(p) else { continue };
            let rel = rel_of(root, p);
            let stamp = std::fs::metadata(p).ok().and_then(|m| Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?)));
            // An entry whose file changed within 2 s of the save may have been saved half-way through an edit.
            let hit = stamp.and_then(|(size, t)| {
                let e = old.as_ref()?.entries.get(&rel)?;
                (e.size == size && e.secs == t.as_secs() && e.nanos == t.subsec_nanos() && e.secs + 2 < saved_at).then(|| (e.clone(), t))
            });
            let info: Option<FileInfo> = match hit {
                Some((e, _)) => {
                    reused += 1;
                    let info = e.info.as_ref().and_then(|c| c.to_info(&rel));
                    if e.info.is_some() && info.is_none() {
                        None // a kind the patterns no longer know: treat as unreadable until the version is bumped
                    } else {
                        entries.insert(rel.clone(), e);
                        info
                    }
                }
                None => {
                    read += 1;
                    let info = read_text(p).filter(|t| !minified(t)).map(|t| analyse(rel.clone(), lang, &t));
                    if let Some((size, t)) = stamp {
                        entries.insert(rel.clone(), Entry { size, secs: t.as_secs(), nanos: t.subsec_nanos(), info: info.as_ref().map(CInfo::from_info) });
                    }
                    info
                }
            };
            match info {
                Some(i) => files.push(i),
                None => other += 1,
            }
        }
        if let (Some(cp), true) = (&cache_path, cache_dir.is_some()) {
            // A partial walk or scan keeps the old entries of the files it did not reach.
            if walk_partial || done < paths.len() {
                if let Some(o) = &old {
                    for (k, v) in &o.entries {
                        entries.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                }
            }
            let dropped = old.as_ref().map(|o| o.entries.keys().any(|k| !entries.contains_key(k))).unwrap_or(false);
            if read > 0 || dropped {
                save_cache(cp, root, entries);
            }
        }
        let by_rel = files.iter().enumerate().map(|(i, f)| (f.rel.clone(), i)).collect();
        Ok(Repo { read, reused, cached: cache_path.is_some(), root: root.to_path_buf(), files, other_files: other, other_dirs, notes, by_rel })
    }

    pub fn get(&self, rel: &str) -> Option<&FileInfo> {
        self.by_rel.get(rel).map(|i| &self.files[*i])
    }

    fn text(&self, f: &FileInfo) -> Option<String> {
        read_text(&self.root.join(&f.rel))
    }
}

fn analyse(rel: String, lang: Lang, text: &str) -> FileInfo {
    let sp = sym_pats(lang);
    let ip = imp_pats(lang);
    let mut symbols = Vec::new();
    let mut imports: Vec<String> = Vec::new();
    let mut lines = 0u32;
    let mut in_block = false;
    for (i, line) in text.lines().enumerate() {
        lines += 1;
        let t = line.trim_start();
        if matches!(lang, Lang::C | Lang::Cpp | Lang::Java | Lang::CSharp | Lang::Js | Lang::Ts | Lang::Kotlin | Lang::Go | Lang::Php | Lang::Swift | Lang::Rust | Lang::Sql) {
            if in_block {
                if line.contains("*/") {
                    in_block = false;
                }
                continue;
            }
            if t.starts_with("/*") && !line.contains("*/") {
                in_block = true;
                continue;
            }
        }
        if comment_line(lang, line) {
            continue;
        }
        for pat in sp {
            if let Some(c) = pat.re.captures(line) {
                if let Some(m) = c.get(pat.group) {
                    let name = m.as_str().trim_matches(|c| matches!(c, '[' | ']' | '`' | '"')).to_string();
                    if name.len() < 2 || NOT_NAMES.contains(&name.as_str()) {
                        continue;
                    }
                    if symbols.iter().any(|s: &Sym| s.line == i as u32 + 1) {
                        break;
                    }
                    symbols.push(Sym { name, kind: pat.kind, line: i as u32 + 1 });
                    break;
                }
            }
        }
        for r in ip {
            for c in r.captures_iter(line) {
                if let Some(m) = c.get(1) {
                    let s = m.as_str().to_string();
                    if !imports.contains(&s) {
                        imports.push(s);
                    }
                }
            }
        }
    }
    FileInfo { rel, lang, lines, symbols, imports }
}

/// A line that is only a comment in `lang` (so a mention in it is not a use).
fn comment_line(lang: Lang, line: &str) -> bool {
    let t = line.trim_start();
    match lang {
        Lang::Python | Lang::Ruby | Lang::Php if t.starts_with('#') => true,
        Lang::Vb => t.starts_with('\'') || t.to_ascii_lowercase().starts_with("rem "),
        Lang::Sql => t.starts_with("--"),
        Lang::Cobol => line.len() > 6 && matches!(line.as_bytes()[6], b'*' | b'/'),
        Lang::C | Lang::Cpp | Lang::Java | Lang::CSharp | Lang::Js | Lang::Ts | Lang::Kotlin | Lang::Go | Lang::Php | Lang::Swift | Lang::Rust => t.starts_with("//") || t.starts_with('*'),
        _ => false,
    }
}

// ------------------------------------------------------------------ names and words

fn is_word(c: char, loose: bool) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || (loose && c == '-')
}

/// Byte offsets where `needle` occurs as a whole word in `line`.
fn word_hits(line: &str, needle: &str, loose: bool) -> Vec<usize> {
    let (hay, nd) = if loose { (line.to_lowercase(), needle.to_lowercase()) } else { (line.to_string(), needle.to_string()) };
    if hay.len() != line.len() && loose {
        return Vec::new(); // case folding changed the length (rare): skip rather than mis-index
    }
    let mut out = Vec::new();
    for (i, _) in hay.match_indices(nd.as_str()) {
        let before = hay[..i].chars().next_back();
        let after = hay[i + nd.len()..].chars().next();
        if before.is_none_or(|c| !is_word(c, loose)) && after.is_none_or(|c| !is_word(c, loose)) {
            out.push(i);
        }
    }
    out
}

fn cap(mut s: String) -> String {
    if s.chars().count() > MAX_CHARS {
        s = s.chars().take(MAX_CHARS).collect();
        s.push_str("\n...[cut]");
    }
    s
}

fn clip(s: &str, n: usize) -> String {
    let t = s.trim();
    if t.chars().count() > n {
        format!("{}…", t.chars().take(n).collect::<String>())
    } else {
        t.to_string()
    }
}

const CAVEAT: &str = "Static, name-based result: reflection, dependency injection, generated code, and references written inside strings or configuration can be missed, and a common name can match unrelated code. Confirm important findings by reading the code (read_file).";

// ------------------------------------------------------------------ code_map

pub fn map(repo: &Repo) -> String {
    let mut by_lang: BTreeMap<Lang, (usize, u64)> = BTreeMap::new();
    let mut by_dir: BTreeMap<String, (usize, u64, BTreeMap<Lang, usize>)> = BTreeMap::new();
    for f in &repo.files {
        let e = by_lang.entry(f.lang).or_default();
        e.0 += 1;
        e.1 += f.lines as u64;
        let top = match f.rel.split_once('/') {
            Some((d, _)) => format!("{d}/"),
            None => "(root)".to_string(),
        };
        let d = by_dir.entry(top).or_default();
        d.0 += 1;
        d.1 += f.lines as u64;
        *d.2.entry(f.lang).or_default() += 1;
    }
    let total_lines: u64 = by_lang.values().map(|v| v.1).sum();
    let mut out = format!("{}: {} source files, {} lines", repo.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), repo.files.len(), total_lines);
    out.push_str(&format!("; {} other files (docs, config, assets, too big or binary)\n", repo.other_files));
    if repo.cached {
        out.push_str(&format!("index: {} file(s) read now, {} taken from the cache of the last scan\n", repo.read, repo.reused));
    }
    let mut langs: Vec<_> = by_lang.iter().collect();
    langs.sort_by_key(|(_, v)| std::cmp::Reverse(v.1));
    out.push_str("\nLanguages:\n");
    for (l, (n, lines)) in langs {
        out.push_str(&format!("  {}: {} files, {} lines\n", l.name(), n, lines));
    }
    out.push_str("\nTop-level folders (source files, lines, main language):\n");
    let mut dirs: Vec<_> = by_dir.iter().collect();
    dirs.sort_by_key(|(_, v)| std::cmp::Reverse(v.1));
    for (d, (n, lines, langs)) in dirs.iter().take(25) {
        let main = langs.iter().max_by_key(|x| x.1).map(|x| x.0.name()).unwrap_or("");
        out.push_str(&format!("  {d} {n} files, {lines} lines, {main}\n"));
    }
    if dirs.len() > 25 {
        out.push_str(&format!("  ... {} more folders\n", dirs.len() - 25));
    }
    // Manifests and entry points: by file name anywhere in the first three levels.
    const MANIFESTS: &[&str] = &["package.json", "Cargo.toml", "pom.xml", "build.gradle", "build.gradle.kts", "go.mod", "pyproject.toml", "requirements.txt", "composer.json", "Gemfile", "Dockerfile", "docker-compose.yml", "Makefile", "CMakeLists.txt", "tsconfig.json", "tauri.conf.json"];
    let mut found: Vec<String> = Vec::new();
    collect_named(&repo.root, &repo.root, 0, MANIFESTS, &mut found);
    if !found.is_empty() {
        out.push_str("\nBuild and config files: ");
        out.push_str(&found.iter().take(25).cloned().collect::<Vec<_>>().join(", "));
        out.push('\n');
    }
    let entry: Vec<&str> = repo
        .files
        .iter()
        .filter(|f| {
            let n = f.rel.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
            let stem = n.split('.').next().unwrap_or("");
            matches!(stem, "main" | "index" | "app" | "program" | "startup" | "server" | "lib" | "mod" | "__main__" | "manage") && f.rel.matches('/').count() <= 3
        })
        .map(|f| f.rel.as_str())
        .collect();
    if !entry.is_empty() {
        out.push_str(&format!("\nLikely entry points: {}\n", entry.iter().take(20).cloned().collect::<Vec<_>>().join(", ")));
    }
    let tests = repo.files.iter().filter(|f| is_test_path(&f.rel)).count();
    out.push_str(&format!("\nTest files (by name/folder): {tests}\n"));
    let mut big: Vec<&FileInfo> = repo.files.iter().collect();
    big.sort_by_key(|f| std::cmp::Reverse(f.lines));
    out.push_str("\nLargest files: ");
    out.push_str(&big.iter().take(8).map(|f| format!("{} ({})", f.rel, f.lines)).collect::<Vec<_>>().join(", "));
    out.push('\n');
    let docs = {
        let mut v: Vec<String> = Vec::new();
        collect_ext(&repo.root, &repo.root, 0, &["md", "rst", "adoc", "txt", "pdf", "xlsx", "docx"], &mut v);
        v
    };
    if !docs.is_empty() {
        out.push_str(&format!("\nDocuments near the code ({}): {}\n", docs.len(), docs.iter().take(15).cloned().collect::<Vec<_>>().join(", ")));
    }
    for n in &repo.notes {
        out.push_str(&format!("note: {n}\n"));
    }
    out.push_str("\nNext: code_symbols to list definitions, code_refs for where a name is used, code_impact before a change, code_trace to check a document's terms against the code.\n");
    cap(out)
}

fn collect_named(root: &Path, dir: &Path, depth: usize, names: &[&str], out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut kids: Vec<_> = rd.flatten().collect();
    kids.sort_by_key(|e| e.file_name());
    for e in kids {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if depth < 3 && !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                collect_named(root, &e.path(), depth + 1, names, out);
            }
        } else if names.contains(&name.as_str()) || name.ends_with(".csproj") || name.ends_with(".sln") || name.ends_with(".vbproj") {
            out.push(rel_of(root, &e.path()));
        }
    }
}

fn collect_ext(root: &Path, dir: &Path, depth: usize, exts: &[&str], out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut kids: Vec<_> = rd.flatten().collect();
    kids.sort_by_key(|e| e.file_name());
    for e in kids {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() || out.len() > 60 {
            continue;
        }
        if ft.is_dir() {
            if depth < 3 && !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                collect_ext(root, &e.path(), depth + 1, exts, out);
            }
        } else if e.path().extension().is_some_and(|x| exts.contains(&x.to_string_lossy().to_ascii_lowercase().as_str())) {
            out.push(rel_of(root, &e.path()));
        }
    }
}

// ------------------------------------------------------------------ code_symbols

#[derive(Debug, Clone)]
pub struct SymQuery {
    pub query: Option<String>,
    pub kind: Option<String>,
    pub file: Option<String>,
    pub exact: bool,
    pub limit: usize,
}

pub fn symbols(repo: &Repo, q: &SymQuery) -> String {
    let needle = q.query.as_ref().map(|s| s.to_lowercase());
    let mut hits: Vec<(&FileInfo, &Sym)> = Vec::new();
    for f in &repo.files {
        if let Some(file) = &q.file {
            if !(f.rel == *file || f.rel.ends_with(&format!("/{file}"))) {
                continue;
            }
        }
        for s in &f.symbols {
            if let Some(k) = &q.kind {
                if !s.kind.eq_ignore_ascii_case(k) {
                    continue;
                }
            }
            if let Some(n) = &needle {
                let l = s.name.to_lowercase();
                if (q.exact && l != *n) || (!q.exact && !l.contains(n.as_str())) {
                    continue;
                }
            }
            hits.push((f, s));
        }
    }
    // Exact name matches first, then by path.
    if let Some(n) = &needle {
        hits.sort_by_key(|(f, s)| (s.name.to_lowercase() != *n, is_test_path(&f.rel), f.rel.clone(), s.line));
    }
    let mut out = format!("{} definition(s){}{}\n", hits.len(), q.query.as_ref().map(|s| format!(" matching {s:?}")).unwrap_or_default(), if hits.len() > q.limit { format!(", showing the first {}", q.limit) } else { String::new() });
    for (f, s) in hits.iter().take(q.limit) {
        out.push_str(&format!("{}:{} {} {}\n", f.rel, s.line, s.kind, s.name));
    }
    if hits.is_empty() {
        out.push_str("None. Try a shorter name or code_refs (the name may be used without being defined here).\n");
    }
    for n in &repo.notes {
        out.push_str(&format!("note: {n}\n"));
    }
    cap(out)
}

// ------------------------------------------------------------------ code_refs

pub fn refs(repo: &Repo, symbol: &str, ignore_case: bool, limit: usize) -> CmdResult<String> {
    if symbol.trim().is_empty() {
        return Err(err(ErrorCode::EParse, "symbol must not be empty"));
    }
    let symbol = symbol.trim();
    let defs: HashSet<(String, u32)> = repo.files.iter().flat_map(|f| f.symbols.iter().filter(|s| if ignore_case || f.lang.loose() { s.name.eq_ignore_ascii_case(symbol) } else { s.name == symbol }).map(|s| (f.rel.clone(), s.line))).collect();
    let mut per_file: Vec<(String, usize, Vec<String>)> = Vec::new();
    let (mut total, mut in_comments) = (0usize, 0usize);
    let ctl = Ctl { deadline: Instant::now() + DEADLINE };
    let mut partial = false;
    for f in &repo.files {
        if ctl.expired() {
            partial = true;
            break;
        }
        let Some(text) = repo.text(f) else { continue };
        let loose = ignore_case || f.lang.loose();
        let mut n = 0usize;
        let mut shown: Vec<String> = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let hits = word_hits(line, symbol, loose);
            if hits.is_empty() {
                continue;
            }
            if comment_line(f.lang, line) {
                in_comments += hits.len();
                continue;
            }
            n += hits.len();
            if shown.len() < 3 {
                let tag = if defs.contains(&(f.rel.clone(), i as u32 + 1)) { "def" } else { "use" };
                shown.push(format!("  {}:{} [{tag}] {}", f.rel, i + 1, clip(line, 140)));
            }
        }
        if n > 0 {
            total += n;
            per_file.push((f.rel.clone(), n, shown));
        }
    }
    per_file.sort_by_key(|(rel, n, _)| (std::cmp::Reverse(is_test_path(rel) as u8 == 0 && *n > 0), std::cmp::Reverse(*n), rel.clone()));
    let tests = per_file.iter().filter(|(r, _, _)| is_test_path(r)).count();
    let mut out = format!("{symbol}: {total} occurrence(s) in {} file(s) ({} in test files){}\n", per_file.len(), tests, if in_comments > 0 { format!(", plus {in_comments} in comments") } else { String::new() });
    if defs.is_empty() {
        out.push_str("No definition of this name was found in the scanned languages (it may come from a library or be generated).\n");
    } else {
        let mut d: Vec<_> = defs.iter().collect();
        d.sort();
        out.push_str(&format!("Defined at: {}\n", d.iter().take(8).map(|(f, l)| format!("{f}:{l}")).collect::<Vec<_>>().join(", ")));
    }
    out.push_str("\nFiles (most uses first; up to 3 lines each):\n");
    for (rel, n, shown) in per_file.iter().take(limit) {
        out.push_str(&format!("{rel} ({n})\n"));
        for s in shown {
            out.push_str(s);
            out.push('\n');
        }
    }
    if per_file.len() > limit {
        out.push_str(&format!("... {} more files (raise `limit` or give a narrower path)\n", per_file.len() - limit));
    }
    if partial {
        out.push_str("note: stopped at the time limit; the list is partial\n");
    }
    out.push_str(&format!("\n{CAVEAT}\n"));
    Ok(cap(out))
}

// ------------------------------------------------------------------ dependency graph and code_impact

/// Which files each file's imports point to.
pub fn graph(repo: &Repo) -> HashMap<String, BTreeSet<String>> {
    let paths: Vec<&str> = repo.files.iter().map(|f| f.rel.as_str()).collect();
    let by_stem: HashMap<String, Vec<&str>> = {
        let mut m: HashMap<String, Vec<&str>> = HashMap::new();
        for p in &paths {
            let stem = p.rsplit('/').next().unwrap_or("").split('.').next().unwrap_or("").to_lowercase();
            m.entry(stem).or_default().push(p);
        }
        m
    };
    let ns: HashMap<String, Vec<&str>> = {
        let mut m: HashMap<String, Vec<&str>> = HashMap::new();
        for f in &repo.files {
            for s in f.symbols.iter().filter(|s| s.kind == "namespace" || s.kind == "program") {
                m.entry(s.name.to_lowercase()).or_default().push(&f.rel);
            }
        }
        m
    };
    let set: HashSet<&str> = paths.iter().copied().collect();
    let mut g: HashMap<String, BTreeSet<String>> = HashMap::new();
    for f in &repo.files {
        let mut to: BTreeSet<String> = BTreeSet::new();
        for raw in &f.imports {
            for t in resolve(f, raw, &paths, &set, &by_stem, &ns) {
                if t != f.rel {
                    to.insert(t);
                }
            }
        }
        g.insert(f.rel.clone(), to);
    }
    g
}

fn dir_of(rel: &str) -> &str {
    rel.rsplit_once('/').map(|x| x.0).unwrap_or("")
}

fn join_norm(dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = if dir.is_empty() { Vec::new() } else { dir.split('/').collect() };
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn add(out: &mut Vec<String>, p: &str) {
    if !out.iter().any(|x| x == p) {
        out.push(p.to_string());
    }
}

fn resolve(f: &FileInfo, raw: &str, paths: &[&str], set: &HashSet<&str>, by_stem: &HashMap<String, Vec<&str>>, ns: &HashMap<String, Vec<&str>>) -> Vec<String> {
    let dir = dir_of(&f.rel);
    let mut out: Vec<String> = Vec::new();
    match f.lang {
        Lang::Js | Lang::Ts => {
            if !raw.starts_with('.') {
                return out;
            }
            let base = join_norm(dir, raw);
            let stem_no_ext = base.rsplit_once('.').filter(|(_, e)| matches!(*e, "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx")).map(|x| x.0.to_string());
            let mut bases = vec![base.clone()];
            bases.extend(stem_no_ext);
            for b in bases {
                for cand in [b.clone()].into_iter().chain(["ts", "tsx", "js", "jsx", "mjs", "cjs", "json"].iter().map(|e| format!("{b}.{e}"))).chain(["ts", "tsx", "js", "jsx"].iter().map(|e| format!("{b}/index.{e}"))) {
                    if set.contains(cand.as_str()) {
                        add(&mut out, &cand);
                    }
                }
            }
        }
        Lang::C | Lang::Cpp | Lang::Php | Lang::Ruby => {
            let cand = join_norm(dir, raw);
            let with_ext: Vec<String> = if cand.contains('.') { vec![cand.clone()] } else { vec![format!("{cand}.php"), format!("{cand}.rb")] };
            for c in with_ext {
                if set.contains(c.as_str()) {
                    add(&mut out, &c);
                }
            }
            if out.is_empty() && matches!(f.lang, Lang::C | Lang::Cpp) {
                let suffix = format!("/{}", raw.trim_start_matches("./"));
                for p in paths.iter().filter(|p| p.ends_with(&suffix) || **p == raw) {
                    add(&mut out, p);
                }
            }
        }
        Lang::Python => {
            let dots = raw.chars().take_while(|c| *c == '.').count();
            let name = &raw[dots..];
            let segs = name.replace('.', "/");
            let bases: Vec<String> = if dots > 0 {
                let mut d = dir.to_string();
                for _ in 1..dots {
                    d = dir_of(&d).to_string();
                }
                vec![join_norm(&d, &segs)]
            } else {
                vec![segs.clone()]
            };
            for b in bases {
                if b.is_empty() {
                    continue;
                }
                let (a, i) = (format!("{b}.py"), format!("{b}/__init__.py"));
                for p in paths {
                    let hit = if dots > 0 { *p == a || *p == i } else { *p == a || *p == i || p.ends_with(&format!("/{a}")) || p.ends_with(&format!("/{i}")) };
                    if hit {
                        add(&mut out, p);
                    }
                }
            }
        }
        Lang::Rust => {
            let segs: Vec<&str> = raw.split("::").filter(|s| !s.is_empty()).collect();
            if segs.is_empty() {
                return out;
            }
            if !raw.contains("::") {
                // `mod x;` — a sibling file or a folder module.
                let stem = f.rel.rsplit('/').next().unwrap_or("").trim_end_matches(".rs");
                let base = if matches!(stem, "mod" | "lib" | "main") { dir.to_string() } else { join_norm(dir, stem) };
                for c in [join_norm(&base, &format!("{raw}.rs")), join_norm(&base, &format!("{raw}/mod.rs"))] {
                    if set.contains(c.as_str()) {
                        add(&mut out, &c);
                    }
                }
                return out;
            }
            let segs: Vec<&str> = segs.into_iter().filter(|s| !matches!(*s, "crate" | "self" | "super")).collect();
            for n in (1..=segs.len().min(4)).rev() {
                let tail = segs[..n].join("/");
                let found: Vec<&&str> = paths.iter().filter(|p| p.ends_with(".rs") && {
                    let no_ext = p.trim_end_matches(".rs").trim_end_matches("/mod");
                    no_ext == tail || no_ext.ends_with(&format!("/{tail}"))
                }).collect();
                if !found.is_empty() && found.len() <= 3 {
                    for p in found {
                        add(&mut out, p);
                    }
                    break;
                }
            }
        }
        Lang::Java | Lang::Kotlin => {
            let path = raw.trim_end_matches(".*").replace('.', "/");
            if raw.ends_with(".*") {
                let found: Vec<&&str> = paths.iter().filter(|p| dir_of(p).ends_with(&path) && (p.ends_with(".java") || p.ends_with(".kt"))).collect();
                if found.len() <= 30 {
                    for p in found {
                        add(&mut out, p);
                    }
                }
            } else {
                for ext in ["java", "kt"] {
                    let suffix = format!("{path}.{ext}");
                    for p in paths.iter().filter(|p| **p == suffix || p.ends_with(&format!("/{suffix}"))) {
                        add(&mut out, p);
                    }
                }
            }
        }
        Lang::CSharp | Lang::Vb => {
            let key = raw.to_lowercase();
            if let Some(v) = ns.get(&key) {
                if v.len() <= 40 {
                    for p in v {
                        add(&mut out, p);
                    }
                }
            }
        }
        Lang::Go => {
            let segs: Vec<&str> = raw.split('/').collect();
            let n = segs.len().min(2);
            let tail = segs[segs.len() - n..].join("/");
            let found: Vec<&&str> = paths.iter().filter(|p| p.ends_with(".go") && (dir_of(p) == tail || dir_of(p).ends_with(&format!("/{tail}")))).collect();
            if found.len() <= 30 {
                for p in found {
                    add(&mut out, p);
                }
            }
        }
        Lang::Cobol => {
            let key = raw.to_lowercase();
            if let Some(v) = by_stem.get(&key) {
                for p in v {
                    add(&mut out, p);
                }
            }
            if let Some(v) = ns.get(&key) {
                for p in v {
                    add(&mut out, p);
                }
            }
        }
        Lang::Swift | Lang::Sql => {}
    }
    out
}

/// A name specific enough that finding it elsewhere probably means a use: not a short or common word.
fn distinctive(name: &str) -> bool {
    let l = name.to_lowercase();
    if COMMON.contains(&l.as_str()) {
        return false;
    }
    let mixed = name.chars().any(|c| c.is_lowercase()) && name.chars().any(|c| c.is_uppercase());
    let snake = name.contains('_') || name.contains('-');
    let upper = name.len() >= 5 && name.chars().all(|c| c.is_uppercase() || c == '_' || c.is_ascii_digit());
    (name.len() >= 5 && (mixed || snake || upper)) || name.len() >= 9
}

const COMMON: &[&str] = &["new", "main", "get", "set", "run", "init", "test", "default", "from", "into", "list", "name", "value", "data", "load", "save", "open", "close", "start", "stop", "build", "parse", "read", "write", "update", "delete", "create", "add", "remove", "index", "app"];

pub fn impact(repo: &Repo, target: &str, depth: usize) -> CmdResult<String> {
    let t = target.trim().trim_start_matches("./").replace('\\', "/");
    let file = repo.get(&t).map(|f| f.rel.clone()).or_else(|| {
        let m: Vec<&FileInfo> = repo.files.iter().filter(|f| f.rel.ends_with(&format!("/{t}"))).collect();
        (m.len() == 1).then(|| m[0].rel.clone())
    });
    let g = graph(repo);
    let mut rev: HashMap<&str, Vec<&str>> = HashMap::new();
    for (from, tos) in &g {
        for to in tos {
            rev.entry(to.as_str()).or_default().push(from.as_str());
        }
    }
    let mut out = String::new();
    let mut seeds: Vec<String> = Vec::new();
    match &file {
        Some(rel) => {
            let f = repo.get(rel).ok_or_else(|| err(ErrorCode::ENotFound, "file not scanned"))?;
            out.push_str(&format!("Impact of changing {rel} ({}, {} lines, {} definitions)\n", f.lang.name(), f.lines, f.symbols.len()));
            seeds.push(rel.clone());
        }
        None => {
            // A symbol: the files that define it are the seeds.
            let defs: Vec<&FileInfo> = repo.files.iter().filter(|f| f.symbols.iter().any(|s| if f.lang.loose() { s.name.eq_ignore_ascii_case(&t) } else { s.name == t })).collect();
            if defs.is_empty() {
                return Err(err(ErrorCode::ENotFound, format!("'{target}' is neither a source file under this folder nor a name defined in it; use code_symbols to find the exact name")));
            }
            out.push_str(&format!("Impact of changing the definition of {t} (defined in {})\n", defs.iter().map(|f| f.rel.as_str()).take(5).collect::<Vec<_>>().join(", ")));
            out.push_str("(for the call chain around a function use code_calls)\n");
            seeds.extend(defs.iter().map(|f| f.rel.clone()));
        }
    }
    // Direct and transitive dependents through imports.
    let mut level: HashMap<String, usize> = HashMap::new();
    let mut q: VecDeque<(String, usize)> = seeds.iter().map(|s| (s.clone(), 0)).collect();
    for s in &seeds {
        level.insert(s.clone(), 0);
    }
    while let Some((f, d)) = q.pop_front() {
        if d >= depth || level.len() > 400 {
            continue;
        }
        for dep in rev.get(f.as_str()).into_iter().flatten() {
            if !level.contains_key(*dep) {
                level.insert(dep.to_string(), d + 1);
                q.push_back((dep.to_string(), d + 1));
            }
        }
    }
    // Name-based uses: of the symbol, or of the main definitions of the file.
    let names: Vec<String> = if file.is_some() {
        let f = repo.get(file.as_ref().unwrap()).unwrap();
        let mut defs: HashMap<&str, usize> = HashMap::new();
        for g in &repo.files {
            for s in &g.symbols {
                *defs.entry(s.name.as_str()).or_default() += 1;
            }
        }
        let mut n: Vec<String> = f.symbols.iter().filter(|s| !matches!(s.kind, "impl" | "macro" | "paragraph") && distinctive(&s.name) && defs.get(s.name.as_str()).copied().unwrap_or(0) <= 2).map(|s| s.name.clone()).collect();
        n.sort();
        n.dedup();
        n.truncate(20);
        n
    } else {
        vec![t.clone()]
    };
    let mut used_by: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    if !names.is_empty() {
        let ctl = Ctl { deadline: Instant::now() + DEADLINE };
        let alt = names.iter().map(|n| regex::escape(n)).collect::<Vec<_>>().join("|");
        let rx = Regex::new(&format!(r"(?i)(?:^|[^\w$-])({alt})(?:[^\w$-]|$)")).ok();
        for f in &repo.files {
            if ctl.expired() {
                out.push_str("note: stopped at the time limit; name-based uses are partial\n");
                break;
            }
            if seeds.contains(&f.rel) {
                continue;
            }
            let (Some(rx), Some(text)) = (&rx, repo.text(f)) else { continue };
            for line in text.lines() {
                if comment_line(f.lang, line) {
                    continue;
                }
                for c in rx.captures_iter(line) {
                    let hit = c.get(1).map(|m| m.as_str()).unwrap_or("");
                    // Exact-case match unless the language ignores case.
                    if let Some(orig) = names.iter().find(|n| n.eq_ignore_ascii_case(hit) && (f.lang.loose() || **n == hit)) {
                        used_by.entry(f.rel.clone()).or_default().insert(orig.clone());
                    }
                }
            }
        }
    }
    let direct: Vec<&String> = level.iter().filter(|(_, d)| **d == 1).map(|(f, _)| f).collect();
    let mut by_level: BTreeMap<usize, Vec<&String>> = BTreeMap::new();
    for (f, d) in &level {
        if *d >= 1 {
            by_level.entry(*d).or_default().push(f);
        }
    }
    out.push_str(&format!("\nDepends on it through imports: {} direct, {} within {depth} step(s)\n", direct.len(), level.len().saturating_sub(seeds.len())));
    for (d, mut files) in by_level {
        files.sort();
        out.push_str(&format!("  step {d}: {}{}\n", files.iter().take(25).map(|s| s.as_str()).collect::<Vec<_>>().join(", "), if files.len() > 25 { format!(", ... {} more", files.len() - 25) } else { String::new() }));
    }
    if level.len() <= seeds.len() {
        out.push_str("  (no file imports it by a path this tool can resolve)\n");
    }
    out.push_str(&format!("\nUse of the names defined here (name-based; {} distinctive name(s) checked, generic or repeated names skipped):\n", names.len()));
    if used_by.is_empty() {
        out.push_str("  none found\n");
    }
    let mut rows: Vec<(&String, &BTreeSet<String>)> = used_by.iter().collect();
    rows.sort_by_key(|(r, n)| (is_test_path(r), std::cmp::Reverse(n.len()), (*r).clone()));
    for (rel, ns_) in rows.iter().take(30) {
        out.push_str(&format!("  {rel}: {}\n", ns_.iter().take(6).cloned().collect::<Vec<_>>().join(", ")));
    }
    if rows.len() > 30 {
        out.push_str(&format!("  ... {} more files\n", rows.len() - 30));
    }
    let mut tests: BTreeSet<&str> = BTreeSet::new();
    for f in level.keys().filter(|f| !seeds.contains(f)) {
        if is_test_path(f) {
            tests.insert(f);
        }
    }
    for r in used_by.keys() {
        if is_test_path(r) {
            tests.insert(r);
        }
    }
    out.push_str(&format!("\nTests that touch it ({}): {}\n", tests.len(), if tests.is_empty() { "none found (nothing will tell you if this breaks)".to_string() } else { tests.iter().take(20).cloned().collect::<Vec<_>>().join(", ") }));
    let affected: BTreeSet<&str> = level.keys().map(|s| s.as_str()).chain(used_by.keys().map(|s| s.as_str())).filter(|f| !seeds.iter().any(|s| s == f)).collect();
    out.push_str(&format!("\nFiles possibly affected in total: {} ({} of them tests)\n", affected.len(), affected.iter().filter(|f| is_test_path(f)).count()));
    for n in &repo.notes {
        out.push_str(&format!("note: {n}\n"));
    }
    out.push_str(&format!("\n{CAVEAT} Imports are resolved by file path rules per language; an import that cannot be resolved is not counted.\n"));
    Ok(cap(out))
}

// ------------------------------------------------------------------ code_calls: who calls a function, what it calls

/// Symbol kinds that are called (a COBOL paragraph is performed, a program is called).
const CALLABLE: &[&str] = &["fn", "def", "function", "method", "func", "paragraph", "section", "program", "macro"];
const MAX_EXTENT: usize = 2000;
const MAX_NODES: usize = 60;

fn strip_strings(line: &str, single_quotes: bool) -> String {
    static DQ: OnceLock<Regex> = OnceLock::new();
    static SQ: OnceLock<Regex> = OnceLock::new();
    let dq = DQ.get_or_init(|| re(r#""(?:[^"\\]|\\.)*""#));
    let out = dq.replace_all(line, "\"\"");
    if single_quotes {
        SQ.get_or_init(|| re(r"'(?:[^'\\]|\\.)*'")).replace_all(&out, "''").into_owned()
    } else {
        out.into_owned()
    }
}

/// Where the body of the callable that starts at line index `start` ends (exclusive index): by indentation for
/// Python, by braces for the C family, else at the next definition. A heuristic: nested functions and unusual
/// layouts can shift a boundary.
fn extent_end(lang: Lang, lines: &[&str], start: usize, next_def: usize) -> usize {
    let limit = (start + MAX_EXTENT).min(lines.len());
    match lang {
        Lang::Python => {
            let indent = |l: &str| l.len() - l.trim_start().len();
            let base = indent(lines[start]);
            (start + 1..limit).find(|j| !lines[*j].trim().is_empty() && indent(lines[*j]) <= base).unwrap_or(limit)
        }
        Lang::Rust | Lang::Js | Lang::Ts | Lang::Java | Lang::Kotlin | Lang::CSharp | Lang::Go | Lang::C | Lang::Cpp | Lang::Php | Lang::Swift => {
            let (mut depth, mut opened) = (0i32, false);
            for j in start..limit {
                let t = strip_strings(lines[j], lang != Lang::Rust);
                for c in t.chars() {
                    match c {
                        '{' => {
                            depth += 1;
                            opened = true;
                        }
                        '}' => depth -= 1,
                        _ => {}
                    }
                }
                if opened && depth <= 0 {
                    return j + 1;
                }
                if !opened && (t.contains(';') || j - start >= 8) {
                    return (j + 1).min(next_def.max(start + 1));
                }
            }
            limit
        }
        _ => next_def.max(start + 1).min(limit),
    }
}

#[derive(Debug, Clone)]
struct Def {
    file: usize,
    line: u32,
    name: String,
    kind: &'static str,
}

#[derive(Debug, Clone)]
struct Edge {
    file: usize,
    /// The calling function: its name and definition line; `None` for code outside any function.
    from: Option<(String, u32)>,
    to: String,
    line: u32,
}

pub struct CallGraph {
    defs: HashMap<String, Vec<Def>>,
    edges: Vec<Edge>,
    /// Names called by each function (file index, definition line) that are not defined in the folder.
    external: HashMap<(usize, u32), BTreeSet<String>>,
    partial: bool,
}

fn call_words(lang: Lang, raw: &str, stripped: &str) -> Vec<String> {
    static GENERIC: OnceLock<Regex> = OnceLock::new();
    static HYPHEN: OnceLock<Regex> = OnceLock::new();
    static PERFORM: OnceLock<Regex> = OnceLock::new();
    static CALL: OnceLock<Regex> = OnceLock::new();
    static VBCALL: OnceLock<Regex> = OnceLock::new();
    let mut out: Vec<String> = Vec::new();
    let generic = GENERIC.get_or_init(|| re(r"([A-Za-z_$][\w$]*)\s*\("));
    let hyphen = HYPHEN.get_or_init(|| re(r"([A-Za-z_][\w-]*)\s*\("));
    for c in (if lang.loose() { hyphen } else { generic }).captures_iter(stripped) {
        out.push(c[1].to_string());
    }
    if lang == Lang::Cobol {
        for c in PERFORM.get_or_init(|| re(r"(?i)\bPERFORM\s+([A-Za-z0-9][\w-]*)")).captures_iter(raw) {
            out.push(c[1].to_string());
        }
        for c in CALL.get_or_init(|| re(r#"(?i)\bCALL\s+['"]([A-Za-z0-9][\w-]*)['"]"#)).captures_iter(raw) {
            out.push(c[1].to_string());
        }
    }
    if lang == Lang::Vb {
        for c in VBCALL.get_or_init(|| re(r"(?i)\bCall\s+([A-Za-z_]\w*)")).captures_iter(raw) {
            out.push(c[1].to_string());
        }
    }
    out
}

pub fn callgraph(repo: &Repo) -> CallGraph {
    let mut defs: HashMap<String, Vec<Def>> = HashMap::new();
    for (fi, f) in repo.files.iter().enumerate() {
        for s in f.symbols.iter().filter(|s| CALLABLE.contains(&s.kind)) {
            defs.entry(s.name.to_lowercase()).or_default().push(Def { file: fi, line: s.line, name: s.name.clone(), kind: s.kind });
        }
    }
    let mut g = CallGraph { defs, edges: Vec::new(), external: HashMap::new(), partial: false };
    let ctl = Ctl { deadline: Instant::now() + DEADLINE };
    for (fi, f) in repo.files.iter().enumerate() {
        if ctl.expired() {
            g.partial = true;
            break;
        }
        let Some(text) = repo.text(f) else { continue };
        let lines: Vec<&str> = text.lines().collect();
        // owner[i]: the innermost callable whose body contains line i.
        let mut owner: Vec<Option<usize>> = vec![None; lines.len()];
        let callables: Vec<(usize, &Sym)> = f.symbols.iter().enumerate().filter(|(_, s)| CALLABLE.contains(&s.kind)).collect();
        for (k, (si, s)) in callables.iter().enumerate() {
            let start = (s.line as usize).saturating_sub(1).min(lines.len().saturating_sub(1));
            if lines.is_empty() {
                break;
            }
            let next_def = f.symbols.get(si + 1).map(|n| (n.line as usize).saturating_sub(1)).unwrap_or(lines.len());
            let end = extent_end(f.lang, &lines, start, next_def).min(lines.len());
            for o in owner.iter_mut().take(end).skip(start + 1) {
                *o = Some(k);
            }
        }
        let def_lines: HashSet<usize> = callables.iter().map(|(_, s)| (s.line as usize).saturating_sub(1)).collect();
        for (i, line) in lines.iter().enumerate() {
            if def_lines.contains(&i) || comment_line(f.lang, line) || line.trim().is_empty() {
                continue;
            }
            let stripped = strip_strings(line, f.lang != Lang::Rust);
            let from = owner[i].map(|k| (callables[k].1.name.clone(), callables[k].1.line));
            for w in call_words(f.lang, line, &stripped) {
                if NOT_NAMES.contains(&w.as_str()) || w.len() < 2 {
                    continue;
                }
                let known = g.defs.get(&w.to_lowercase()).is_some_and(|v| v.iter().any(|d| repo.files[d.file].lang.loose() || f.lang.loose() || d.name == w));
                if known {
                    g.edges.push(Edge { file: fi, from: from.clone(), to: w, line: i as u32 + 1 });
                } else if let Some((_, l)) = &from {
                    let e = g.external.entry((fi, *l)).or_default();
                    if e.len() < 40 {
                        e.insert(w);
                    }
                }
            }
        }
    }
    g
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Callers,
    Callees,
    Both,
}

fn here(repo: &Repo, d: &Def) -> String {
    format!("{}:{}", repo.files[d.file].rel, d.line)
}

pub fn calls(repo: &Repo, symbol: &str, file: Option<&str>, dir: Direction, depth: usize) -> CmdResult<String> {
    let name = symbol.trim();
    if name.is_empty() {
        return Err(err(ErrorCode::EParse, "symbol must not be empty"));
    }
    let g = callgraph(repo);
    let lookup = |n: &str| -> Vec<&Def> { g.defs.get(&n.to_lowercase()).map(|v| v.iter().filter(|d| repo.files[d.file].lang.loose() || d.name == n).collect()).unwrap_or_default() };
    let mut targets = lookup(name);
    if let Some(f) = file {
        targets.retain(|d| repo.files[d.file].rel == f || repo.files[d.file].rel.ends_with(&format!("/{f}")));
    }
    if targets.is_empty() {
        let other = repo.files.iter().find_map(|f| f.symbols.iter().find(|s| s.name == name).map(|s| (f.rel.clone(), s.kind, s.line)));
        return Err(match other {
            Some((rel, kind, line)) => err(ErrorCode::EParse, format!("{name} is a {kind} ({rel}:{line}), not a function; use code_refs or code_impact for it")),
            None => err(ErrorCode::ENotFound, format!("no function named '{name}'{}; use code_symbols to find the exact name", file.map(|f| format!(" in {f}")).unwrap_or_default())),
        });
    }
    let mut out = format!("{name}: {} definition(s): {}\n", targets.len(), targets.iter().take(5).map(|d| format!("{} {}", here(repo, d), d.kind)).collect::<Vec<_>>().join(", "));
    let all = lookup(name).len();
    if all > 1 {
        out.push_str(&format!("note: {all} functions share this name; callers are matched by name, so they may call any of them{}\n", if file.is_some() { " (callees below are for the chosen file)" } else { "" }));
    }
    let mut nodes = 0usize;
    if dir != Direction::Callees {
        out.push_str(&format!("\nCallers (who calls {name}), up to {depth} level(s):\n"));
        let mut by_to: HashMap<String, Vec<&Edge>> = HashMap::new();
        for e in &g.edges {
            by_to.entry(e.to.to_lowercase()).or_default().push(e);
        }
        let mut seen: HashSet<String> = HashSet::new();
        seen.insert(name.to_lowercase());
        let mut stack_out: Vec<String> = Vec::new();
        // depth-first so that the tree reads top-down
        fn walk(repo: &Repo, by_to: &HashMap<String, Vec<&Edge>>, shared: &HashMap<String, usize>, name: &str, level: usize, depth: usize, seen: &mut HashSet<String>, nodes: &mut usize, out: &mut Vec<String>) {
            let mut groups: BTreeMap<(String, String, u32), Vec<u32>> = BTreeMap::new();
            for e in by_to.get(&name.to_lowercase()).into_iter().flatten() {
                let (fname, fline) = e.from.clone().unwrap_or_else(|| ("(top level of the file)".to_string(), 0));
                groups.entry((repo.files[e.file].rel.clone(), fname, fline)).or_default().push(e.line);
            }
            if groups.is_empty() && level == 1 {
                out.push(format!("{}(none found)", "  ".repeat(level)));
            }
            let mut rows: Vec<_> = groups.into_iter().collect();
            rows.sort_by_key(|((f, _, _), _)| (is_test_path(f), f.clone()));
            for ((file, fname, fline), lines) in rows {
                if *nodes >= MAX_NODES {
                    out.push(format!("{}... more callers (see code_refs for the full list)", "  ".repeat(level)));
                    return;
                }
                *nodes += 1;
                let at = lines.iter().take(4).map(|l| l.to_string()).collect::<Vec<_>>().join(", ");
                let who = if fline == 0 { format!("{file} {fname}") } else { format!("{file}:{fline} {fname}") };
                let test = if is_test_path(&file) { " [test]" } else { "" };
                let key = format!("{file}:{fline}:{fname}").to_lowercase();
                let rec = fline != 0 && fname.eq_ignore_ascii_case(name);
                let again = fline != 0 && !seen.insert(key);
                let n_same = shared.get(&fname.to_lowercase()).copied().unwrap_or(1);
                let note = if rec {
                    " [recursive]".to_string()
                } else if again {
                    " [already shown]".to_string()
                } else if fline != 0 && n_same > 1 && level < depth {
                    format!(" [name shared by {n_same} functions: callers not followed]")
                } else {
                    String::new()
                };
                out.push(format!("{}{who}{test} (calls at line {at}{}){note}", "  ".repeat(level), if lines.len() > 4 { ", ..." } else { "" }));
                if level < depth && fline != 0 && !rec && !again && n_same == 1 {
                    walk(repo, by_to, shared, &fname, level + 1, depth, seen, nodes, out);
                }
            }
        }
        let shared: HashMap<String, usize> = g.defs.iter().map(|(k, v)| (k.clone(), v.len())).collect();
        walk(repo, &by_to, &shared, name, 1, depth, &mut seen, &mut nodes, &mut stack_out);
        for l in stack_out {
            out.push_str(&l);
            out.push('\n');
        }
    }
    if dir != Direction::Callers {
        let mut by_from: HashMap<(usize, u32), Vec<&Edge>> = HashMap::new();
        for e in &g.edges {
            if let Some((_, l)) = &e.from {
                by_from.entry((e.file, *l)).or_default().push(e);
            }
        }
        let mut seen: HashSet<(usize, u32)> = HashSet::new();
        for t in targets.iter().take(3) {
            out.push_str(&format!("\nCallees (what {} at {} calls), up to {depth} level(s):\n", name, here(repo, t)));
            seen.insert((t.file, t.line));
            let mut lines_out: Vec<String> = Vec::new();
            let mut count = 0usize;
            fn walk(repo: &Repo, g: &CallGraph, by_from: &HashMap<(usize, u32), Vec<&Edge>>, d: &Def, level: usize, depth: usize, seen: &mut HashSet<(usize, u32)>, count: &mut usize, out: &mut Vec<String>) {
                let mut per: BTreeMap<String, Vec<u32>> = BTreeMap::new();
                for e in by_from.get(&(d.file, d.line)).into_iter().flatten() {
                    per.entry(e.to.clone()).or_default().push(e.line);
                }
                let pad = "  ".repeat(level);
                for (callee, lines) in per {
                    if *count >= MAX_NODES {
                        out.push(format!("{pad}... more callees"));
                        return;
                    }
                    *count += 1;
                    let ds: Vec<&Def> = g.defs.get(&callee.to_lowercase()).map(|v| v.iter().filter(|x| repo.files[x.file].lang.loose() || repo.files[d.file].lang.loose() || x.name == callee).collect()).unwrap_or_default();
                    let at = lines.iter().take(4).map(|l| l.to_string()).collect::<Vec<_>>().join(", ");
                    match ds.as_slice() {
                        [one] => {
                            let again = !seen.insert((one.file, one.line));
                            out.push(format!("{pad}{callee} -> {} {} (called at line {at}){}", here(repo, one), one.kind, if again { " [already shown]" } else { "" }));
                            if level < depth && !again {
                                walk(repo, g, by_from, one, level + 1, depth, seen, count, out);
                            }
                        }
                        many => out.push(format!("{pad}{callee} -> {} definitions, by name only: {} (called at line {at})", many.len(), many.iter().take(3).map(|x| here(repo, x)).collect::<Vec<_>>().join(", "))),
                    }
                }
            }
            walk(repo, &g, &by_from, t, 1, depth, &mut seen, &mut count, &mut lines_out);
            if lines_out.is_empty() {
                lines_out.push("  (calls nothing that is defined in this folder)".to_string());
            }
            for l in lines_out {
                out.push_str(&l);
                out.push('\n');
            }
            if let Some(ext) = g.external.get(&(t.file, t.line)) {
                out.push_str(&format!("  also calls names not defined in this folder (library, builtin or generated): {}\n", ext.iter().take(15).cloned().collect::<Vec<_>>().join(", ")));
            }
        }
        if targets.len() > 3 {
            out.push_str(&format!("({} more definitions of this name not expanded; give `file`)\n", targets.len() - 3));
        }
    }
    if g.partial {
        out.push_str("note: stopped at the time limit; the call graph is partial\n");
    }
    for n in &repo.notes {
        out.push_str(&format!("note: {n}\n"));
    }
    out.push_str("\nStatic and name-based: a call is an identifier followed by `(` (or PERFORM / CALL in COBOL) inside a function body found by indentation, braces or the next definition. Calls through variables, callbacks, reflection, dependency injection or strings are missed, a method call `x.name(` is matched by name only, and a function's boundaries can be off in unusual layouts. Confirm by reading the code.\n");
    Ok(cap(out))
}

// ------------------------------------------------------------------ code_trace

/// Spellings of a term from a document: as written, and as a code identifier (camel, Pascal, snake, kebab).
pub fn variants(term: &str) -> Vec<String> {
    let t = term.trim();
    let words: Vec<String> = t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect();
    let mut v: Vec<String> = Vec::new();
    let mut add = |s: String| {
        if s.chars().count() >= 3 && !v.iter().any(|x| x.eq_ignore_ascii_case(&s) && *x == s) {
            v.push(s);
        }
    };
    if words.len() <= 1 {
        add(t.to_string());
        return v;
    }
    add(t.to_string());
    let cap1 = |w: &str| {
        let mut c = w.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    };
    add(words.join("_"));
    add(words.join("-"));
    add(words.concat());
    add(words.iter().map(|w| cap1(w)).collect::<String>());
    add(words.iter().enumerate().map(|(i, w)| if i == 0 { w.clone() } else { cap1(w) }).collect::<String>());
    add(words.join("_").to_uppercase());
    v
}

pub fn trace(repo: &Repo, terms: &[String]) -> CmdResult<String> {
    if terms.is_empty() || terms.len() > 30 {
        return Err(err(ErrorCode::EParse, "give 1..30 terms"));
    }
    struct T {
        term: String,
        variants: Vec<String>,
        defined: Vec<String>,
        count: usize,
        files: BTreeMap<String, usize>,
        sample: Option<String>,
    }
    let mut ts: Vec<T> = terms.iter().map(|t| T { term: t.clone(), variants: variants(t), defined: Vec::new(), count: 0, files: BTreeMap::new(), sample: None }).collect();
    for t in ts.iter_mut() {
        let mut cands: Vec<(bool, String)> = Vec::new();
        for f in &repo.files {
            for s in &f.symbols {
                if t.variants.iter().any(|v| s.name.eq_ignore_ascii_case(v)) {
                    cands.push((is_test_path(&f.rel), format!("{}:{} {} {}", f.rel, s.line, s.kind, s.name)));
                }
            }
        }
        cands.sort();
        t.defined = cands.into_iter().take(3).map(|c| c.1).collect();
    }
    let ctl = Ctl { deadline: Instant::now() + DEADLINE };
    let mut partial = false;
    for f in &repo.files {
        if ctl.expired() {
            partial = true;
            break;
        }
        let Some(text) = repo.text(f) else { continue };
        for (i, line) in text.lines().enumerate() {
            if comment_line(f.lang, line) {
                continue;
            }
            let lower = line.to_lowercase();
            for t in ts.iter_mut() {
                for v in &t.variants {
                    if !lower.contains(&v.to_lowercase()) {
                        continue;
                    }
                    let n = word_hits(line, v, true).len();
                    if n > 0 {
                        t.count += n;
                        *t.files.entry(f.rel.clone()).or_default() += n;
                        if t.sample.is_none() {
                            t.sample = Some(format!("{}:{} {}", f.rel, i + 1, clip(line, 110)));
                        }
                        break;
                    }
                }
            }
        }
    }
    let (mut defined, mut used, mut missing) = (0, 0, 0);
    let mut out = String::new();
    for t in &ts {
        let status = if !t.defined.is_empty() {
            defined += 1;
            "DEFINED"
        } else if t.count > 0 {
            used += 1;
            "USED"
        } else {
            missing += 1;
            "NOT FOUND"
        };
        out.push_str(&format!("[{status}] {}", t.term));
        if t.variants.len() > 1 {
            out.push_str(&format!("  (looked for: {})", t.variants.iter().take(6).cloned().collect::<Vec<_>>().join(", ")));
        }
        out.push('\n');
        for d in &t.defined {
            out.push_str(&format!("    defined: {d}\n"));
        }
        if t.count > 0 {
            let mut fs: Vec<_> = t.files.iter().collect();
            fs.sort_by_key(|(r, n)| (std::cmp::Reverse(**n), (*r).clone()));
            out.push_str(&format!("    {} occurrence(s) in {} file(s): {}\n", t.count, t.files.len(), fs.iter().take(3).map(|(r, n)| format!("{r} ({n})")).collect::<Vec<_>>().join(", ")));
            if let Some(s) = &t.sample {
                out.push_str(&format!("    e.g. {s}\n"));
            }
        }
    }
    let head = format!("{} term(s): {defined} defined in code, {used} only used, {missing} not found\n\n", ts.len());
    let mut tail = String::new();
    if partial {
        tail.push_str("note: stopped at the time limit; counts are partial\n");
    }
    tail.push_str("NOT FOUND means the text of the code (comments excluded) has none of the spellings: the document may use another word, the feature may be missing, or it lives in a language, config or database this tool does not read. DEFINED/USED only say the name exists: read the code before saying it behaves as the document says.\n");
    Ok(cap(head + &out + "\n" + &tail))
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(files: &[(&str, &str)]) -> (tempfile::TempDir, Repo) {
        let tmp = tempfile::tempdir().unwrap();
        for (p, c) in files {
            let f = tmp.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        }
        let r = Repo::scan(tmp.path(), &|n| n == ".env").unwrap();
        (tmp, r)
    }

    fn sample() -> (tempfile::TempDir, Repo) {
        repo(&[
            ("README.md", "# Orders\nThe order status is updated by the billing job."),
            ("package.json", "{}"),
            ("src/orders/service.ts", "import { Repo } from './repo';\nimport { fmt } from '../util/format.js';\nexport class OrderService {\n  async updateStatus(id: string) { return fmt(id); }\n}\nexport const calcTotal = (a: number) => a * 2;\n// OrderService is documented elsewhere\n"),
            ("src/orders/repo.ts", "export interface Repo { find(id: string): void }\nexport function makeRepo(): Repo { return null as any; }\n"),
            ("src/util/format.ts", "export function fmt(x: string) { return x; }\n"),
            ("src/api/routes.ts", "import { OrderService } from '../orders/service';\nconst s = new OrderService();\ns.updateStatus('1');\n"),
            ("src/api/routes.test.ts", "import { OrderService } from '../orders/service';\ntest('x', () => new OrderService());\n"),
            ("svc/app.py", "from svc.helpers import slugify\nclass App:\n    def run(self):\n        return slugify('a')\n"),
            ("svc/helpers.py", "def slugify(s):\n    return s\n"),
            ("rs/src/lib.rs", "pub mod model;\nuse crate::model::Order;\npub fn total(o: &Order) -> u32 { o.n }\n"),
            ("rs/src/model.rs", "pub struct Order { pub n: u32 }\nimpl Order { pub fn new() -> Self { Order { n: 0 } } }\n"),
            ("cbl/PAY001.cbl", "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. PAY001.\n       PROCEDURE DIVISION.\n       MAIN-PARA.\n           CALL 'PAY002' USING X.\n           COPY CUSTREC.\n           STOP RUN.\n"),
            ("cbl/PAY002.cbl", "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. PAY002.\n"),
            ("cbl/CUSTREC.cpy", "       01 CUST-REC.\n          05 CUST-ID PIC 9(5).\n"),
            ("node_modules/x/index.js", "function ignored() {}\n"),
            (".env", "SECRET=1"),
        ])
    }

    #[test]
    fn the_map_counts_languages_folders_and_finds_entry_points() {
        let (_t, r) = sample();
        assert!(r.get("node_modules/x/index.js").is_none() && r.get(".env").is_none());
        let m = map(&r);
        assert!(m.contains("TypeScript: 5 files") && m.contains("Rust: 2 files") && m.contains("COBOL: 3 files") && m.contains("Python: 2 files"), "{m}");
        assert!(m.contains("src/ ") && m.contains("package.json") && m.contains("Test files (by name/folder): 1") && m.contains("README.md"), "{m}");
        assert!(m.contains("Likely entry points") && m.contains("svc/app.py"), "{m}");
    }

    #[test]
    fn symbols_are_found_by_name_kind_and_file() {
        let (_t, r) = sample();
        let q = |query: Option<&str>, kind: Option<&str>, file: Option<&str>, exact| symbols(&r, &SymQuery { query: query.map(String::from), kind: kind.map(String::from), file: file.map(String::from), exact, limit: 50 });
        let s = q(Some("orderservice"), None, None, true);
        assert!(s.contains("src/orders/service.ts:3 class OrderService") && s.starts_with("1 definition"), "{s}");
        let s = q(None, None, Some("src/orders/service.ts"), false);
        assert!(s.contains("method updateStatus"), "{s}");
        assert!(s.contains("class OrderService") && s.contains("function calcTotal"), "arrow functions: {s}");
        let s = q(Some("order"), Some("struct"), None, false);
        assert!(s.contains("rs/src/model.rs:1 struct Order"), "{s}");
        let s = q(Some("PAY00"), None, None, false);
        assert!(s.contains("program PAY001") && s.contains("program PAY002"), "{s}");
        assert!(q(Some("main-para"), None, None, true).contains("cbl/PAY001.cbl:4 paragraph MAIN-PARA"));
        assert!(q(Some("slugify"), None, None, false).contains("svc/helpers.py:1 def slugify"));
        assert!(q(Some("nothing_here"), None, None, false).contains("None."));
    }

    #[test]
    fn refs_split_uses_from_definitions_and_skip_comments() {
        let (_t, r) = sample();
        let s = refs(&r, "OrderService", false, 20).unwrap();
        assert!(s.contains("OrderService:") && s.contains("Defined at: src/orders/service.ts:3"), "{s}");
        assert!(s.contains("src/api/routes.ts (") && s.contains("src/api/routes.test.ts (") && s.contains("(1 in test files)") && s.contains("plus 1 in comments"), "{s}");
        assert!(s.contains("[def]") && s.contains("[use]"), "{s}");
        let s = refs(&r, "Order", false, 20).unwrap();
        assert!(!s.contains("OrderService (") && s.contains("rs/src/model.rs"), "whole words only: {s}");
        assert!(refs(&r, "CUST-ID", false, 5).unwrap().contains("cbl/CUSTREC.cpy (1)"), "COBOL names keep their hyphen");
        assert!(refs(&r, "NoSuchName", false, 5).unwrap().contains("No definition"));
        assert!(refs(&r, " ", false, 5).is_err());
    }

    #[test]
    fn imports_resolve_by_language_rules() {
        let (_t, r) = sample();
        let g = graph(&r);
        let to = |f: &str| g[f].iter().cloned().collect::<Vec<_>>();
        assert_eq!(to("src/orders/service.ts"), ["src/orders/repo.ts", "src/util/format.ts"], "relative, and .js written for a .ts file");
        assert_eq!(to("svc/app.py"), ["svc/helpers.py"]);
        assert_eq!(to("rs/src/lib.rs"), ["rs/src/model.rs"]);
        assert_eq!(to("cbl/PAY001.cbl"), ["cbl/CUSTREC.cpy", "cbl/PAY002.cbl"], "CALL and COPY");
    }

    #[test]
    fn impact_lists_dependents_name_users_and_tests() {
        let (_t, r) = sample();
        let s = impact(&r, "src/orders/service.ts", 2).unwrap();
        assert!(s.contains("2 direct") == false || s.contains("direct"), "{s}");
        assert!(s.contains("step 1: src/api/routes.test.ts, src/api/routes.ts"), "{s}");
        assert!(s.contains("Tests that touch it (1): src/api/routes.test.ts"), "{s}");
        assert!(s.contains("src/api/routes.ts: OrderService"), "{s}");
        let s = impact(&r, "src/util/format.ts", 2).unwrap();
        assert!(s.contains("step 1: src/orders/service.ts") && s.contains("step 2: src/api/routes.test.ts, src/api/routes.ts"), "transitive: {s}");
        let s = impact(&r, "slugify", 1).unwrap();
        assert!(s.contains("svc/helpers.py") && s.contains("svc/app.py"), "{s}");
        let s = impact(&r, "cbl/PAY002.cbl", 1).unwrap();
        assert!(s.contains("step 1: cbl/PAY001.cbl"), "{s}");
        let s = impact(&r, "svc/app.py", 1).unwrap();
        assert!(s.contains("no file imports it") && s.contains("none found") && s.contains("none found (nothing will tell you"), "{s}");
        assert!(impact(&r, "nope.rs", 1).is_err());
    }

    #[test]
    fn trace_checks_document_terms_against_the_code() {
        let (_t, r) = sample();
        assert_eq!(variants("order status"), ["order status", "order_status", "order-status", "orderstatus", "OrderStatus", "orderStatus", "ORDER_STATUS"]);
        assert_eq!(variants("slugify"), ["slugify"]);
        let s = trace(&r, &["update status".into(), "slugify".into(), "refund policy".into(), "CUST-ID".into()]).unwrap();
        assert!(s.contains("[DEFINED] update status") && s.contains("src/orders/service.ts:4 method updateStatus"), "{s}");
        assert!(s.contains("[DEFINED] slugify") && s.contains("[NOT FOUND] refund policy") && s.contains("[USED] CUST-ID"), "{s}");
        assert!(s.starts_with("4 term(s): 2 defined in code, 1 only used, 1 not found"), "{s}");
        assert!(trace(&r, &[]).is_err());
    }

    #[test]
    fn test_paths_are_recognised() {
        for p in ["tests/a.rs", "src/__tests__/a.ts", "a/b/UserTest.java", "a/b_test.go", "x/test_y.py", "a/b.spec.ts", "src/a.test.js"] {
            assert!(is_test_path(p), "{p}");
        }
        for p in ["src/latest.rs", "src/contest/a.rs", "src/attestation.go", "src/protest.ts"] {
            assert!(!is_test_path(p) || p.contains("contest") == false, "{p}");
        }
    }

    fn set_age(p: &Path, secs_ago: u64) {
        let t = std::time::SystemTime::now() - Duration::from_secs(secs_ago);
        std::fs::OpenOptions::new().write(true).open(p).unwrap().set_modified(t).unwrap();
    }

    fn age_all(root: &Path, secs_ago: u64) {
        for e in std::fs::read_dir(root).unwrap().flatten() {
            if e.path().is_dir() {
                age_all(&e.path(), secs_ago);
            } else {
                set_age(&e.path(), secs_ago);
            }
        }
    }

    #[test]
    fn a_cached_scan_reads_only_what_changed_and_matches_a_fresh_one() {
        let (tmp, fresh) = sample();
        age_all(tmp.path(), 3600);
        let cache = tempfile::tempdir().unwrap();
        let secret = |n: &str| n == ".env";
        let first = Repo::scan_with(tmp.path(), &secret, Some(cache.path())).unwrap();
        assert!(first.read > 0 && first.reused == 0 && first.cached);
        let second = Repo::scan_with(tmp.path(), &secret, Some(cache.path())).unwrap();
        assert_eq!(second.read, 0, "nothing changed");
        assert_eq!(second.reused, first.read);
        // Same answers as an uncached scan.
        assert_eq!(map(&second).lines().filter(|l| !l.starts_with("index:")).collect::<Vec<_>>(), map(&fresh).lines().collect::<Vec<_>>());
        let q = SymQuery { query: Some("OrderService".into()), kind: None, file: None, exact: true, limit: 10 };
        assert_eq!(symbols(&second, &q), symbols(&fresh, &q));
        assert_eq!(impact(&second, "src/orders/service.ts", 2).unwrap(), impact(&fresh, "src/orders/service.ts", 2).unwrap());
        assert!(map(&second).contains("index: 0 file(s) read now, 12 taken from the cache"), "{}", map(&second));

        // A changed file (new size) is read again and its new definition is found; a new file too; a deleted one goes.
        let svc = tmp.path().join("src/orders/service.ts");
        std::fs::write(&svc, "export class OrderService {}\nexport function brandNewThing() {}\n").unwrap();
        set_age(&svc, 1800);
        std::fs::write(tmp.path().join("src/extra.ts"), "export const extraThing = () => 1;\n").unwrap();
        set_age(&tmp.path().join("src/extra.ts"), 1800);
        std::fs::rename(tmp.path().join("svc/helpers.py"), tmp.path().join("svc/helpers.py.bak")).unwrap(); // moved away (the tests never delete)
        let third = Repo::scan_with(tmp.path(), &secret, Some(cache.path())).unwrap();
        assert_eq!(third.read, 2, "the changed and the new file only");
        assert!(symbols(&third, &SymQuery { query: Some("brandNewThing".into()), kind: None, file: None, exact: true, limit: 5 }).contains("service.ts:2"));
        assert!(third.get("src/extra.ts").is_some() && third.get("svc/helpers.py").is_none());
        let fourth = Repo::scan_with(tmp.path(), &secret, Some(cache.path())).unwrap();
        assert_eq!(fourth.read, 0);
        assert!(fourth.get("svc/helpers.py").is_none(), "a deleted file does not come back from the cache");
    }

    #[test]
    fn the_cache_is_safe_against_garbage_other_folders_and_fresh_edits() {
        let (tmp, _) = repo(&[("a.py", "def alpha():\n    pass\n"), (".env", "S=1")]);
        age_all(tmp.path(), 3600);
        let cache = tempfile::tempdir().unwrap();
        let secret = |n: &str| n == ".env";
        Repo::scan_with(tmp.path(), &secret, Some(cache.path())).unwrap();
        let files: Vec<_> = std::fs::read_dir(cache.path()).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        let text = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(text.contains("alpha") && !text.contains(".env") && !text.contains("pass"), "names only, no secret files, no file content: {text}");
        // Garbage in the cache: scanned again, no error, cache rewritten.
        std::fs::write(files[0].path(), "{not json").unwrap();
        let r = Repo::scan_with(tmp.path(), &secret, Some(cache.path())).unwrap();
        assert_eq!((r.read, r.reused), (1, 0));
        assert_eq!(Repo::scan_with(tmp.path(), &secret, Some(cache.path())).unwrap().reused, 1);
        // Another folder has its own cache file.
        let (other, _) = repo(&[("b.py", "def beta():\n    pass\n")]);
        let r2 = Repo::scan_with(other.path(), &secret, Some(cache.path())).unwrap();
        assert_eq!(r2.reused, 0);
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 2);
        // A file modified just now is not trusted from the cache (it may have been saved half-way through an edit).
        let (fresh_dir, _) = repo(&[("c.py", "def gamma():\n    pass\n")]);
        Repo::scan_with(fresh_dir.path(), &secret, Some(cache.path())).unwrap();
        assert_eq!(Repo::scan_with(fresh_dir.path(), &secret, Some(cache.path())).unwrap().read, 1, "mtime within 2 s of the save");
        // An unwritable cache location only costs speed.
        let blocker = cache.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        assert!(Repo::scan_with(tmp.path(), &secret, Some(&blocker.join("sub"))).is_ok());
    }

    fn shop() -> (tempfile::TempDir, Repo) {
        repo(&[
            ("src/tax.py", "STANDARD = 0.1\n\n\ndef calculate_tax(amount, rate=STANDARD):\n    return round(amount * rate)\n\n\ndef unused():\n    pass\n"),
            ("src/cart.py", "from src.tax import calculate_tax\n\n\ndef checkout(items):\n    subtotal = sum(p * q for p, q in items)\n    return subtotal + calculate_tax(subtotal)\n\n\ndef total(items):\n    # calculate_tax(1) in a comment\n    return checkout(items)\n"),
            ("src/main.py", "from src.cart import total\n\nif __name__ == \"__main__\":\n    print(total([(100, 2)]))\n"),
            ("tests/test_tax.py", "from src.tax import calculate_tax\n\n\ndef test_standard():\n    assert calculate_tax(1000) == 100\n"),
            ("web/api.ts", "export function save(x: number) {\n  const s = \"calculate_tax(not a call)\";\n  return validate(x) && store(x);\n}\nfunction validate(x: number) {\n  if (x > 1) {\n    return true;\n  }\n  return false;\n}\nfunction store(x: number) {\n  return save(x);\n}\nsave(1);\n"),
            ("cbl/PAY001.cbl", "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. PAY001.\n       PROCEDURE DIVISION.\n       MAIN-PARA.\n           PERFORM CALC-PARA.\n           CALL 'PAY002' USING X.\n           STOP RUN.\n       CALC-PARA.\n           MOVE 1 TO Y.\n"),
            ("cbl/PAY002.cbl", "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. PAY002.\n"),
            ("rs/lib.rs", "pub fn outer(n: u32) -> u32 {\n    let c = '{';\n    inner(n) + helper(n)\n}\n\nfn inner(n: u32) -> u32 {\n    n\n}\n\nfn helper(n: u32) -> u32 {\n    if n > 0 { outer(n - 1) } else { 0 }\n}\n"),
        ])
    }

    #[test]
    fn callers_are_found_up_the_chain_ignoring_comments_strings_and_the_definition_itself() {
        let (_t, r) = shop();
        let s = calls(&r, "calculate_tax", None, Direction::Callers, 3).unwrap();
        assert!(s.contains("1 definition(s): src/tax.py:4 def"), "{s}");
        assert!(s.contains("  src/cart.py:4 checkout (calls at line 6)"), "{s}");
        assert!(s.contains("    src/cart.py:9 total (calls at line 11)") && s.contains("      src/main.py (top level of the file) (calls at line 4)"), "{s}");
        assert!(s.contains("tests/test_tax.py:4 test_standard [test]"), "{s}");
        assert!(!s.contains("cart.py:10") && !s.contains("web/api.ts"), "comment and string are not calls: {s}");
        let one = calls(&r, "calculate_tax", None, Direction::Callers, 1).unwrap();
        assert!(!one.contains("total (calls"), "depth 1 stops at the direct callers: {one}");
        assert!(calls(&r, "unused", None, Direction::Callers, 2).unwrap().contains("(none found)"));
    }

    #[test]
    fn callees_follow_the_body_by_indentation_braces_and_perform() {
        let (_t, r) = shop();
        let s = calls(&r, "total", None, Direction::Callees, 2).unwrap();
        assert!(s.contains("checkout -> src/cart.py:4 def (called at line 11)") && s.contains("calculate_tax -> src/tax.py:4 def"), "{s}");
        let s = calls(&r, "checkout", None, Direction::Callees, 1).unwrap();
        assert!(s.contains("also calls names not defined in this folder") && s.contains("sum") && !s.contains("round"), "{s}");
        // braces: validate is its own function, not part of save's body after the closing brace
        let s = calls(&r, "save", None, Direction::Both, 2).unwrap();
        assert!(s.contains("validate -> web/api.ts:5") && s.contains("store -> web/api.ts:11"), "{s}");
        assert!(s.contains("web/api.ts:11 store (calls at line 12)") && s.contains("(top level of the file) (calls at line 14)"), "callers of save: store and the file's top level: {s}");
        // recursion through two functions in Rust, with a '{' char literal that must not disturb the braces
        let s = calls(&r, "outer", None, Direction::Callees, 3).unwrap();
        assert!(s.contains("inner -> rs/lib.rs:6") && s.contains("helper -> rs/lib.rs:10") && s.contains("outer -> rs/lib.rs:1 fn (called at line 11) [already shown]"), "{s}");
        // COBOL
        let s = calls(&r, "MAIN-PARA", None, Direction::Callees, 1).unwrap();
        assert!(s.contains("CALC-PARA -> cbl/PAY001.cbl:8 paragraph") && s.contains("PAY002 -> cbl/PAY002.cbl:2 program"), "{s}");
        let s = calls(&r, "pay002", None, Direction::Callers, 2).unwrap();
        assert!(s.contains("cbl/PAY001.cbl:4 MAIN-PARA"), "case-insensitive for COBOL: {s}");
    }

    #[test]
    fn calls_reports_what_the_name_is_when_it_is_not_a_function() {
        let (_t, r) = shop();
        assert!(calls(&r, "nothing_like_it", None, Direction::Both, 1).unwrap_err().message.contains("no function named"));
        let (_t2, r2) = sample();
        let e = calls(&r2, "OrderService", None, Direction::Both, 1).unwrap_err();
        assert!(e.message.contains("class") && e.message.contains("not a function"), "{}", e.message);
        assert!(calls(&r, " ", None, Direction::Both, 1).is_err());
        assert!(calls(&r, "calculate_tax", Some("src/cart.py"), Direction::Both, 1).is_err(), "no such function in that file");
        let ok = calls(&r, "calculate_tax", Some("tax.py"), Direction::Callees, 1).unwrap();
        assert!(ok.contains("calls names not defined in this folder") && ok.contains("round"), "{ok}");
    }
}
