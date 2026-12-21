//! `schedules.json` (Vec<Schedule>) and `schedule_runs/<id>/<yyyymmddThhmmss>.md`, plus the pure `next_run`.

use super::{ensure_dir, read_text_opt, valid_uuid_like, write_file};
use crate::error::{err, CmdResult};
use crate::model::*;
use crate::util::{rfc3339, Clock};
use chrono::{DateTime, Duration, Local, NaiveDateTime, NaiveTime, TimeZone};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

pub const EVERY_MIN: u32 = 5;
pub const EVERY_MAX: u32 = 10080;
pub const NAME_MAX: usize = 80;
pub const PROMPT_MAX: usize = 4000;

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

pub struct ScheduleStore {
    path: PathBuf,
    runs_dir: PathBuf,
    clock: Clock,
    lock: Mutex<()>,
}

impl ScheduleStore {
    pub fn new(agent_home: impl Into<PathBuf>, clock: Clock) -> Self {
        let home: PathBuf = agent_home.into();
        ScheduleStore { path: home.join("schedules.json"), runs_dir: home.join("schedule_runs"), clock, lock: Mutex::new(()) }
    }

    fn read_all(&self) -> CmdResult<Vec<Schedule>> {
        match read_text_opt(&self.path)? {
            None => Ok(Vec::new()),
            Some(t) if t.trim().is_empty() => Ok(Vec::new()),
            Some(t) => serde_json::from_str(&t).map_err(|e| err(ErrorCode::EParse, format!("schedules.json is corrupt: {e}"))),
        }
    }

    fn write_all(&self, v: &[Schedule], backup: bool) -> CmdResult<()> {
        let bytes = serde_json::to_vec_pretty(v).map_err(|e| err(ErrorCode::EIo, format!("serialize schedules: {e}")))?;
        write_file(&self.path, &bytes, backup, &self.clock)
    }

    pub fn list(&self) -> CmdResult<Vec<Schedule>> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.read_all()
    }

    pub fn get(&self, id: &str) -> CmdResult<Schedule> {
        validate_schedule_id(id)?;
        self.list()?.into_iter().find(|s| s.id == id).ok_or_else(|| err(ErrorCode::ENotFound, "schedule not found"))
    }

    /// Create (no id) or update (existing id); `nextRunAt` is recomputed from the store clock.
    /// Run history fields of an existing schedule are kept. schedules.json is backed up before the write.
    pub fn save(&self, input: &ScheduleInput) -> CmdResult<Schedule> {
        let (name, prompt) = validate_input(input)?;
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.read_all()?; // corrupt file -> EParse, nothing written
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
        };
        match &input.id {
            Some(id) => {
                validate_schedule_id(id)?;
                let old = all.iter().find(|x| x.id == *id).ok_or_else(|| err(ErrorCode::ENotFound, "schedule not found"))?.clone();
                s.id = old.id;
                s.last_run_at = old.last_run_at;
                s.last_status = old.last_status;
                s.last_error = old.last_error;
                s.next_run_at = next_run_at(&s, &now);
                let slot = all.iter_mut().find(|x| x.id == *id).expect("found above");
                *slot = s.clone();
            }
            None => {
                s.id = uuid::Uuid::new_v4().to_string();
                s.next_run_at = next_run_at(&s, &now);
                all.push(s.clone());
            }
        }
        self.write_all(&all, true)?;
        Ok(s)
    }

    /// Record the outcome of a run (scheduler / run-now). `next` = the new nextRunAt (already computed by `next_run`).
    pub fn record_run(&self, id: &str, at: &DateTime<Local>, status: ScheduleStatus, error: Option<String>, next: Option<DateTime<Local>>) -> CmdResult<Schedule> {
        validate_schedule_id(id)?;
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.read_all()?;
        let s = all.iter_mut().find(|x| x.id == id).ok_or_else(|| err(ErrorCode::ENotFound, "schedule not found"))?;
        s.last_run_at = Some(rfc3339(at));
        s.last_status = Some(status);
        s.last_error = error.map(|e| e.chars().take(500).collect());
        s.next_run_at = next.map(|d| rfc3339(&d));
        let out = s.clone();
        self.write_all(&all, false)?;
        Ok(out)
    }

    /// Only move `nextRunAt` (used when overdue schedules are skipped at startup); run history is untouched.
    pub fn set_next_run(&self, id: &str, next: Option<DateTime<Local>>) -> CmdResult<()> {
        validate_schedule_id(id)?;
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.read_all()?;
        let s = all.iter_mut().find(|x| x.id == id).ok_or_else(|| err(ErrorCode::ENotFound, "schedule not found"))?;
        s.next_run_at = next.map(|d| rfc3339(&d));
        self.write_all(&all, false)
    }

    fn run_dir(&self, id: &str) -> CmdResult<PathBuf> {
        validate_schedule_id(id)?;
        Ok(self.runs_dir.join(id))
    }

    /// Save a run output as `<yyyymmddThhmmss>.md` (never overwrites: a taken name moves to the next second).
    pub fn write_run(&self, id: &str, text: &str) -> CmdResult<String> {
        let dir = self.run_dir(id)?;
        ensure_dir(&dir)?;
        let mut t = (self.clock)();
        for _ in 0..120 {
            let name = format!("{}.md", t.format("%Y%m%dT%H%M%S"));
            match std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(&name)) {
                Ok(mut f) => {
                    f.write_all(text.as_bytes()).map_err(|e| CommandError::io("write run output", &e))?;
                    f.sync_all().map_err(|e| CommandError::io("sync run output", &e))?;
                    return Ok(name);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => t += Duration::seconds(1),
                Err(e) => return Err(CommandError::io("create run output", &e)),
            }
        }
        Err(err(ErrorCode::EIo, "could not find a free run file name"))
    }

    /// Run outputs, newest first.
    pub fn list_runs(&self, id: &str) -> CmdResult<Vec<ScheduleRun>> {
        let dir = self.run_dir(id)?;
        let rd = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(CommandError::io("list runs", &e)),
        };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let file = e.file_name().to_string_lossy().to_string();
            if !valid_run_file(&file) {
                continue;
            }
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            let started_at = NaiveDateTime::parse_from_str(&file[..15], "%Y%m%dT%H%M%S")
                .ok()
                .and_then(|n| Local.from_local_datetime(&n).earliest())
                .map(|d| rfc3339(&d))
                .unwrap_or_else(|| file.clone());
            out.push(ScheduleRun { file, started_at, size_bytes: size });
        }
        out.sort_by(|a, b| b.file.cmp(&a.file));
        Ok(out)
    }

    pub fn read_run(&self, id: &str, file: &str) -> CmdResult<String> {
        let dir = self.run_dir(id)?;
        if !valid_run_file(file) {
            return Err(err(ErrorCode::EParse, "invalid run file name"));
        }
        read_text_opt(&dir.join(file))?.ok_or_else(|| err(ErrorCode::ENotFound, "run output not found"))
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
            last_run_at: None, next_run_at: None, last_status: None, last_error: None }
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
