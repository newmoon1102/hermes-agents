# T1: Hermes Agent integration surfaces (official-source research)

Research date: 2026-12-16. All facts below come from pages fetched this session. Source tags [S1]..[S12] map to the Sources section.
Host note: requests to `hermes-agent.nousresearch.com/docs/...` returned HTTP 301 to `hermesagent.com/docs/...` (server-supplied Location header) [S2]. The README [S1] links the docs on `hermes-agent.nousresearch.com`, so content was read from the redirect target. Treat `hermesagent.com` as the canonical docs mirror, but confirm it is Nous-operated (UNVERIFIED ownership).

## 1. Summary / Recommendation

- **Primary: OpenAI-compatible API server** on `http://127.0.0.1:8642` (started by `hermes gateway` with `API_SERVER_ENABLED=true` and `API_SERVER_KEY`). Bearer auth, SSE streaming, plain HTTP (works from Tauri/WebView or Rust `reqwest`), and it also exposes Hermes-specific REST for sessions (`/api/sessions`, `/messages`, `/chat/stream`), cron (`/api/jobs`), skills list (`/v1/skills`), runs with approval (`/v1/runs/{id}/approval`) [S3]. Docs describe it as the choice for "web clients" and language-agnostic HTTP clients [S9].
- **Fallback: Web dashboard REST** (`hermes dashboard`, default `http://127.0.0.1:9119`): `/api/skills`, `/api/memory`, `/api/cron/jobs`, `/api/sessions*`, `/api/config` [S4]. It fills gaps the API server lacks (memory, skill toggles, config) but is documented as deprecated and has a per-launch session-token/ticket model [S4]. Second-level fallback: read the files under `HERMES_HOME` directly (section 3).
- Not recommended as primary: TUI-gateway JSON-RPC over `/api/ws` (`hermes-gateway-v1`) is the richest protocol (approvals, slash commands) [S9] but needs single-use tickets and a handshake (`client.capabilities`) and its message schemas are not fully documented (see Open questions). ACP and MCP-serve target IDEs and messaging, not a chat client.
- **Gaps for the app's goals**: no documented HTTP endpoint to read memory file contents (only `GET /api/memory` on the dashboard returning provider and file sizes [S4]) nor skill file bodies (`GET /v1/skills` / `/api/skills` list names and status [S3][S4]). The viewer for skill bodies and memory text should read the files from disk (section 3), and proposal approvals that edit those files should be written by the app itself (with backup), or staged via Hermes' own `write_approval` mechanism (section 3).
- Windows: native Windows is supported (CLI, gateway, TUI, tools) plus a Windows Desktop app; WSL2 also works [S1][S10].

## 2. Surfaces

### 2.1 OpenAI-compatible API server (primary)
- **Start**: add `API_SERVER_ENABLED=true` and `API_SERVER_KEY=<secret>` to `~/.hermes/.env`, run `hermes gateway`; log line "API server listening on http://127.0.0.1:8642" [S3].
- **Bind/port**: host `127.0.0.1` (`API_SERVER_HOST`), port `8642` (`API_SERVER_PORT`); also `gateway.api_server.*` keys in `config.yaml`; env vars win [S3]. Browser origins via `API_SERVER_CORS_ORIGINS` (default none) [S3] (a Tauri app using Rust-side HTTP avoids CORS; WebView fetch needs the origin allowed).
- **Auth**: `Authorization: Bearer <API_SERVER_KEY>` on every request, required even on loopback. `GET /health` is public [S3].
- **Endpoints** [S3]: `POST /v1/chat/completions` (stateless, full history in `messages`); `POST /v1/responses`, `GET|DELETE /v1/responses/{id}`; `GET /v1/models`; `GET /v1/capabilities`; `GET /v1/skills`; `GET /v1/toolsets`; `GET /health`, `/v1/health`, `/health/detailed` (auth). Hermes-specific: `GET /api/model/options`; runs: `POST /v1/runs`, `GET /v1/runs/{run_id}`, `GET /v1/runs/{run_id}/events`, `POST /v1/runs/{run_id}/stop|approval|clarify|resolve-unknown`; jobs: `/api/jobs` CRUD plus `/pause`, `/resume`, `/run`; sessions: `/api/sessions` CRUD, `/messages`, `/fork`, `/chat`, `/chat/stream`.
- **Streaming**: `"stream": true` returns Server-Sent Events. Chat Completions emits `chat.completion.chunk` plus a named event `hermes.tool.progress` (disable via `gateway.platforms.api_server.tool_progress_events: false`). Responses emits `response.created`, `response.output_text.delta`, `response.completed`. A `:` keepalive comment is sent after 10 s idle; parsers must skip lines starting with `:` [S3].
- **Sessions**: send `X-Hermes-Session-Id` to continue a session on Chat Completions; `X-Hermes-Session-Key` scopes long-term memory; `Idempotency-Key` supported; binding a session owned by another surface (CLI/TUI/messaging) returns HTTP 409 `permission_denied` [S3]. Implication: sessions created in CLI may not be continuable via the API (UNVERIFIED for read-only listing; `/api/sessions` read behavior across surfaces is not stated).
- **Data exposed**: sessions (CRUD, messages), cron jobs, skills list, toolsets, models. Not documented: memory contents, skill file bodies [S3].
- Limits: `max_concurrent_runs` default 10, excess gets HTTP 429 [S3].

### 2.2 Web dashboard: `/api/*`, `/api/ws`, `/api/pty` (fallback)
- **Status**: the standalone dashboard is documented as "deprecated and being removed"; `hermes webapp` or Hermes Desktop recommended for new setups [S4].
- **Start**: `hermes dashboard`; default `http://127.0.0.1:9119`; flags `--port`, `--host`, `--no-open`, `--isolated`; non-loopback binds require a sign-in provider or the server refuses to start [S4]. Install extras for chat: `pip install 'hermes-agent[web,pty]'` (from search summary of mirrors; UNVERIFIED on official page).
- **Auth**: on loopback the dashboard prints a one-use sign-in link valid 60 s (printed only to a terminal); scripts can provision a token with `HERMES_DASHBOARD_SESSION_TOKEN`; remote access via `hermes webapp register` (Nous Portal OAuth), `hermes webapp password`, or OIDC; `GET /api/status` is public and reports `auth_required`/`auth_providers`; CORS allows only the server's own loopback origin, other origins' WebSocket upgrades are refused [S4]. Exact header/cookie used for the REST token is UNVERIFIED (not stated on the fetched page).
- **REST** [S4]: `/api/status`, `/api/config` (GET/PUT), `/api/env`, `/api/sessions` (+ `/stats`, `/search?q=`, `/{id}`, `/{id}/messages`, `/{id}/export`), `/api/cron/jobs` (+ pause/resume/trigger), `/api/skills` (+ `/toggle`, hub search/install), `/api/tools/toolsets`, `/api/model/*`, `/api/mcp/servers`, `/api/memory` (provider, built-in file sizes, reset), `/api/curator`, `/api/logs`, `/api/analytics/usage`, `/api/credentials/pool`, gateway start/stop/restart, ops endpoints. `?profile=<name>` targets an agent profile.
- **`/api/ws`**: chat socket; by default forwards to the agent's gateway (`dashboard.sessions: gateway`); close codes 4403 (guard), 4401 (ticket auth failed), 4513 (gateway unreachable), 4514 (gateway socket ended) [S4]. Protocol is the TUI-gateway JSON-RPC `hermes-gateway-v1`, one single-use ticket per connection [S9]. Methods: `session.create|resume|detach|list|transcript|interrupt|steer`, `prompt.submit|cancel`, `command.dispatch`, `slash.exec`, `complete.slash`, `config.get|set`, `model.options`, `approval.respond`, `clarify.respond`, `runtime.describe`, `client.capabilities`, `ping`. Events: `message.delta`, `message.complete`, `tool.start`, `tool.generating`, `tool.complete`, `gateway.ready`, `request.cancel`. Server-to-client requests include `approval`, `clarify`, `sudo`, `secret`; after `gateway.ready` the client must call `client.capabilities {"server_requests": true}` or they fail immediately [S9]. Parameter/result schemas: UNVERIFIED (not on fetched pages; source files under `tui_gateway/` per [S11]).
- **`/api/pty`**: spawns `hermes --tui` behind a POSIX pseudo-terminal, token-authenticated, accepts `cwd` and `profile` [S4]. On native Windows the Chat tab shows a banner to use WSL2, because it needs a POSIX PTY [S4]. Not suitable for a custom chat UI.

### 2.3 ACP server
- **Start**: `hermes acp`, `hermes-acp`, or `python -m acp_adapter`; `hermes acp --check`, `--version`, `--setup`; needs the `acp` extra [S5].
- **Transport/auth**: JSON-RPC over stdio (logs to stderr); no network port; uses existing provider credentials from `~/.hermes/.env` and `config.yaml` [S5][S9].
- **Exposes**: a curated `hermes-acp` toolset (file, terminal, web, memory, todo, session search, skills, execute_code, delegate_task, vision); excludes messaging delivery and cron management. Sessions can be listed/loaded/resumed/forked; `session/new` is mentioned; the method list is not on the page [S5].
- **Fit**: designed for editors (VS Code, Zed, JetBrains). A Tauri app could spawn it as a child process, but would implement ACP client semantics and permission requests; no cron/skill/memory viewing endpoints. Risk: one client reportedly auto-answers permission requests so the agent can run shell commands without prompting [S5].

### 2.4 MCP server
- Hermes as an MCP server is no longer built in (`hermes mcp serve` only prints the new spelling); install the official plugin with `hermes plugins install mcp-serve`, then run `hermes mcp-serve` as a stdio-style subprocess (command/args launch form; transport not named, inference) [S6].
- Tools: messaging conversations (list/read/wait/send) and optionally Hermes web/browser/vision/image/skills/TTS tools; auth for the server side is not described [S6].
- Hermes as an MCP client is configured under `mcp_servers` in `config.yaml` [S6]. Not useful for a chat client.

### 2.5 CLI / TUI
- `hermes` starts the CLI/TUI; supports multiline editing, slash commands, streaming tool output [S1]. `hermes --tui` is the Ink TUI; `tui_gateway/entry.py` (stdio) or `tui_gateway/ws.py` (WebSocket) run it as a standalone JSON-RPC process; `hermes gateway attach --json` for local clients [S9].
- Useful non-interactive commands: `hermes sessions export --format jsonl|md|html|trace [--redact]` [S8]; `hermes cron list|create|edit|pause|resume|run|...` [S7]; `hermes curator lock` [S12]. Output formats of `list` commands: UNVERIFIED.

### 2.6 Messaging gateway
- `hermes gateway` runs one process connecting Telegram, Discord, Slack, WhatsApp, Signal, Email [S1]. It is also the process that hosts the API server platform (section 2.1) [S3] and `/api/ws` relay target [S4]. Gateway management via dashboard: `POST /api/gateway/start|stop|restart` [S4]. Messaging platforms are out of scope for the app.
- Hermes Desktop (official app) exists: Windows 11 22H2+ (x64/ARM64) via Microsoft Store/`.appinstaller`, can connect to a remote backend through Settings > Machines [S10]. Relevant as a competing/companion product; its wire protocol is UNVERIFIED (the dashboard doc says Desktop signs in once then uses a single-use ticket for `/api/ws` [S4]).

## 3. On-disk layout (`HERMES_HOME`)
Root: `~/.hermes` on Linux/macOS/WSL2; native Windows `%LOCALAPPDATA%\hermes` (override `HERMES_HOME` or installer `-HermesHome`) [S1][S10][S13]. Profiles use `~/.hermes/profiles/<name>/...` [S14].

| Item | Path | Format | Source |
|---|---|---|---|
| Config | `config.yaml` | YAML (non-secret) | [S13] |
| Secrets | `.env` | dotenv (API_SERVER_KEY etc.) | [S3][S13] |
| OAuth creds | `auth.json` | JSON, schema UNVERIFIED | [S13] |
| Identity | `SOUL.md` | Markdown | [S13] |
| Memory | `memories/MEMORY.md` (2,200 chars), `memories/USER.md` (1,375 chars) | Markdown, entries separated by `§`, edited via `memory` tool add/patch/remove | [S14] |
| Skills | `skills/<category>/<skill>/SKILL.md` + optional `references/ templates/ scripts/ examples/ assets/` | Markdown with YAML frontmatter: `name`, `description`, `version`, `platforms`, `metadata.hermes.{tags,category,...}`, `required_environment_variables` | [S12] |
| Skill state | `skills/.bundled_manifest`, `skills/.hub/lock.json`, `.hub/taps.json`, `.hub/audit.log` | hashes/JSON | [S12] |
| Pending writes | `pending/skills/` | staged skill writes awaiting approval when write approval is on | [S12] |
| Sessions | `state.db` (SQLite, WAL; tables `sessions`, `messages`, `messages_fts`, `gateway_routing`) | SQLite | [S8] |
| Legacy sessions | `sessions/sessions.json`, `sessions/saved/*.json` | JSON | [S8] |
| Cron jobs | `cron/jobs.json` (atomic writes), `cron/executions.db`, `cron/output/{job_id}/{timestamp}.md` | JSON / SQLite / Markdown | [S7] |
| Logs | `logs/errors.log`, `logs/gateway.log` | text | [S13] |

Notes: With `write_approval: true`, memory writes are staged and applied after `/memory approve` [S14]; skills write to `pending/skills/` [S12]. This is Hermes' own approval path and may overlap with the app's proposal inbox (design decision for T2). Bundled skills are refreshed on `hermes update` only if unmodified; locally edited copies are skipped permanently [S12]. Direct writes to these files while Hermes runs are not documented as safe (no locking documented for skills/memory; `memory` char limits are enforced only by the tool) - UNVERIFIED.

## 4. Windows / WSL2
- **Native Windows is supported**: PowerShell installer `iex (irm https://hermesagent.com/install.ps1)`; CLI, gateway, TUI, tools run natively without WSL per the README [S1][S10]. Desktop app requires Windows 11 22H2+; WSL2 is the path for Windows 10 / older Windows 11 [S10]. Caveats: the dashboard `/chat` tab (`/api/pty`) needs a POSIX PTY, so use WSL2 for it [S4]; Defender may flag `uv.exe` as a false positive [S1].
- Data dir on native Windows: `%LOCALAPPDATA%\hermes` [S10].
- **Reaching WSL2 from Windows** [S15]: with `networkingMode=mirrored` in `%USERPROFILE%\.wslconfig` (Windows 11 22H2+, then `wsl --shutdown`), a service on `127.0.0.1` or `0.0.0.0` in WSL is reachable at `http://localhost:PORT` from Windows. In NAT mode, default localhost forwarding usually maps `127.0.0.1` binds to Windows `localhost`; otherwise bind `0.0.0.0` in WSL (`API_SERVER_HOST=0.0.0.0`, which still requires `API_SERVER_KEY`) or use the VM IP, or `netsh interface portproxy` plus a firewall rule. WSL files from Windows via `\\wsl$\<distro>\home\<user>\.hermes`: UNVERIFIED (filesystem access is mentioned in the guide's description [S9-index] but details not read).

## 5. Open questions
1. Message schemas for `/api/ws` JSON-RPC (params/results, ticket issuance endpoint) are not in the fetched docs; read `tui_gateway/AGENTS.md`, `tui_gateway/contracts/` and `rpc_dispatch.py` in the repo [S11] if the app later needs approvals via the gateway.
2. REST token transport for the dashboard (header vs cookie) and how a non-browser client obtains a token other than `HERMES_DASHBOARD_SESSION_TOKEN`.
3. Whether `/api/sessions` (API server) lists sessions created by CLI/TUI (the 409 rule suggests binding is restricted, listing is not stated).
4. Payload shapes for `GET /v1/skills`, `/api/jobs`, `/api/sessions` (no examples fetched): the client should treat them as loosely typed and be configurable.
5. Is `hermesagent.com` the official Nous-operated docs host (the nousresearch.com host 301s there)?
6. Safe concurrent editing of `skills/` and `memories/` while Hermes runs; interplay with Hermes' `write_approval`/`pending/skills/`.
7. `skills/` read content over HTTP: no endpoint found; disk read required, which for WSL needs a `\\wsl$` path or a mounted/synced copy.

## 6. Sources
- [S1] https://github.com/NousResearch/hermes-agent (README: install, Windows, interfaces, config paths)
- [S2] https://hermes-agent.nousresearch.com/docs (301 to https://hermesagent.com/docs)
- [S3] https://hermesagent.com/docs/user-guide/features/api-server (official path: https://hermes-agent.nousresearch.com/docs/user-guide/features/api-server)
- [S4] https://hermesagent.com/docs/user-guide/features/web-dashboard (official path: https://hermes-agent.nousresearch.com/docs/user-guide/features/web-dashboard)
- [S5] https://hermesagent.com/docs/user-guide/features/acp
- [S6] https://hermesagent.com/docs/user-guide/features/mcp
- [S7] https://hermesagent.com/docs/user-guide/features/cron
- [S8] https://hermesagent.com/docs/user-guide/sessions
- [S9] https://hermesagent.com/docs/developer-guide/programmatic-integration (also https://hermes-agent.nousresearch.com/docs/assets/files/llms-ad6f7449304783d24c9c0a6038e835f3.txt for the docs index and WSL guide link)
- [S10] https://hermesagent.com/docs/getting-started/installation
- [S11] https://github.com/NousResearch/hermes-agent/tree/main/tui_gateway (directory listing only)
- [S12] https://hermesagent.com/docs/user-guide/features/skills
- [S13] https://hermesagent.com/docs/user-guide/configuration (first 100k of ~330k chars read)
- [S14] https://hermesagent.com/docs/user-guide/features/memory
- [S15] https://hermesagent.com/docs/user-guide/windows-wsl-quickstart
- Brief: C:\Project\AI-TEST\hermes-agents\.orchestrator\runs\20261216-002852\brief.md

## Verification
- Checks run: re-read each section against fetched page results; every factual bullet carries an [S#] tag or is marked UNVERIFIED; no placeholders remain → PASS. Raw README fetch (raw.githubusercontent.com) returned HTTP 429, so README facts come from the github.com page summary.
- Criteria: C1 PASS (each of API server, dashboard/ws/pty, ACP, MCP, CLI/TUI, gateway has >=1 source URL: S3, S4/S9, S5, S6, S1/S9/S8, S1/S3/S4); C2 PASS (primary API server `:8642` `/v1/chat/completions` stream, `/api/sessions`, `/api/jobs`, `/v1/skills`; fallback dashboard `:9119` `/api/skills`, `/api/memory`, `/api/cron/jobs`, `/api/sessions`); C3 PASS (section 3 table with paths/formats, unknown formats marked UNVERIFIED); C4 PASS (native Windows supported + Desktop; WSL2 alternative; section 4); C5 PASS (uncited items explicitly marked UNVERIFIED).
- Assumptions: docs read from hermesagent.com because hermes-agent.nousresearch.com 301-redirects there; web-fetch summaries are model-condensed, so exact wording/field names should be spot-checked against the source before coding (especially JSON-RPC schemas).
