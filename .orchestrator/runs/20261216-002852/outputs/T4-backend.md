# T4: Rust backend (change record)

Scope: `app/src-tauri/` only. Contract (`model.rs`, command names, argument names, camelCase fields) unchanged. `app/src/`, `app/mock/` and `package.json` not touched.

## Files changed (grouped)

**Core modules (new; no Tauri types, unit-testable)**
- `src/util.rs`: injectable `Clock`, sha256 hex, RFC 3339 helpers, audit actor (`{USERNAME|USER}@hermes-companion`).
- `src/settings.rs`: defaults (`%LOCALAPPDATA%\hermes` / `~/.hermes`, T2 §3.3 endpoint defaults), `validate` (URLs, endpoint paths, profile, roots, timeouts), `validate_root` (rejects relative paths, drive root, home dir), `effective_home` (profile), JSON load/save (atomic) in `app_config_dir/settings.json`.
- `src/secrets.rs`: keyring 4.2 `Entry` (service `hermes-companion`, accounts `api-key` / `dashboard-token`), read-only env fallback `HERMES_COMPANION_API_KEY` / `HERMES_COMPANION_DASHBOARD_TOKEN`. Keychain failure gives `E_KEYCHAIN` with a message naming the env var. No function returns a secret to the UI.
- `src/fs_guard.rs`: `check_raw` (empty, NUL, `\\?\` / `\\.\`, ADS colon, `..`), `guard_read`, `guard_write_existing`, `guard_write_new` (canonical root prefix, component-wise and case-insensitive on Windows; final-component symlink/junction refusal; `skills`+`synced` refusal; `.md` only; `.env`/`auth.json`/`config.yaml`/`*.db*` refused; 2 MiB cap), `atomic_write` (NamedTempFile in the same dir, `sync_all`, `persist`), `backup_copy` (`create_new`, `-1`, `-2` suffixes), `free_sibling_name`.
- `src/audit.rs`: append-only JSONL (`OpenOptions::append` + `sync_data`), any failure is `E_AUDIT`; `list` newest-first with `beforeId` paging; `find`.
- `src/hermes/{mod,endpoints,sse,client,normalize}.rs`: base-URL validation (http/https, no userinfo/path/query, loopback unless `allowRemote`, remote requires https), endpoint join with origin check and `{id}` percent-encoding; incremental SSE parser (byte-buffered, skips `:` comments); reqwest client (`redirect::Policy::none()`, `no_proxy()`, sensitive auth header), `stream_chat(cfg, key, params, sink)` with `ChatSink` trait, idle timeout, status mapping (401/403 `E_AUTH`, 409 `E_SESSION_OWNED`, 429 `E_BUSY`, 3xx `E_HTTP` "redirect refused", connect `E_UNREACHABLE`, timeout `E_TIMEOUT`, mid-stream drop `E_PROTOCOL`), key redaction in every error; `get_json`, `probe`, `model_ids`; loose normalizers (key aliases + `raw`).
- `src/library/{mod,skills,memory,cron,files}.rs`: skill scan (`skills/**/SKILL.md` to depth 4, `pending/skills`, `.hub`/synced/pending read-only, minimal frontmatter reader), memory (`§` split, limits 2,200/1,375), cron (`cron/jobs.json`, `cron/output/{id}/*.md` newest first, max 50, job-id validation), guarded `hermes_file_read` (extension allowlist, `.env`/`auth.json`/`*.db` denied, >2 MiB → `E_LIMIT`, or tail for `logs/` with `truncated=true`).
- `src/proposals/{mod,parser,resolve,diff,apply,inbox,service}.rs`: T2 §5 grammar parser, target resolution, `similar` diff hunks (3 lines context), apply planning (replace / insertAfterSection / appendEntry / createFile, exact-once, CRLF normalization, memory char limits), write step (backup → atomic write → re-hash), inbox persistence (`app_data_dir/inbox/inbox.json` + `inbox/docs/{docId}.md`), and `ProposalService` (import, preview, approve/acknowledge, reject, undo).

**Tauri layer (rewritten)**
- `src/lib.rs`: module list; `setup` creates `app_config_dir` / `app_data_dir` and manages `AppState`; same 24-command `generate_handler!`; dialog plugin registered.
- `src/state.rs`: `AppState` (paths, settings `RwLock`, `Arc<AuditLog>`, `Mutex<ProposalService>`, stream handles, clock).
- `src/error.rs`: `AppError::NotImplemented` removed; `CommandError::new/with_detail/io`, `err`, `redact`, `redact_error`.
- `src/commands/{app,settings,secrets,chat,sessions,library,cron,proposals,audit}.rs`: 24 command bodies (thin adapters).

**Tests (new)**
- `tests/common/mod.rs`, `tests/parser_real_samples.rs`, `tests/apply.rs`, `tests/path_guard.rs`, `tests/audit.rs`, `tests/no_delete.rs`, `tests/chat_stream.rs`.
- Fixtures: `tests/fixtures/T1-skill-audit.md`, `learning-reviewer.agent.md`, `skill-curator.agent.md` (byte copies; each test compares against the ROOT original when it exists), `learning-review-sample.md` (synthetic, T4-written), `sse/basic.txt`, `sse/keepalive.txt`.

**Unchanged:** `Cargo.toml`, `Cargo.lock`, `build.rs`, `tauri.conf.json`, `capabilities/default.json`, `src/model.rs`, `src/main.rs`.

## Commands implemented

| # | Command | File | Test that covers the logic |
|---|---|---|---|
| 1 | `app_info` | commands/app.rs | none (Tauri runtime only; reads state paths) |
| 2 | `settings_get` | commands/settings.rs | `path_guard::rejects_root_too_broad` (settings validation); default/load in settings.rs |
| 3 | `settings_save` | commands/settings.rs | `chat_stream::rejects_non_loopback_without_allow_remote` (URL validation it calls) |
| 4 | `secret_status` | commands/secrets.rs | none (would touch the real OS keychain; see Open issues) |
| 5 | `secret_set` | commands/secrets.rs | none (same) |
| 6 | `secret_clear` | commands/secrets.rs | none (same) |
| 7 | `connection_test` | commands/settings.rs | `client::probe`/`get_json` share the error mapping tested in `chat_stream::maps_*` |
| 8 | `chat_send` | commands/chat.rs | `chat_stream::streams_deltas_from_mock_server`, `skips_keepalive_comments`, `tool_progress_event_passthrough`, `stream_end_without_done_marker`, `sends_bearer_and_session_header`, `maps_401_to_e_auth`, `maps_409_*`, `maps_429_*`, `reports_unreachable_when_no_server`, `refuses_redirect` |
| 9 | `chat_stop` | commands/chat.rs | `chat_stream::stop_aborts_stream` (task abort, server sees the stream dropped) |
| 10 | `sessions_list` | commands/sessions.rs | normalizer in hermes/normalize.rs (no dedicated test) |
| 11 | `session_messages` | commands/sessions.rs | same |
| 12 | `skills_list` | commands/library.rs | none dedicated |
| 13 | `memory_read` | commands/library.rs | `apply::memory_append_and_limit` (limits, `§` format) |
| 14 | `cron_list` | commands/cron.rs | none dedicated |
| 15 | `cron_outputs` | commands/cron.rs | none dedicated |
| 16 | `hermes_file_read` | commands/library.rs | guard functions in `path_guard::*` |
| 17 | `proposals_import` | commands/proposals.rs | `parser_real_samples::*`, `agent_file_import_finds_nothing`, `audit::every_action_appends_audit` |
| 18 | `proposals_list` | commands/proposals.rs | `apply::approve_creates_backup_then_applies` (via `svc.list()`) |
| 19 | `proposal_doc_get` | commands/proposals.rs | `apply::*` (via `svc.doc()`) |
| 20 | `proposal_preview` | commands/proposals.rs | `parser_real_samples::learning_synthetic_patch`, `apply::old_must_match_once`, `refuses_*` |
| 21 | `proposal_approve` | commands/proposals.rs | `apply::approve_creates_backup_then_applies`, `backup_name_collision_suffix`, `stale_hash_refused`, `insert_after_section`, `create_file_refuses_existing`, `crlf_target_matching`, `atomic_write_failure_leaves_target`, `curator_block_acknowledge_writes_nothing`, `audit::audit_failure_aborts_apply` |
| 22 | `proposal_reject` | commands/proposals.rs | `apply::reject_changes_nothing` |
| 23 | `apply_undo` | commands/proposals.rs | `apply::undo_restores_backup`, `undo_refused_when_target_changed`, `undo_created_file_renames_not_deletes` |
| 24 | `audit_list` | commands/audit.rs | `audit::every_action_appends_audit` (paging, newest first) |

Events emitted by `chat_send` / `chat_stop`: `run:status`, `chat:delta`, `chat:tool`, `chat:done`, `chat:error` with the T2 payload structs; every `chat:error` is followed by `run:status=error`.

## Commands run

| Command (cwd `app/src-tauri`) | Exit | Key output |
|---|---|---|
| `cargo test --no-run` (warm-up, before the rewrite) | 101 | compile error from the half-edited `error.rs`; used only to pre-build dependencies |
| `cargo check` | 0 | `Finished dev profile`; 0 warnings, 0 errors |
| `cargo test --no-run` | 0 | 0 warnings |
| `cargo test` | 0 | unit 10 passed; apply 17; audit 3; chat_stream 12; no_delete 1; parser_real_samples 11; path_guard 8; doc-tests 0. Total 62 passed, 0 failed, 0 ignored |
| `cargo test --test path_guard --test apply -- --nocapture rejects_symlink atomic_write` | 0 | both passed with no `skip:` line, so the junction/symlink escape and the failed-rename cases really ran on this machine |
| `cargo test 2>&1 \| grep -c "^warning"` | 0 | `0` |
| Python check of `capabilities/default.json` against `gen/schemas/acl-manifests.json` and `desktop-schema.json` | 0 | all 26 identifiers exist (`__app-acl__` has `allow-*` for the 24 commands; `core:event` has `allow-listen`, `allow-unlisten`); `checked 26`, no `MISSING` |
| `grep -rn "NotImplemented\|not implemented" app/src-tauri/src` | 1 | no match |
| `grep -rn "remove_file\|remove_dir" app/src-tauri/src app/src-tauri/tests` | 0 | only `tests/no_delete.rs:1` and `:14` (the scanner's own comment and search string) |
| `grep -c "#[tauri::command]" src/commands/*.rs` (summed) | 0 | 24 |

Fix rounds used: 0 (first full test run was green).

## Deviations from T2
- **Synced check order.** The `skills`+`synced` refusal runs before the root check, so a synced target reports `E_READ_ONLY_TARGET` even when it is also outside the roots (a more useful message). T2 §6.4 lists it as step 5.
- **Refusals are audited.** Every approve that is refused by a check (Old not found/not unique, path denied, limit) appends an `apply_failed` entry with `errorCode`. No `apply_intent` is written in that case. A stale-hash refusal is not audited, because the UI is expected to re-preview.
- **Extra parse codes.** `E_FENCE_UNCLOSED` (error: an Old/New fence is not closed inside the block) and `W_NO_SECTION` (document warning: the format was detected but the `## Proposals` / `## Actions (ranked)` section is missing).
- **Import dedupe.** Importing a file whose SHA-256 is already in the inbox returns the existing document and audits an `import` entry with "already imported as {docId}".
- **Picker vs path import.** Files chosen in the native picker are imported without the read-root guard, because the user picked them explicitly; the 2 MiB cap and UTF-8 checks still apply. A non-null `path` argument must pass `guard_read` against `hermesHome` plus `allowedRoots`, as T2 §3.2 says.
- **Status rules.** Approve is accepted for `pending`, `failed` and `undone` blocks (re-apply after undo). Reject is accepted for `pending`, `invalid` and `failed`.
- **Mid-stream drop** maps to `E_PROTOCOL` ("connection dropped during the stream"). T2 does not name a code for it.
- **reqwest `no_proxy()`.** System proxies are bypassed so the key only ever goes to the configured origin.
- **Chat tests use the in-process axum mock** (allowed by T2 §8.1). The Node mock was not run.
- **New-file parents.** `createFile` creates missing parent directories, but only after the nearest existing ancestor has passed the guard inside an allowed root. Resolution falls back to the single allowed root when no candidate parent exists yet.

## Open issues
- **Secrets commands untested.** `secret_status`, `secret_set` and `secret_clear` have no automated test, because a test would write to the real Windows Credential Manager. The keyring 4.2 API usage (`Entry::new`, `get_password`, `set_password`, `delete_credential`, `Error::NoEntry`) compiles and follows the crate source. Manual QA is needed.
- **Thin adapters untested.** `app_info`, `connection_test`, `sessions_list`, `session_messages`, `skills_list`, `cron_list` and `cron_outputs` are not covered by integration tests through the Tauri runtime. The logic they call (client error mapping, normalizers, guards) is covered only partly. Suggested next step: run the Node mock (`npm run mock`) with `npm run tauri dev`.
- **Profile vs allowedRoots.** With `profile` set, disk reads use `HERMES_HOME/profiles/{name}`, but the default `allowedRoots` is the base `hermesHome`. Memory writes therefore still pass the guard, because the profile dir is under the base. This is fine, but note it for the T5 Settings UI.
- **`app/dist/` changed.** `app/dist/*` has mtimes newer than this task card. It was not written by T4; it is the output of the concurrent T5 `npm run build`.
- **Source content.** The source files contained no instructions aimed at this agent beyond their role templates, which were treated as format data.

## Round 1 fixes
Review round 1 (`review/r1/findings.md`, `triage.md`) assigned F1, F3, F4, F7, F8 and F9 to T4. All edits are in `app/src-tauri/`. No command name, argument shape or serialized field changed.

| Finding | Fix | Files | Tests (all pass) |
|---|---|---|---|
| F1 UNC/SMB leak | New `unc_server_share` detects a leading pair of separators (`\\`, `//` or mixed). `check_raw` now refuses every UNC/`//host` path. `check_raw_roots(raw, roots)` admits one only when its server+share equals a configured root's (case-insensitive; a verbatim `\\?\UNC\` root is mapped to `\\`). New `precheck(candidate, roots)` = raw checks + a lexical under-root check against the configured roots or their canonical forms. `guard_read`, `guard_write_existing` and `guard_write_new` call it before any `symlink_metadata`, `exists` or `canonicalize`; the canonical re-check after `canonicalize` is unchanged. `resolve_target` uses `check_raw_roots` with allowedRoots + HERMES_HOME. | `src/fs_guard.rs`, `src/proposals/resolve.rs` | `path_guard::rejects_unc_before_any_fs_access` (5 UNC forms × check_raw/guard_read/guard_write_existing/guard_write_new/precheck, plus UNC-root allow/deny cases), `path_guard::lexical_root_check_precedes_fs`, `apply::refuses_unc_target` (preview + approve + `import_path` read path) |
| F3 truncated/error streams | EOF without `[DONE]` completes only if a `finish_reason` arrived; otherwise `E_PROTOCOL`. A top-level `error` object (an object or a string) in a data event stops the stream and becomes `ChatEvent::Error` + `Status(Error)`: `E_AUTH` for status 401/403, `E_BUSY` for 429, otherwise `E_HTTP`, with `type: message` as the detail (≤500 chars, redacted by `stream_chat`). | `src/hermes/client.rs` | `chat_stream::truncated_stream_is_protocol_error`, `upstream_error_event_is_reported`, `stream_end_without_done_marker_after_finish_reason` (renamed; still Done because the fixture has `finish_reason: stop`) |
| F4 audit failure after write | The `apply_intent` entry now also records the expected `hashAfter` (sha256 of the planned bytes) and the action. After a successful write, the status is set to Applied **before** the final `apply` append. That append is retried once; if it still fails, approve returns success (logged to stderr as a warning), and `auditId` is the intent id. `undo` accepts that intent if it is not superseded (no later apply/apply_failed/apply_intent/undo for the block). The backup is found as the newest regular-file sibling `<file>.bak.*` whose sha256 equals `hashBefore` (no hashBefore = created file → renamed aside). Undo likewise sets Undone before its audit append. `AuditLog::set_fail_after(Option<usize>)` is a `#[doc(hidden)]` test hook; the app never calls it. | `src/proposals/service.rs`, `src/audit.rs` | `audit::final_audit_failure_keeps_apply_undoable` (only the 2nd append and its retry fail), `audit::recorded_intent_is_not_undoable`; `audit_failure_aborts_apply` (intent failure) still passes |
| F7 stream handle leak | `chat_send` spawns the task behind a `tokio::sync::oneshot` start gate. The task awaits the gate before doing anything, so it cannot reach its `remove(&sid)`. The gate opens only after the `StreamHandle` is inserted and the lock is released. A fast-failing task therefore always runs `remove` after the insert. If the sender were dropped without sending, the task would return without touching the map. | `src/commands/chat.rs` | Reasoning (above). `chat_send` needs a Tauri `AppHandle`, so no integration test; the stream logic itself is covered by `chat_stream` |
| F8 undo rename replace race | `free_sibling_name` + `std::fs::rename` were replaced with `rename_to_free_sibling`, which loops over candidate names using `rename_noclobber`. That uses `tempfile::TempPath::try_from_path(..)` with cleanup disabled **before** anything else, then `persist_noclobber`: Windows `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`; Linux/macOS `renameat2(RENAME_NOREPLACE)`, else hard link + unlink of the old name. A name taken at rename time gives `AlreadyExists` → next `-n` suffix. On failure, `keep()` resets the Windows temporary attribute. | `src/fs_guard.rs`, `src/proposals/service.rs` | `apply::undo_rename_never_replaces_existing` (primitive refuses an existing destination, both files intact; undo with an occupied `.undone.TS` name keeps the user file and uses `-1`); `undo_created_file_renames_not_deletes` still passes |
| F9 `..` session id | `endpoints::join` refuses an empty, `.` or `..` id with `E_CONFIG` before substituting `{id}`. Other ids stay percent-encoded (`/` and `%` included). | `src/hermes/endpoints.rs` | `chat_stream::endpoint_join_rejects_dot_ids` |

Commands run for round 1 (in `app/src-tauri`):
- `cargo check` → exit 0, 0 warnings.
- `cargo test` → exit 0, 71 passed / 0 failed: unit 10, apply 19, audit 5, chat_stream 15, no_delete 1, parser_real_samples 11, path_guard 10. The build showed no compiler warnings.
- `cargo test --test apply --test path_guard --test audit -- --nocapture` → no `skip:` lines. The only stderr line is the expected F4 warning from `final_audit_failure_keeps_apply_undoable`.
- grep `src/` for `remove_file|remove_dir|std::fs::rename` → none; grep for `NotImplemented` → none.

Round 1 notes:
- The F4 fallback returns the intent id as `auditId`. If the T5 Audit screen offers Undo only on `apply` rows, an intent-only change can be undone from the Inbox result but not from the Audit list. T5 may want to show Undo for an `apply_intent` row that has no matching `apply` row. This needs no backend contract change.
- In `rename_noclobber`'s non-Linux/macOS Unix fallback, tempfile unlinks the old name after hard-linking it. That removes the old name of a file that still exists under its new name; it is not a data delete, and there is no `remove_*` call in `src/`.
- Windows note for F1: a candidate whose 8.3 short-name form differs from the configured root's long form fails the lexical check and is refused (fail-closed). Every path the app builds is joined onto a configured root, so this does not happen in normal use.

## Verification
- Round 1 checks: `cargo check` → exit 0, 0 warnings; `cargo test` → exit 0, 71/71 passed (unit 10, apply 19, audit 5, chat_stream 15, no_delete 1, parser_real_samples 11, path_guard 10); `--nocapture` → no skips; no `remove_*`/`std::fs::rename`/`NotImplemented` in `src/`. F1/F3/F4/F7/F8/F9 are mapped in "Round 1 fixes" (F7 by reasoning).
- Original run checks: `cargo check` → exit 0, 0 warnings; `cargo test` → exit 0, 62/62 passed (unit 10, apply 17, audit 3, chat_stream 12, no_delete 1, parser_real_samples 11, path_guard 8); targeted `--nocapture` run → no skips; permission identifiers checked against `gen/schemas` → 26/26 present; grep for `NotImplemented` → none; grep for `remove_file|remove_dir` → only the scanner test itself; `find -newer T4.md` outside `app/src-tauri` → only `app/dist` (T5), plus OUT.
- Criteria:
  - C1 PASS: `cargo check` exit 0; `cargo test` exit 0 with 71 passed, 0 failed after round 1 (62 originally).
  - C2 PASS: grep finds no `NotImplemented` or "not implemented" in `src/`; 24 `#[tauri::command]` with bodies.
  - C3 PASS: `parser_real_samples::curator_whole_document` gives 9 blocks A1..A9 at lines 145, 165, 182, 190, 197, 204, 211, 224, 230, 0 errors, and `W_EXTRA_FIELD` at 161/178/186. The A1/A4/A7/A9 tests also pass, and the fixture is byte-compared with `.harness/work/curator-run/outputs/T1-skill-audit.md`.
  - C4 PASS:
    - success + backup + audit: `approve_creates_backup_then_applies`
    - Old not unique: `old_must_match_once`
    - path traversal: `refuses_path_traversal`, `path_guard::rejects_dotdot`; UNC (round 1): `refuses_unc_target`, `path_guard::rejects_unc_before_any_fs_access`
    - synced cache: `refuses_synced_target`, `path_guard::rejects_skills_synced_any_case`
    - reject = no change: `reject_changes_nothing` (bytes, mtime, no `.bak`, audit `reject`)
    - undo: `undo_restores_backup`, `undo_created_file_renames_not_deletes`
  - C5 PASS: `streams_deltas_from_mock_server` (success), `maps_401_to_e_auth` (also checks key redaction), `reports_unreachable_when_no_server` (connection refused), `stop_aborts_stream` (cancel; the server observes the dropped stream); round 1 adds `truncated_stream_is_protocol_error` and `upstream_error_event_is_reported`.
  - C6 PASS: every write is under `app/src-tauri/` plus OUT. Test writes go to `tempfile` dirs only. Fixtures were copied with `cp` from ROOT, which only read the originals.
  - C7 PASS: `remove_file`/`remove_dir` appear only in `tests/no_delete.rs`, as the strings it scans for. `src/` has zero calls. Temp files are cleaned by tempfile's drop guard, and undo of a created file renames it to `.undone.TS`.
- Assumptions:
  - assumed: the deviations listed above are within T2's intent, and none changes the T5-facing contract.
  - assumed: `atomic_write_failure_leaves_target` simulates the failure with a read-only target on Windows (the rename over it fails) and a read-only directory on Unix. It prints a `skip:` line if the platform still allows the write; it did not skip here.
