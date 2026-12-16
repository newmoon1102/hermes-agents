# T6: Integration (main session)

## Changes
- `app/README.md` created (setup, connect, proposals, tests, not-verified list).
- No source changes. Consistency check: Rust `FileEntry.rel_path` is relative to HERMES_HOME (`app/src-tauri/src/library/cron.rs:46`), so cron output paths start with `cron/`, which matches the UI rule in `app/src/screens/CronScreen.tsx:14`.

## Commands run
- `npm run build` -> exit 0 (vite bundle built).
- `npm test` -> 8 files, 64 passed.
- `cargo test --manifest-path src-tauri/Cargo.toml` -> 10+17+3+12+1+11+8 = 62 passed, 0 failed.
- `cargo check` -> exit 0.
- `npx tauri build --debug --no-bundle` -> built `app/src-tauri/target/debug/hermes-companion.exe`.
- Smoke launch: process alive after 8 s, window title "Hermes Companion", Responding=True; stopped by PID.
- grep: no `NotImplemented` in `app/src-tauri/src`; no `remove_file`/`remove_dir` in `app/src-tauri/src`; no `dangerouslySetInnerHTML`, `fetch(`, `XMLHttpRequest` in `app/src`.

## Not done
- No visual inspection of screens; no run against a real Hermes server; keychain commands untested.

## Verification
- Checks run: commands listed above -> results as stated.
- Criteria: AC1 PASS (npm install/build, cargo check exit 0); AC2 PASS (T1 sources + Windows statement); AC3 PARTIAL (chat stream tested against in-process SSE server incl. 401/refused/cancel; not against real Hermes; UI offline state tested with mockIPC); AC4 PASS (parser on real curator report A1..A9; learning-reviewer only on template and synthetic fixtures); AC5 PASS (apply, backup, audit, undo, reject tests); AC6 PASS (64 + 62 tests).
- Assumptions: none new.
