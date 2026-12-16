//! Cron from disk: `cron/jobs.json` and `cron/output/{job_id}/*.md` (T1 §3).

use super::rel_string;
use crate::error::{err, CmdResult};
use crate::model::*;
use std::path::Path;

pub fn read_jobs(home: &Path) -> CmdResult<Vec<CronJob>> {
    let p = home.join("cron").join("jobs.json");
    let bytes = std::fs::read(&p).map_err(|e| CommandError::io("read cron/jobs.json", &e))?;
    let v: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| err(ErrorCode::EParse, format!("cron/jobs.json is not valid JSON: {e}")))?;
    Ok(crate::hermes::normalize::jobs(&v))
}

pub fn validate_job_id(id: &str) -> CmdResult<()> {
    if id.is_empty() || id == "." || id == ".." || id.contains(['/', '\\', ':', '\0']) {
        return Err(err(ErrorCode::EPathDenied, "invalid job id").with_detail(id.to_string()));
    }
    Ok(())
}

/// Newest first, at most 50.
pub fn outputs(home: &Path, job_id: &str) -> CmdResult<Vec<FileEntry>> {
    validate_job_id(job_id)?;
    let dir = home.join("cron").join("output").join(job_id);
    let rd = match std::fs::read_dir(&dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(CommandError::io("read cron output dir", &e)),
    };
    let mut items: Vec<(std::time::SystemTime, FileEntry)> = Vec::new();
    for e in rd.filter_map(|e| e.ok()) {
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let p = e.path();
        if !p.extension().map(|x| x.eq_ignore_ascii_case("md")).unwrap_or(false) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        items.push((
            mtime,
            FileEntry { rel_path: rel_string(&p, home), size_bytes: meta.len(), modified_at: crate::util::mtime_rfc3339(&meta) },
        ));
    }
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.rel_path.cmp(&a.1.rel_path)));
    Ok(items.into_iter().take(50).map(|(_, f)| f).collect())
}
