# Hermes Local Agent

A self-contained desktop agent (Tauri 2 + React + TypeScript). It runs its own agent loop on the
Anthropic Messages API with tool use and runs its own tools on your machine. It does not need, and is
not connected to, any Hermes server or Nous Research software.

## What it does
- **Chat agent**: talks to `https://api.anthropic.com/v1/messages` (streaming, `x-api-key`, `anthropic-version: 2023-06-01`). The model can call tools; you see a timeline of every call.
- **Tools**: `list_dir`, `read_file`, `search_files` (free), `write_file`, `edit_file`, `run_command`, `skill_save` (each asks your approval), `memory_add`, `skill_view`.
- **Sessions**: every conversation is saved and can be continued.
- **Memory**: `MEMORY.md` and `USER.md`, injected into the system prompt (capped); editable in the Memory screen.
- **Skills**: your own `SKILL.md` files, listed to the model, loaded on demand.
- **Schedules**: interval or daily prompts; they run only while the app is open and are read-only.
- **Inbox / Audit**: import proposals (`learning-reviewer`, `skill-curator`), review diffs, apply with backup and undo.

## Run
```powershell
cd app
npm install
npm run tauri dev
```
Then open Settings, paste your Anthropic API key (stored in the OS keychain, or set `ANTHROPIC_API_KEY`), and **add at least one workspace folder**. Without a workspace folder the file and shell tools refuse to run.

## Security model
- **Approvals**: `write_file`, `edit_file`, `run_command` and `skill_save` stop and show the exact diff or command. Choices: allow once, allow this exact call for the session, deny. There is no persistent "always" and no wildcard.
- **Paths**: file tools only touch the configured workspace folders (and read the app's own data folder). `..`, symlinks/junctions, UNC paths and alternate data streams are refused. Secret-named files (`.env`, `*.pem`, `id_rsa`, `credentials*`, ...) cannot be read.
- **Writes**: existing files are copied to `<file>.bak.<timestamp>` first and written atomically.
- **No deletion**: the app has no delete tool, command or UI. Tests (`no_delete`) fail if deletion calls appear in the source.
- **Shell**: command + working directory shown before approval; working directory must be inside a workspace folder; environment is scrubbed (no `ANTHROPIC_*`, nothing named KEY/TOKEN/SECRET/PASSWORD); timeout (default 60 s, max 300 s); output capped at 20000 characters; the process is killed on Stop. Shell can be turned off in Settings. Approving a command still lets it do whatever a command can do: read it before you allow it.
- **Limits**: at most 25 tool rounds per message by default.
- **Scheduled runs**: the model is only offered read-only tools, and the dispatcher refuses write/shell calls even if asked.
- **Secrets**: the API key lives in the OS keychain slot `anthropicKey` (service `hermes-companion`); it is never put in settings, sessions, logs, events or the child process environment.
- Data lives in the app data folder under `agent/` (`sessions/`, `memories/`, `skills/`, `schedules.json`, `schedule_runs/`).

## Claude Code CLI backend (optional)
Settings -> Backend lets you chat through the official `claude` CLI instead of the API key, so a Claude Pro/Max login can be used. The app runs `claude -p --output-format stream-json` as a child process, sends the prompt through stdin and never sees your login: the CLI uses its own credential store (log in once by running `claude` in a terminal). The key and every `ANTHROPIC_*`, `*KEY*`, `*TOKEN*`, `*SECRET*`, `*PASSWORD*` variable are removed from the child environment.
- Modes: `readOnly` (default; tools Read, Glob, Grep) and `acceptEdits` (adds Edit and Write inside the first workspace folder and the extra ones passed with `--add-dir`). There is never a Bash tool (but see the next bullets: the tool list is not the whole boundary). Scheduled runs are always read-only. Project-level settings and MCP servers are not loaded (`--setting-sources user --strict-mcp-config`); your user-level hooks and plugins still run, scheduled runs included.
- **Weaker guarantees than the API backend:** no per-call approval cards, no path guard beyond the working directory and the tool list, no backup before edits. In `acceptEdits` the CLI edits files without asking. The app only records an audit entry for each observed Edit/Write (after the fact, actor `claude-code-cli`).
- Sessions can be continued (`--resume`); the CLI conversation id is stored in the app's session file.
- **What is isolated:** the CLI is started with `--setting-sources user --strict-mcp-config`, so project/local settings (hooks, MCP servers, permission rules that live in the working folder) and MCP servers from other configs are not loaded. **What is not:** the person's own user-level settings and hooks (`~/.claude`, or `CLAUDE_CONFIG_DIR`) still apply, as do admin-managed policy settings. This behaviour follows `claude --help` and has not been verified with a logged-in CLI.
- Environment of the child: only a short allow-list (PATH, HOME, APPDATA, LANG, ... plus `HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY` in either case, `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`, `CLAUDE_CONFIG_DIR`). Anything containing KEY/TOKEN/SECRET/PASSWORD or starting with `ANTHROPIC_` is never forwarded. A proxy URL may contain `user:password@`; it is forwarded unchanged and the app never logs it, but it is visible to the CLI process.
- Resume: only a UUID-shaped CLI session id is passed (`--resume=<id>`); anything else starts a fresh CLI conversation. One output line over 1 MiB is dropped.
- Windows: `claude` is resolved on PATH (`claude.exe`, `claude.cmd`, `claude.bat`) and started directly; there is no `cmd /C` fallback. If the target is a `.cmd`/`.bat`, a path or folder containing `& | < > ^ % ! "` is refused with a config error; point Settings at `claude.exe` or rename the folder.
- Using a subscription login this way is the official CLI's own feature; check Anthropic's current terms and usage limits for your plan.

## Tests
```powershell
npm test              # frontend (vitest)
npm run build         # type-check + vite build
npm run test:rust     # Rust tests (agent loop against a mock Anthropic server, stores, scheduler, path guard, no-delete, ...)
npm run check:rust
```

## Not verified
- The live Anthropic API: all agent-loop tests use a local mock server that follows the documented SSE format.
- Windows: development and tests ran on Linux. The Windows shell branch (`cmd /C`, no console window, `taskkill`) and WebView2 are untested.
- The UI was not inspected visually; the new Tauri commands were tested at store/loop level, not through a running webview.
- `secret_*` commands (OS keychain) have no automated test; check manually.
- Scheduled runs need the app to stay open; missed runs are not back-filled.
- Claude Code CLI backend: the CLI in the development container was not logged in, so no real CLI run was made. Tests use a fake `claude`. The stream-json event shapes beyond `system/init`, assistant text and `result` (partial `stream_event` wrapper, `tool_use`, `tool_result`) follow the documented SDK format and are unverified against a live CLI; `--permission-mode dontAsk`, `--permission-prompts none` and `--tools` behaviour is unverified live. Windows launching (`.exe` direct, `.cmd`/`.bat` guard) untested on Windows; `--setting-sources`/`--strict-mcp-config`/`--resume=<id>` follow `claude --help` only.

## Migration note
Old versions chatted with a Hermes server and read `HERMES_HOME`. Those screens (Tasks, Cron, Sessions, Skills, Memory from Hermes) and settings were removed; an old `settings.json` still loads (unknown fields are ignored). Previous Hermes data is not imported.

Environment variable for the API key: it is now `ANTHROPIC_API_KEY` (it was `HERMES_COMPANION_ANTHROPIC_KEY`). The old name is still read as a read-only fallback when `ANTHROPIC_API_KEY` is not set, but please rename it.
