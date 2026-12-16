# Hermes Companion

Desktop companion (Tauri 2 + React + TypeScript) for [Hermes Agent](https://github.com/NousResearch/hermes-agent). It chats with a Hermes API server, browses sessions, skills, memory and cron jobs, and lets you review and approve proposals (from `learning-reviewer` / `skill-curator`) before anything is written to disk. It is a lightweight companion, not a replacement for the official Hermes Desktop.

UI language: Vietnamese (`src/i18n/vi.ts`). Design spec: `.orchestrator/runs/20261216-002852/outputs/T2-architecture.md`.

## Requirements
Node >= 24, Rust >= 1.94, Windows 11 (WebView2). Python is not needed.

## Run
```powershell
npm install
npm run mock          # optional: fake Hermes API on 127.0.0.1 (see mock/hermes-mock.mjs)
npm run tauri dev     # development window
npx tauri build --debug --no-bundle   # standalone exe: src-tauri/target/debug/hermes-companion.exe
```

## Connect to Hermes
Start Hermes' API server (`API_SERVER_ENABLED=true`, `API_SERVER_KEY=...`, default `http://127.0.0.1:8642`), then open Settings, enter the base URL and key, and press the connection test. The key is stored in the OS keychain, never in the repo. Set `HERMES_HOME` in Settings so the Skills, Memory and Cron screens can read files from disk (Hermes exposes no HTTP endpoint for those bodies).

## Chat with Claude (Anthropic API)
In Settings, under "Chat với Claude", set **Chat qua** to *Claude (api.anthropic.com)*, pick a model (default `claude-opus-5-5`) and store your Anthropic API key in the key field (OS keychain, or the `HERMES_COMPANION_ANTHROPIC_KEY` environment variable). Chat then goes straight to `https://api.anthropic.com/v1/messages` (streaming, `x-api-key`, `anthropic-version: 2023-06-01`); the endpoint is fixed in the code, so `allowRemote` is not needed and Hermes does not have to be running.
- The full visible conversation is sent on every turn and billed to your Anthropic account. The app keeps no Claude session: closing it or switching provider starts fresh.
- Sessions, Skills, Memory and Cron still depend on Hermes and are unaffected by this setting.
- A `refusal` stop reason is shown as an error. The server-side `fallbacks` option is not used.
- Not verified against the live API (tests use a local mock): the first real request is the check. A 401 means the key was rejected; a 400 usually means a wrong model id.

## Tasks (Hermes agent runs)
The **Giao việc** screen hands a job to the Hermes agent through its runs API and follows it live: `POST /v1/runs` (`{"input": ...}`), events from `GET /v1/runs/{id}/events` (resumed from the last `seq` if the connection drops), `POST /v1/runs/{id}/stop`, and `POST /v1/runs/{id}/approval` for actions Hermes asks permission for (once / session / always / deny). Hermes executes the work with its own tools; this app never reads, writes or runs anything for a task itself. Checked against the Hermes source (`gateway/platforms/api_server_runs.py`), not yet against a running Hermes.
- Tasks are listed for the current app session only (no list endpoint is used); a stream lost mid-run offers "Làm mới trạng thái".
- Not implemented: steering a running task (`/steer`) and answering clarify prompts (`/clarify`).
- To use a Claude Pro/Max subscription, log in through Hermes (`hermes model`, option 1) and keep the provider on Hermes. The app does not hold subscription tokens.

## Proposals
Import a Markdown report in the `learning-reviewer` or `skill-curator` format into the Inbox.
- `learning-reviewer` proposals: the app shows a diff and the target path; **Approve** needs an explicit confirm, creates `<file>.bak.<timestamp>`, writes atomically, and appends to the audit log. **Undo** restores from the backup. **Reject** changes nothing.
- Refused: targets under `skills/synced` (read-only cache), paths outside the allowed roots, `Old:` text that does not match exactly once.
- `skill-curator` actions are acknowledge-only; the app never edits files for them.
- The app never deletes user files.

## Tests
```powershell
npm test              # 96 frontend tests (vitest)
npm run build         # type-check + vite build
npm run test:rust     # 86 Rust tests (parser, apply, path guard, chat stream, audit, no-delete)
npm run check:rust
```

## Not verified
- UI not inspected visually beyond a launch smoke test (window opens and responds).
- `secret_*` commands (OS keychain) have no automated test; check manually.
- Real Hermes server not tested; only the in-repo mock. Hermes field names come from third-party-summarised docs (see T1, items marked UNVERIFIED).

## Known issues
None recorded. The two issues deferred after review (undo of an apply whose audit entry was not written; Stop then a quick resend) are fixed.
