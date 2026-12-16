# Brief: Hermes desktop app (Tauri + React)
## Original request
xây dựng hermes desktop app
(answers to intake questions: purpose = "Client Hermes Agent (NousResearch)"; tech = "Tauri + React"; scope = "Đầy đủ có duyệt đề xuất")

## Goal
Build a desktop client (Tauri 2 + React + TypeScript) for NousResearch's Hermes Agent: chat with the agent, browse sessions, view skills/memory/cron, and review and approve proposals (skill/memory updates, e.g. from learning-reviewer and skill-curator in this folder) before they are written to disk.

## Expected outputs
- `app/` — runnable Tauri 2 + React + TS project in `C:\Project\AI-TEST\hermes-agents\app\`
- `outputs/T2-architecture.md` — architecture + feature spec (English)
- `app/README.md` — setup, run, build, connection config (English)
- Reply to user in Vietnamese; UI strings in Vietnamese with English identifiers.

## Scope
- In scope: connection settings (URL/token, local), chat with streaming, session list/history, skills and memory viewer, cron viewer, proposal inbox (parse Markdown proposals in the learning-reviewer / skill-curator OUT format), diff preview, approve/reject, apply with backup to `.bak` and an audit log, dark/light theme.
- Out of scope: installing or hosting Hermes itself, messaging-platform gateways, auto-update, code signing, packaged installer distribution.

## Constraints
- Toolchain on this machine: node 24, npm 11, cargo/rustc 1.100, Python via `py -3`; Windows 11. Not a git repo.
- Never write to `~/.claude` or any skill directory except through an explicit user approval in the app; synced skills are a read-only cache.
- No secrets committed; tokens kept in OS keychain or app config outside the repo.
- Hermes integration surface must be based on official docs (T1), not guesses; where unverified, mark it and make it configurable.
- Existing files in this folder (README.md, WORK-LANES.md, agents/, tools/) must not be modified.

## Acceptance criteria (measurable)
1. `npm install` and `npm run build` in `app/` succeed; `cargo check` in `app/src-tauri` succeeds.
2. T1 lists each Hermes integration surface with a source URL and states Windows support honestly.
3. App connects to a configurable Hermes endpoint and streams a chat reply; with no server it shows a clear error (verified by a mock server test).
4. Proposal inbox parses the Proposals format of `agents/learning-reviewer.md` and Actions format of `agents/skill-curator.md` (tested on a sample and on `.harness/work/curator-run/outputs/T1-skill-audit.md`).
5. Approve writes a timestamped backup, then applies; reject changes nothing; every action is appended to an audit log. Covered by an automated test.
6. Unit tests for the parser and apply logic pass.

## Assumptions
- [assumption] Hermes exposes an HTTP API (OpenAI-compatible API server and/or dashboard WebSocket JSON-RPC); the exact contract comes from T1. (reason: search summaries mention an API server adapter and `/api/ws`; unverified)
- [assumption] Hermes may run only on Linux/macOS/WSL2; the app talks to it over HTTP so it can live in WSL. (to be confirmed in T1)
- [assumption] Package name `hermes-desktop`, app dir `app/`.

## Open questions
- None blocking; T1 may raise BLOCKED if Hermes has no remote API.
