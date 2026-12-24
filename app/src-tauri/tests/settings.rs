//! Settings: old Hermes-era settings.json still loads, defaults fill, bounds are validated.

use hermes_companion_lib::model::*;
use hermes_companion_lib::settings::{default_settings, load, save, validate};

const OLD_FILE: &str = r#"{
  "chatProvider": "hermes",
  "anthropicModel": "claude-sonnet-5-5",
  "apiBaseUrl": "http://127.0.0.1:8642",
  "dashboardBaseUrl": null,
  "dashboardAuth": {"kind": "none", "name": null},
  "allowRemote": false,
  "hermesHome": "/home/u/.hermes",
  "profile": null,
  "allowedRoots": ["/tmp/some-old-root"],
  "model": null,
  "sendFullHistory": true,
  "connectTimeoutSecs": 15,
  "streamIdleTimeoutSecs": 90,
  "theme": "dark",
  "endpoints": {"health": "/health"}
}"#;

#[test]
fn old_settings_file_loads_and_defaults_fill() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    std::fs::write(&p, OLD_FILE).unwrap();
    let s = load(&p);
    // Kept keys survive.
    assert_eq!(s.anthropic_model, "claude-sonnet-5-5");
    assert_eq!(s.allowed_roots, ["/tmp/some-old-root"]);
    assert_eq!(s.connect_timeout_secs, 15);
    assert_eq!(s.stream_idle_timeout_secs, 90);
    assert_eq!(s.theme, Theme::Dark);
    // New keys get defaults.
    assert!(s.shell_enabled && s.inject_memory && s.schedules_enabled);
    assert_eq!(s.shell_timeout_secs, 60);
    assert_eq!(s.max_tool_rounds, 25);
}

#[test]
fn partial_and_empty_files_use_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    std::fs::write(&p, "{}").unwrap();
    let s = load(&p);
    assert_eq!(s.anthropic_model, "claude-opus-5-5");
    assert!(s.allowed_roots.is_empty());
    // Missing and corrupt files fall back to defaults too.
    assert_eq!(load(&dir.path().join("missing.json")).max_tool_rounds, 25);
    std::fs::write(&p, "not json").unwrap();
    assert_eq!(load(&p).shell_timeout_secs, 60);
}

#[test]
fn save_round_trips_without_old_keys() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    let mut s = default_settings();
    s.max_tool_rounds = 7;
    save(&p, &s).unwrap();
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(!text.to_lowercase().contains("hermes"), "{text}");
    assert_eq!(load(&p).max_tool_rounds, 7);
}

fn code(s: &AppSettings) -> Option<ErrorCode> {
    validate(s).err().map(|e| e.code)
}

#[test]
fn defaults_validate_and_bounds_are_enforced() {
    assert_eq!(code(&default_settings()), None);
    let mut s = default_settings();
    s.shell_timeout_secs = 0;
    assert_eq!(code(&s), Some(ErrorCode::EConfig));
    s.shell_timeout_secs = 301;
    assert_eq!(code(&s), Some(ErrorCode::EConfig));
    s.shell_timeout_secs = 300;
    assert_eq!(code(&s), None);
    s.max_tool_rounds = 0;
    assert_eq!(code(&s), Some(ErrorCode::EConfig));
    s.max_tool_rounds = 101;
    assert_eq!(code(&s), Some(ErrorCode::EConfig));
    s.max_tool_rounds = 100;
    assert_eq!(code(&s), None);
    s.connect_timeout_secs = 0;
    assert_eq!(code(&s), Some(ErrorCode::EConfig));
    s.connect_timeout_secs = 10;
    s.stream_idle_timeout_secs = 3601;
    assert_eq!(code(&s), Some(ErrorCode::EConfig));
}

#[test]
fn model_and_roots_are_validated() {
    let mut s = default_settings();
    s.anthropic_model = "bad model!".into();
    assert_eq!(code(&s), Some(ErrorCode::EConfig));
    s.anthropic_model = "".into();
    assert_eq!(code(&s), Some(ErrorCode::EConfig));
    let mut s = default_settings();
    s.allowed_roots = vec!["relative/path".into()];
    assert_eq!(code(&s), Some(ErrorCode::EConfig));
    s.allowed_roots = vec![std::env::temp_dir().join("some-workspace").to_string_lossy().to_string()];
    assert_eq!(code(&s), None);
}

/// F9: an allowed root that contains the app's config or data dir is rejected (EConfig).
#[test]
fn f9_settings_reject_root_containing_app_dirs() {
    use hermes_companion_lib::settings::validate_roots_exclude;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let prot = vec![cfg.clone(), data.clone()];
    let mut s = default_settings();
    s.allowed_roots = vec![tmp.path().to_string_lossy().to_string()];
    assert_eq!(validate_roots_exclude(&s, &prot).unwrap_err().code, ErrorCode::EConfig);
    s.allowed_roots = vec![data.to_string_lossy().to_string()];
    assert_eq!(validate_roots_exclude(&s, &prot).unwrap_err().code, ErrorCode::EConfig, "the data dir itself");
    let other = tmp.path().join("work");
    std::fs::create_dir_all(&other).unwrap();
    s.allowed_roots = vec![other.to_string_lossy().to_string()];
    assert!(validate_roots_exclude(&s, &prot).is_ok());
}

/// F8: ANTHROPIC_API_KEY wins; the old HERMES_COMPANION_ANTHROPIC_KEY is a read-only fallback.
#[test]
fn f8_legacy_env_var_is_a_fallback() {
    use hermes_companion_lib::secrets::pick_env;
    let slot = SecretSlotName::AnthropicKey;
    let only_old = |n: &str| (n == "HERMES_COMPANION_ANTHROPIC_KEY").then(|| "old".to_string());
    assert_eq!(pick_env(slot, only_old).as_deref(), Some("old"));
    let both = |n: &str| Some(if n == "ANTHROPIC_API_KEY" { "new" } else { "old" }.to_string());
    assert_eq!(pick_env(slot, both).as_deref(), Some("new"));
    let blank_new = |n: &str| Some(if n == "ANTHROPIC_API_KEY" { "  " } else { "old" }.to_string());
    assert_eq!(pick_env(slot, blank_new).as_deref(), Some("old"));
    assert_eq!(pick_env(slot, |_| None), None);
}

#[test]
fn cli_backend_settings_default_load_and_validate() {
    // Old files (no backend keys) load as the API backend with a read-only CLI mode.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    std::fs::write(&p, OLD_FILE).unwrap();
    let s = load(&p);
    assert_eq!(s.backend, Backend::Api);
    assert_eq!(s.cli_mode, CliMode::ReadOnly);
    assert_eq!(s.cli_path, "");
    // camelCase JSON values.
    std::fs::write(&p, r#"{"backend":"claudeCode","cliMode":"acceptEdits","cliPath":"/usr/bin/claude"}"#).unwrap();
    let s = load(&p);
    assert_eq!((s.backend, s.cli_mode, s.cli_path.as_str()), (Backend::ClaudeCode, CliMode::AcceptEdits, "/usr/bin/claude"));
    assert!(serde_json::to_string(&s).unwrap().contains("\"backend\":\"claudeCode\""));
    // cliPath validation: length, NUL, newline.
    let mut s = default_settings();
    s.cli_path = "x".repeat(500);
    assert!(validate(&s).is_ok());
    s.cli_path = "x".repeat(501);
    assert_eq!(validate(&s).unwrap_err().code, ErrorCode::EConfig);
    for bad in ["/a\0b", "/a\nb", "/a\rb"] {
        s.cli_path = bad.into();
        assert_eq!(validate(&s).unwrap_err().code, ErrorCode::EConfig, "{bad:?}");
    }
}

#[test]
fn context_budget_default_range_and_old_files() {
    let d = default_settings();
    assert_eq!(d.context_budget_tokens, 150_000);
    assert_eq!(serde_json::to_value(&d).unwrap()["contextBudgetTokens"], 150_000);
    let old: AppSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(old.context_budget_tokens, 150_000);
    for ok in [20_000u32, 150_000, 900_000] {
        let mut s = default_settings();
        s.context_budget_tokens = ok;
        assert!(validate(&s).is_ok(), "{ok}");
    }
    for bad in [0u32, 19_999, 900_001, u32::MAX] {
        let mut s = default_settings();
        s.context_budget_tokens = bad;
        assert!(validate(&s).is_err(), "{bad}");
    }
}

/// `taskCache1h` is on by default, also for a file written before it existed, and keeps an explicit false.
#[test]
fn task_cache_1h_defaults_to_on_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    std::fs::write(&p, OLD_FILE).unwrap();
    let mut s = load(&p);
    assert!(s.task_cache_1h && s.anthropic_model == "claude-sonnet-5-5");
    assert_eq!(serde_json::to_value(default_settings()).unwrap()["taskCache1h"], true);
    s.task_cache_1h = false;
    save(&p, &s).unwrap();
    assert!(!load(&p).task_cache_1h);
}

/// `notifyTasks` is on by default, also for a file written before it existed, and keeps an explicit false.
#[test]
fn notify_tasks_defaults_to_on_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    std::fs::write(&p, OLD_FILE).unwrap();
    let mut s = load(&p);
    assert!(s.notify_tasks && s.anthropic_model == "claude-sonnet-5-5");
    assert_eq!(serde_json::to_value(default_settings()).unwrap()["notifyTasks"], true);
    s.notify_tasks = false;
    save(&p, &s).unwrap();
    assert!(!load(&p).notify_tasks);
}

/// The sandbox is off by default, also for a file written before it existed, and its fields round-trip.
#[test]
fn sandbox_defaults_and_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    std::fs::write(&p, OLD_FILE).unwrap();
    let mut s = load(&p);
    assert_eq!(s.anthropic_model, "claude-sonnet-5-5");
    let j = serde_json::to_value(&s).unwrap();
    let d = serde_json::to_value(default_settings()).unwrap();
    for (k, want) in [
        ("shellSandbox", serde_json::json!(false)),
        ("sandboxEngine", serde_json::json!("docker")),
        ("sandboxImage", serde_json::json!("")),
        ("sandboxNetwork", serde_json::json!(false)),
        ("sandboxMemoryMb", serde_json::json!(1024)),
    ] {
        assert_eq!((&j[k], &d[k]), (&want, &want), "{k}");
    }
    (s.shell_sandbox, s.sandbox_engine, s.sandbox_image) = (true, "podman".into(), "ghcr.io/a/b:1".into());
    (s.sandbox_network, s.sandbox_memory_mb) = (true, 2048);
    save(&p, &s).unwrap();
    assert_eq!(serde_json::to_value(load(&p)).unwrap(), serde_json::to_value(&s).unwrap());
}

#[test]
fn sandbox_validation_table() {
    let check = |on: bool, engine: &str, image: &str, mb: u32| {
        let mut s = default_settings();
        (s.shell_sandbox, s.sandbox_engine, s.sandbox_image, s.sandbox_memory_mb) = (on, engine.into(), image.into(), mb);
        validate(&s).map_err(|e| (e.code, e.message))
    };
    let longest = "a".repeat(200);
    for image in ["node:22-bookworm", "ghcr.io/org/img@sha256:abc", "localhost:5000/x_y.z", longest.as_str()] {
        assert!(check(true, "docker", image, 128).is_ok() && check(true, "podman", image, 16_384).is_ok(), "{image}");
    }
    assert!(check(false, "docker", "", 1024).is_ok(), "no image is needed while the sandbox is off");
    let too_long = "a".repeat(201);
    for image in ["", " ", "-v", "--privileged", "a b", "a\nb", "a;b", "$(x)", "ảnh", ".x", too_long.as_str()] {
        let (code, msg) = check(true, "docker", image, 1024).unwrap_err();
        assert!(code == ErrorCode::EConfig && msg.starts_with("sandboxImage"), "{image:?}: {msg}");
    }
    for engine in ["", "Docker", "/usr/bin/docker", "wsl", "docker "] {
        assert!(check(false, engine, "", 1024).unwrap_err().1.starts_with("sandboxEngine"), "{engine:?}");
    }
    for mb in [0, 127, 16_385, u32::MAX] {
        assert!(check(false, "docker", "", mb).unwrap_err().1.starts_with("sandboxMemoryMb"), "{mb}");
    }
}

#[test]
fn fpt_defaults_fill_old_files_and_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    std::fs::write(&p, OLD_FILE).unwrap();
    let mut s = load(&p);
    assert_eq!(s.anthropic_model, "claude-sonnet-5-5", "the file was read, not replaced by defaults");
    for x in [&s, &default_settings()] {
        assert_eq!((x.provider, x.fpt_base_url.as_str(), x.fpt_model.as_str()), (Provider::Anthropic, "https://mkp-api.fptcloud.com", "Llama-3.3-70B-Instruct"));
    }
    (s.provider, s.fpt_base_url, s.fpt_model) = (Provider::Fpt, "https://mkp-api.fptcloud.jp/v1".into(), "QwQ-32B".into());
    save(&p, &s).unwrap();
    let j: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    assert_eq!((&j["provider"], &j["fptBaseUrl"], &j["fptModel"]), (&"fpt".into(), &"https://mkp-api.fptcloud.jp/v1".into(), &"QwQ-32B".into()));
    assert_eq!(serde_json::to_value(load(&p)).unwrap(), j);
}

#[test]
fn fpt_base_url_and_model_are_validated_with_either_provider() {
    let check = |provider, url: &str, model: &str| {
        let mut s = default_settings();
        (s.provider, s.fpt_base_url, s.fpt_model) = (provider, url.into(), model.into());
        validate(&s).map_err(|e| (e.code, e.message))
    };
    let at_limit = format!("https://h.vn/{}", "a".repeat(200 - 13));
    let too_long = format!("{at_limit}a");
    let m = "Llama-3.3-70B-Instruct";
    for p in [Provider::Anthropic, Provider::Fpt] {
        for ok in ["https://mkp-api.fptcloud.com", "https://mkp-api.fptcloud.jp/v1", "https://h.vn:8443/a/b/", "http://127.0.0.1:4000", "http://localhost/v1", at_limit.as_str()] {
            assert_eq!(check(p, ok, m), Ok(()), "{ok}");
        }
        for bad in [
            "", " ", "mkp-api.fptcloud.com", "ftp://h.vn", "https://", "https:///v1", "http://h.vn", "http://127.0.0.1.evil.vn", "http://localhost.evil.vn", "http://127.0.0.1@evil.vn",
            "https://u:p@h.vn", "https://u@h.vn", "https://h.vn?x=1", "https://h.vn/v1?x=1", "https://h.vn/#f", "https://h.vn#f", "https://h.vn:0", "https://h.vn:", "https://h.vn:65536",
            "https://h.vn:+80", "https://h.vn:80:80", "https://h.vn/a b", "https://h.vn/a\nb", "https://h.vn\\@evil.vn", "https://h.vn/../x", "https://h.vn/%2e", "https://-h.vn", "https://h..vn", "https://[::1]",
            " https://h.vn", "https://h.vn ", too_long.as_str(),
        ] {
            let (code, msg) = check(p, bad, m).expect_err(bad);
            assert!(code == ErrorCode::EConfig && msg.starts_with("fptBaseUrl"), "{bad:?}: {msg}");
        }
        for bad in ["", " ", "a b", "a;b", "a\nb", "mô-hình", "a".repeat(101).as_str()] {
            let (code, msg) = check(p, "https://h.vn", bad).unwrap_err();
            assert!(code == ErrorCode::EConfig && msg.starts_with("fptModel"), "{bad:?}: {msg}");
        }
        assert_eq!(check(p, "https://h.vn", &"a".repeat(100)), Ok(()));
    }
}
