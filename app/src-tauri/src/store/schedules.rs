//! Schedules and their run outputs (SQLite, see `ScheduleStore`), plus the pure `next_run`.

use super::db::{self, already_imported, db_err, mark_imported};
use super::valid_uuid_like;
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::util::{rfc3339, sha256_hex, Clock};
use chrono::{DateTime, Duration, Local, NaiveDateTime, NaiveTime, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const EVERY_MIN: u32 = 5;
pub const EVERY_MAX: u32 = 10080;
pub const NAME_MAX: usize = 80;
pub const PROMPT_MAX: usize = 4000;
/// First line of the text stored for a failed run: `code:`, `message:` and `detail:` lines follow.
pub const ERROR_REPORT_MARK: &str = "ERROR-REPORT v1";

/// "HH:MM" (exactly 5 chars, 00:00..23:59).
pub fn parse_hhmm(s: &str) -> Option<NaiveTime> {
    let b = s.as_bytes();
    if b.len() != 5 || b[2] != b':' || !b[0].is_ascii_digit() || !b[1].is_ascii_digit() || !b[3].is_ascii_digit() || !b[4].is_ascii_digit() {
        return None;
    }
    let h: u32 = s[0..2].parse().ok()?;
    let m: u32 = s[3..5].parse().ok()?;
    NaiveTime::from_hms_opt(h, m, 0)
}

/// Next due time strictly after `now`. `interval`: now + everyMinutes. `daily`: the next local HH:MM
/// (today if still ahead, else tomorrow; a time that does not exist because of a DST gap moves to the next hour).
/// `None` when the schedule is malformed.
pub fn next_run<Tz: TimeZone>(s: &Schedule, now: &DateTime<Tz>) -> Option<DateTime<Tz>> {
    match s.kind {
        ScheduleKind::Interval => {
            let m = s.every_minutes?;
            if !(EVERY_MIN..=EVERY_MAX).contains(&m) {
                return None;
            }
            Some(now.clone() + Duration::minutes(m as i64))
        }
        ScheduleKind::Daily => {
            let t = parse_hhmm(s.daily_at.as_deref()?)?;
            let tz = now.timezone();
            let mut date = now.naive_local().date();
            for _ in 0..4 {
                let naive = date.and_time(t);
                let cand = tz.from_local_datetime(&naive).earliest().or_else(|| tz.from_local_datetime(&(naive + Duration::hours(1))).earliest());
                if let Some(c) = cand {
                    if c > *now {
                        return Some(c);
                    }
                }
                date = date.succ_opt()?;
            }
            None
        }
    }
}

/// `next_run` as an RFC 3339 string for enabled schedules, `None` for disabled ones.
pub fn next_run_at(s: &Schedule, now: &DateTime<Local>) -> Option<String> {
    if !s.enabled {
        return None;
    }
    next_run(s, now).map(|d| rfc3339(&d))
}

fn validate_input(i: &ScheduleInput) -> CmdResult<(String, String)> {
    let name = i.name.trim().to_string();
    let n = name.chars().count();
    if !(1..=NAME_MAX).contains(&n) {
        return Err(err(ErrorCode::EParse, format!("name must be 1..{NAME_MAX} characters")));
    }
    let prompt = i.prompt.trim().to_string();
    let n = prompt.chars().count();
    if !(1..=PROMPT_MAX).contains(&n) {
        return Err(err(ErrorCode::EParse, format!("prompt must be 1..{PROMPT_MAX} characters")));
    }
    match i.kind {
        ScheduleKind::Interval => match i.every_minutes {
            Some(m) if (EVERY_MIN..=EVERY_MAX).contains(&m) => {}
            _ => return Err(err(ErrorCode::EParse, format!("everyMinutes must be {EVERY_MIN}..{EVERY_MAX}"))),
        },
        ScheduleKind::Daily => {
            if i.daily_at.as_deref().and_then(parse_hhmm).is_none() {
                return Err(err(ErrorCode::EParse, "dailyAt must be HH:MM (00:00..23:59)"));
            }
        }
    }
    Ok((name, prompt))
}

/// `^[0-9T]{15}\.md$`
pub fn valid_run_file(name: &str) -> bool {
    match name.strip_suffix(".md") {
        Some(stem) => stem.len() == 15 && stem.bytes().all(|b| b.is_ascii_digit() || b == b'T'),
        None => false,
    }
}

/// Schedules and the outputs of their runs, in `<agent home>/hermes.db` (tables `schedules`, `schedule_runs`).
/// The old `schedules.json` and `schedule_runs/<id>/*.md` are imported once and left where they are.
pub struct ScheduleStore {
    home: PathBuf,
    clock: Clock,
    db: Mutex<Option<Connection>>,
}

fn run_started_at(file: &str) -> String {
    NaiveDateTime::parse_from_str(&file[..15.min(file.len())], "%Y%m%dT%H%M%S")
        .ok()
        .and_then(|n| Local.from_local_datetime(&n).earliest())
        .map(|d| rfc3339(&d))
        .unwrap_or_else(|| file.to_string())
}

/// Import `schedules.json` (only into an empty `schedules` table) and the run outputs that were not imported yet.
fn import_legacy(conn: &mut Connection, home: &Path, now: &str) -> CmdResult<()> {
    let json = home.join("schedules.json");
    if let Ok(bytes) = std::fs::read(&json) {
        if !already_imported(conn, "schedules.json")? {
            // A file that does not parse stops the store (EParse) and is left untouched: schedules must not
            // silently disappear from the list. Fixing or moving the file and restarting is the way out.
            let list = serde_json::from_slice::<Vec<Schedule>>(&bytes).map_err(|e| err(ErrorCode::EParse, format!("schedules.json is corrupt: {e}")))?;
            let tx = conn.transaction().map_err(|e| db_err("import schedules", e))?;
            let empty = tx.query_row("SELECT COUNT(*) FROM schedules", [], |r| r.get::<_, i64>(0)).map_err(|e| db_err("import schedules", e))? == 0;
            if empty {
                for s in &list {
                    let data = serde_json::to_string(s).map_err(|e| err(ErrorCode::EIo, format!("serialize schedule: {e}")))?;
                    tx.execute("INSERT OR IGNORE INTO schedules (id, data) VALUES (?1, ?2)", params![s.id, data]).map_err(|e| db_err("import schedules", e))?;
                }
            }
            mark_imported(&tx, "schedules.json", &sha256_hex(&bytes), now)?;
            tx.commit().map_err(|e| db_err("import schedules", e))?;
        }
    }
    let Ok(dirs) = std::fs::read_dir(home.join("schedule_runs")) else { return Ok(()) };
    for d in dirs.flatten() {
        let id = d.file_name().to_string_lossy().to_string();
        if validate_schedule_id(&id).is_err() {
            continue;
        }
        let Ok(files) = std::fs::read_dir(d.path()) else { continue };
        for f in files.flatten() {
            let file = f.file_name().to_string_lossy().to_string();
            let name = format!("schedule_runs/{id}/{file}");
            if !valid_run_file(&file) || already_imported(conn, &name)? {
                continue;
            }
            let Ok(bytes) = std::fs::read(f.path()) else { continue };
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let tx = conn.transaction().map_err(|e| db_err("import run outputs", e))?;
            tx.execute("INSERT OR IGNORE INTO schedule_runs (schedule_id, file, text) VALUES (?1, ?2, ?3)", params![id, file, text]).map_err(|e| db_err("import run outputs", e))?;
            mark_imported(&tx, &name, &sha256_hex(&bytes), now)?;
            tx.commit().map_err(|e| db_err("import run outputs", e))?;
        }
    }
    Ok(())
}

impl ScheduleStore {
    pub fn new(agent_home: impl Into<PathBuf>, clock: Clock) -> Self {
        ScheduleStore { home: agent_home.into(), clock, db: Mutex::new(None) }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> CmdResult<T>) -> CmdResult<T> {
        let mut g = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if g.is_none() {
            let mut conn = db::open(&self.home.join(db::DB_FILE))?;
            import_legacy(&mut conn, &self.home, &rfc3339(&(self.clock)()))?;
            *g = Some(conn);
        }
        f(g.as_mut().expect("opened above"))
    }

    fn parse(data: &str) -> CmdResult<Schedule> {
        serde_json::from_str(data).map_err(|e| err(ErrorCode::EParse, format!("a stored schedule is corrupt: {e}")))
    }

    fn read_all(conn: &Connection) -> CmdResult<Vec<Schedule>> {
        let mut q = conn.prepare("SELECT data FROM schedules ORDER BY seq").map_err(|e| db_err("list schedules", e))?;
        let rows = q.query_map([], |r| r.get::<_, String>(0)).map_err(|e| db_err("list schedules", e))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(Self::parse(&r.map_err(|e| db_err("list schedules", e))?)?);
        }
        Ok(out)
    }

    fn read_one(conn: &Connection, id: &str) -> CmdResult<Option<Schedule>> {
        let data: Option<String> = conn.query_row("SELECT data FROM schedules WHERE id = ?1", [id], |r| r.get(0)).optional().map_err(|e| db_err("read schedule", e))?;
        data.map(|d| Self::parse(&d)).transpose()
    }

    fn put(conn: &Connection, s: &Schedule) -> CmdResult<()> {
        let data = serde_json::to_string(s).map_err(|e| err(ErrorCode::EIo, format!("serialize schedule: {e}")))?;
        conn.execute("INSERT INTO schedules (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data", params![s.id, data]).map_err(|e| db_err("save schedule", e))?;
        Ok(())
    }

    /// The schedules that are listed and run: archived ones are left out.
    pub fn list(&self) -> CmdResult<Vec<Schedule>> {
        self.with(|c| Self::read_all(c)).map(|v| v.into_iter().filter(|s| !s.archived).collect())
    }

    /// "Delete" a schedule: it is switched off and leaves the list and the scheduler, but its row and its run results stay in the
    /// database (the app never deletes data). Archiving an archived schedule is not an error.
    pub fn archive(&self, id: &str) -> CmdResult<Schedule> {
        validate_schedule_id(id)?;
        self.with(|conn| {
            let mut s = Self::read_one(conn, id)?.ok_or_else(|| err(ErrorCode::ENotFound, "schedule not found"))?;
            s.archived = true;
            s.enabled = false;
            s.next_run_at = None;
            Self::put(conn, &s)?;
            Ok(s)
        })
    }

    pub fn get(&self, id: &str) -> CmdResult<Schedule> {
        validate_schedule_id(id)?;
        self.with(|c| Self::read_one(c, id))?.ok_or_else(|| err(ErrorCode::ENotFound, "schedule not found"))
    }

    /// Create (no id) or update (existing id); `nextRunAt` is recomputed from the store clock.
    /// Run history fields of an existing schedule are kept.
    pub fn save(&self, input: &ScheduleInput) -> CmdResult<Schedule> {
        let (name, prompt) = validate_input(input)?;
        self.with(|conn| {
            let now = (self.clock)();
            let mut s = Schedule {
                id: String::new(),
                name,
                prompt,
                kind: input.kind,
                every_minutes: if input.kind == ScheduleKind::Interval { input.every_minutes } else { None },
                daily_at: if input.kind == ScheduleKind::Daily { input.daily_at.clone() } else { None },
                enabled: input.enabled,
                last_run_at: None,
                next_run_at: None,
                last_status: None,
                last_error: None,
                archived: false,
            };
            match &input.id {
                Some(id) => {
                    validate_schedule_id(id)?;
                    let old = Self::read_one(conn, id)?.ok_or_else(|| err(ErrorCode::ENotFound, "schedule not found"))?;
                    s.id = old.id;
                    s.last_run_at = old.last_run_at;
                    s.last_status = old.last_status;
                    s.last_error = old.last_error;
                    s.archived = old.archived;
                }
                None => s.id = uuid::Uuid::new_v4().to_string(),
            }
            s.next_run_at = next_run_at(&s, &now);
            Self::put(conn, &s)?;
            Ok(s)
        })
    }

    /// Record the outcome of a run (scheduler / run-now). `next` = the new nextRunAt (already computed by `next_run`).
    pub fn record_run(&self, id: &str, at: &DateTime<Local>, status: ScheduleStatus, error: Option<String>, next: Option<DateTime<Local>>) -> CmdResult<Schedule> {
        validate_schedule_id(id)?;
        self.with(|conn| {
            let mut s = Self::read_one(conn, id)?.ok_or_else(|| err(ErrorCode::ENotFound, "schedule not found"))?;
            s.last_run_at = Some(rfc3339(at));
            s.last_status = Some(status);
            s.last_error = error.map(|e| e.chars().take(500).collect());
            s.next_run_at = next.map(|d| rfc3339(&d));
            Self::put(conn, &s)?;
            Ok(s)
        })
    }

    /// Only move `nextRunAt` (used when overdue schedules are skipped at startup); run history is untouched.
    pub fn set_next_run(&self, id: &str, next: Option<DateTime<Local>>) -> CmdResult<()> {
        validate_schedule_id(id)?;
        self.with(|conn| {
            let mut s = Self::read_one(conn, id)?.ok_or_else(|| err(ErrorCode::ENotFound, "schedule not found"))?;
            s.next_run_at = next.map(|d| rfc3339(&d));
            Self::put(conn, &s)
        })
    }

    /// Save a run output under the name `<yyyymmddThhmmss>.md` (never overwrites: a taken name moves to the next second).
    /// Keep a failed run as an entry of the run list, so that "view results" can tell what went wrong
    /// (the error code, its message and the provider's own detail, one line each).
    pub fn write_failed_run(&self, id: &str, e: &CommandError) -> CmdResult<String> {
        let one = |s: &str, max: usize| s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect::<String>();
        let code = serde_json::to_value(e.code).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        let text = format!("{ERROR_REPORT_MARK}\ncode: {code}\nmessage: {}\ndetail: {}\n", one(&e.message, 500), one(e.detail.as_deref().unwrap_or(""), 1000));
        self.write_run(id, &text)
    }

    pub fn write_run(&self, id: &str, text: &str) -> CmdResult<String> {
        validate_schedule_id(id)?;
        self.with(|conn| {
            let mut t = (self.clock)();
            for _ in 0..120 {
                let name = format!("{}.md", t.format("%Y%m%dT%H%M%S"));
                let n = conn
                    .execute("INSERT OR IGNORE INTO schedule_runs (schedule_id, file, text) VALUES (?1, ?2, ?3)", params![id, name, text])
                    .map_err(|e| db_err("save run output", e))?;
                if n == 1 {
                    return Ok(name);
                }
                t += Duration::seconds(1);
            }
            Err(err(ErrorCode::EIo, "could not find a free run file name"))
        })
    }

    /// Run outputs, newest first.
    pub fn list_runs(&self, id: &str) -> CmdResult<Vec<ScheduleRun>> {
        validate_schedule_id(id)?;
        self.with(|conn| {
            let mut q = conn.prepare("SELECT file, length(CAST(text AS BLOB)), substr(text, 1, 16) = (?2 || char(10)) FROM schedule_runs WHERE schedule_id = ?1 ORDER BY file DESC").map_err(|e| db_err("list runs", e))?;
            let rows = q.query_map(params![id, ERROR_REPORT_MARK], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)? != 0))).map_err(|e| db_err("list runs", e))?;
            let mut out = Vec::new();
            for r in rows {
                let (file, size, failed) = r.map_err(|e| db_err("list runs", e))?;
                out.push(ScheduleRun { started_at: run_started_at(&file), file, size_bytes: size as u64, failed });
            }
            Ok(out)
        })
    }

    pub fn read_run(&self, id: &str, file: &str) -> CmdResult<String> {
        validate_schedule_id(id)?;
        if !valid_run_file(file) {
            return Err(err(ErrorCode::EParse, "invalid run file name"));
        }
        self.with(|conn| conn.query_row("SELECT text FROM schedule_runs WHERE schedule_id = ?1 AND file = ?2", params![id, file], |r| r.get::<_, String>(0)).optional().map_err(|e| db_err("read run output", e)))?
            .ok_or_else(|| err(ErrorCode::ENotFound, "run output not found"))
    }
}

pub fn validate_schedule_id(id: &str) -> CmdResult<()> {
    if valid_uuid_like(id) {
        Ok(())
    } else {
        Err(err(ErrorCode::EParse, "invalid schedule id"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Utc};

    fn sched(kind: ScheduleKind, every: Option<u32>, at: Option<&str>) -> Schedule {
        Schedule { id: "x".into(), name: "n".into(), prompt: "p".into(), kind, every_minutes: every, daily_at: at.map(|s| s.to_string()), enabled: true,
            last_run_at: None, next_run_at: None, last_status: None, last_error: None, archived: false }
    }

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(9 * 3600).unwrap().with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn interval_adds_minutes() {
        let s = sched(ScheduleKind::Interval, Some(90), None);
        assert_eq!(next_run(&s, &at(2026, 3, 1, 10, 0)).unwrap(), at(2026, 3, 1, 11, 30));
        assert!(next_run(&sched(ScheduleKind::Interval, Some(4), None), &at(2026, 3, 1, 10, 0)).is_none());
        assert!(next_run(&sched(ScheduleKind::Interval, None, None), &at(2026, 3, 1, 10, 0)).is_none());
    }

    #[test]
    fn daily_before_and_after_the_time() {
        let s = sched(ScheduleKind::Daily, None, Some("08:30"));
        assert_eq!(next_run(&s, &at(2026, 3, 1, 7, 0)).unwrap(), at(2026, 3, 1, 8, 30));
        assert_eq!(next_run(&s, &at(2026, 3, 1, 9, 0)).unwrap(), at(2026, 3, 2, 8, 30));
        // exactly at the time -> tomorrow (strictly after now)
        assert_eq!(next_run(&s, &at(2026, 3, 1, 8, 30)).unwrap(), at(2026, 3, 2, 8, 30));
    }

    #[test]
    fn daily_rolls_over_month_and_year_end() {
        let s = sched(ScheduleKind::Daily, None, Some("00:05"));
        assert_eq!(next_run(&s, &at(2026, 1, 31, 23, 0)).unwrap(), at(2026, 2, 1, 0, 5));
        assert_eq!(next_run(&s, &at(2028, 2, 28, 12, 0)).unwrap(), at(2028, 2, 29, 0, 5)); // leap year
        assert_eq!(next_run(&s, &at(2026, 12, 31, 12, 0)).unwrap(), at(2027, 1, 1, 0, 5));
        assert!(next_run(&sched(ScheduleKind::Daily, None, Some("24:00")), &at(2026, 1, 1, 0, 0)).is_none());
    }

    #[test]
    fn works_with_utc_too() {
        let s = sched(ScheduleKind::Daily, None, Some("23:59"));
        let now = Utc.with_ymd_and_hms(2026, 4, 30, 23, 59, 30).unwrap();
        assert_eq!(next_run(&s, &now).unwrap(), Utc.with_ymd_and_hms(2026, 5, 1, 23, 59, 0).unwrap());
    }

    #[test]
    fn hhmm_parsing() {
        assert!(parse_hhmm("00:00").is_some() && parse_hhmm("23:59").is_some());
        for bad in ["", "7:30", "24:00", "12:60", "12-30", "ab:cd", "12:300", " 1:30", "+1:30"] {
            assert!(parse_hhmm(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn run_file_names() {
        assert!(valid_run_file("20260301T083000.md"));
        for bad in ["../x.md", "20260301T083000.txt", "20260301T08300.md", "a/b.md", "/etc/passwd", "20260301T083000.md/", "..\\x.md", "20260301T083000"] {
            assert!(!valid_run_file(bad), "{bad}");
        }
    }
}
