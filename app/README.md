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

## Proposals
Import a Markdown report in the `learning-reviewer` or `skill-curator` format into the Inbox.
- `learning-reviewer` proposals: the app shows a diff and the target path; **Approve** needs an explicit confirm, creates `<file>.bak.<timestamp>`, writes atomically, and appends to the audit log. **Undo** restores from the backup. **Reject** changes nothing.
- Refused: targets under `skills/synced` (read-only cache), paths outside the allowed roots, `Old:` text that does not match exactly once.
- `skill-curator` actions are acknowledge-only; the app never edits files for them.
- The app never deletes user files.

## Tests
```powershell
npm test              # 70 frontend tests (vitest)
npm run build         # type-check + vite build
npm run test:rust     # 71 Rust tests (parser, apply, path guard, chat stream, audit, no-delete)
npm run check:rust
```

## Not verified
- UI not inspected visually beyond a launch smoke test (window opens and responds).
- `secret_*` commands (OS keychain) have no automated test; check manually.
- Real Hermes server not tested; only the in-repo mock. Hermes field names come from third-party-summarised docs (see T1, items marked UNVERIFIED).

## Known issues (deferred after review)
- If the audit log cannot be written after a successful apply, the backend can still undo from the intent entry, but the UI offers Undo only for `apply` entries, so that undo is unreachable once you leave the Inbox screen.
- Pressing Stop while `chat_send` is still pending and sending again very quickly can leave the first stream running (one shared stop flag in `ChatScreen.tsx`).
