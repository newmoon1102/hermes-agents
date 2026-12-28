//! The person's Claude plan quota, as the CLI reports it (`rate_limit_event`). The last report is kept in a file
//! so the app can show it, and can hold background work back while the quota is used up.

use crate::store::write_file;
use crate::util::{rfc3339, Clock};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// `CommandError.detail` of a run refused for lack of quota: this marker, `:`, and the reset time (Unix seconds).
pub const LIMIT_MARK: &str = "cli_usage_limit";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    /// Part of the window used, 0.0 to 1.0.
    pub used: f64,
    /// Unix seconds.
    pub resets_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct CliQuota {
    pub five_hour: Option<QuotaWindow>,
    pub seven_day: Option<QuotaWindow>,
    /// Set while requests are refused: when they will be accepted again (Unix seconds).
    pub blocked_until: Option<i64>,
    /// When the CLI reported this.
    pub at: String,
}

impl CliQuota {
    /// The reset time while requests are still refused at `now`.
    pub fn blocked(&self, now: i64) -> Option<i64> {
        self.blocked_until.filter(|t| *t > now)
    }

    /// Take one `rate_limit_info` object. Windows it does not mention are kept.
    pub fn update(&mut self, info: &Value, clock: &Clock) {
        let window = |name: &str| {
            let w = &info["unifiedWindows"][name];
            Some(QuotaWindow { used: w["utilization"].as_f64()?.clamp(0.0, 1.0), resets_at: w["resetsAt"].as_i64()? })
        };
        self.five_hour = window("five_hour").or(self.five_hour.take());
        self.seven_day = window("seven_day").or(self.seven_day.take());
        // With extra usage switched on the request still goes through.
        let refused = info["status"] == "rejected" && info["isUsingOverage"] != true;
        self.blocked_until = if refused { info["resetsAt"].as_i64() } else { None };
        self.at = rfc3339(&clock());
    }
}

fn path(agent_home: &Path) -> std::path::PathBuf {
    agent_home.join("cli").join("quota.json")
}

pub fn load(agent_home: &Path) -> Option<CliQuota> {
    serde_json::from_slice(&std::fs::read(path(agent_home)).ok()?).ok()
}

/// Store one report. Returns the reset time when the quota has just run out (it had not before).
pub fn record(agent_home: &Path, info: &Value, clock: &Clock) -> Option<i64> {
    let mut q = load(agent_home).unwrap_or_default();
    let before = q.blocked(clock().timestamp());
    q.update(info, clock);
    if let Ok(bytes) = serde_json::to_vec(&q) {
        // Only the display and the waiting depend on the file: a failed write costs those, never the run.
        let _ = write_file(&path(agent_home), &bytes, false, clock);
    }
    q.blocked(clock().timestamp()).filter(|_| before.is_none())
}

/// The reset time while background work should wait.
pub fn blocked_until(agent_home: &Path, clock: &Clock) -> Option<i64> {
    load(agent_home)?.blocked(clock().timestamp())
}

/// The reset time carried by a limit error.
pub fn reset_of(detail: Option<&str>) -> Option<i64> {
    detail?.strip_prefix(LIMIT_MARK)?.strip_prefix(':')?.parse().ok()
}
