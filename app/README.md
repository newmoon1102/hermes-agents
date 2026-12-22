# Hermes Local Agent

A self-contained desktop agent (Tauri 2 + React + TypeScript). It runs its own agent loop on the
Anthropic Messages API with tool use and runs its own tools on your machine. It does not need, and is
not connected to, any Hermes server or Nous Research software.

## What it does
- **Chat agent**: talks to `https://api.anthropic.com/v1/messages` (streaming, `x-api-key`, `anthropic-version: 2023-06-01`). The model can call tools; you see a timeline of every call.
- **Tools**: free: `ask_user` (waits for you), `list_dir`, `read_file`, `search_files` (substring or regex), `glob_files`, `skill_view`, `todo_write`. Each asks your approval: `write_file`, `edit_file`, `multi_edit`, `run_command`, `web_fetch`, `web_search` (with a Brave key), `skill_save`, `memory_add`.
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

## Long tasks: planning, verification, context
- **Todo list**: for tasks of 3+ steps the agent keeps a visible checklist (`todo_write`); it is saved with the session.
- **Verification**: the system prompt tells the agent to find the project's test/lint command and run it with `run_command` (you approve it) after changing code, to fix failures, and not to claim success when it could not run anything. This is guidance to the model, not something the app enforces.
- **Context**: the app checks the size of the conversation before the first model call of a run (an estimate) and after every model turn, also after a normal end of turn (the API's token usage). Above 60% of the budget (Settings, default 150000 tokens) the originals of old tool outputs are first appended to `sessions/<id>.archive.jsonl` (records of kind `cleared_tool_results`, one per output, with the `tool_use_id`), then replaced in the conversation by a placeholder; if the archive cannot be written nothing is cleared. When the conversation is still over the budget after that (estimated), the same step also summarises the older conversation with one extra request (its tokens are counted in the run's usage) and replaces it by the summary; the removed messages are appended to the same archive first. The archive is never truncated or deleted. A summary that was cut off or is empty is not used. The newest 2 user messages are kept as they are; when that leaves nothing to summarise (a short chat, or one request with a long tool chain after only one earlier message) the newest 1 is kept. The chat title stays the one the chat had before compaction. If even that cannot shorten the history (one request with a very long tool chain and nothing before it) the run stops with `context_limit`; a finished turn that cannot be shortened is not an error. A 400 error saying the prompt is too long or exceeds the context limit also triggers compaction (up to 3 retries). Prompt caching markers are added to the system prompt, the last tool and the last message block (never on thinking blocks). The Claude Code CLI backend manages its own context and is not affected.
- **`web_fetch`**: https only, no user name/password, no IP-literal or local hosts, every resolved address must be public (loopback, private, link-local/cloud-metadata, CGNAT, documentation/benchmarking/reserved, multicast, 6to4, Teredo, NAT64 and IPv4-embedded forms of those are refused, also on each of at most 3 redirects). The host name is normalised once (lower case, one trailing dot removed) and the same string is used for the DNS check, the address pin and the request URL, so the connection really goes to the validated address (behind an environment proxy the pin only affects the local connection). 200 KB cap, text only, HTML converted in linear time on a separate thread, approval on every call, can be turned off in Settings. Fetched text is untrusted data.
- **`multi_edit`**: up to 20 replacements applied all-or-nothing with one backup and one approval showing the combined diff.

## Asking and searching
- **`ask_user`**: the agent can pause and ask you a question (optionally with up to 6 choices); your answer is returned to it as the tool result. Stopping the run or finishing it cancels a pending question. Not available in scheduled runs.
- **`web_search`**: with a Brave Search key (Settings, stored in the OS keychain, or env `BRAVE_API_KEY`) the agent calls the Brave API; every search asks your approval and shows the query, and is audited as `agent_search` (query only, never the key). Without a Brave key the app offers Anthropic's server-side `web_search` tool instead (no approval: the query goes to the same provider as the chat). If your organisation has not enabled web search, the API rejects the request: the app then retries once without the tool, switches it off for that run and shows a note. Can be turned off in Settings. Scheduled runs get neither. Search results are untrusted data.

## Uploading skills
In the Skills screen, "Tải lên skill" accepts a `.md` file (a SKILL.md, frontmatter `name`/`description` optional) or a `.skill`/`.zip` package (SKILL.md at the root or inside one top-level folder, plus any supporting files). You see a preview (name, description, file list, warnings) before anything is written; an existing skill is replaced only if you tick the overwrite box, and the files it replaces are copied to `<file>.bak.<timestamp>` first. Files of the old skill that the new package does not contain are left alone (the app never deletes). Installs are audited as `skill_import` (name, file count, bytes; no content).
Limits: 4 MiB upload, 200 files, 2 MiB per file, 10 MiB unpacked (enforced while unpacking, not just from the archive headers). Packaged file names (the paths inside an uploaded `.skill`/`.zip`) may only use ASCII letters, digits, `.`, `_`, `-` and `/`; paths with `..`, absolute or drive paths, backslashes, symlinks, duplicate or case-colliding names, reserved Windows names and encrypted entries are rejected. `skill_view {name, file}` and the supporting-file list use the normal path-safety rules instead (no `..`, absolute or drive paths, backslashes, NUL, control, hidden or bidirectional characters, symlinks, nothing outside the skill folder), so hand-made files with spaces or accents are listed and readable. The frontmatter is read leniently: plain `description:` text is taken verbatim to the end of the line (`#` does not start a comment), a value is a quoted string only when its closing quote (optionally followed by a ` # comment`) ends the value (double quotes understand `\n`, `\"`, `\xNN`, `\uNNNN`, `\UNNNNNNNN`, `\_`, `\N`, `\L`, `\P`, `\e`, `\a`, `\b`, `\v`, `\f`), `|`/`>` (with optional `+`/`-`/digit, and an optional ` # comment`) start a block only when alone and followed by indented lines (otherwise the text is kept as plain), a ` # comment` is cut from the `name` value only, and a frontmatter over 64 KiB is refused on upload (and ignored in listings). Skills saved by the app write the description double-quoted on one line. SKILL.md is installed exactly as uploaded (extra frontmatter keys are kept); name and description are read from its top-level frontmatter keys. Hidden or bidirectional characters in the description or body only produce a warning. The agent sees imported skills in its skill index like saved ones, can read their supporting files with `skill_view {name, file}`, and can run a skill's scripts only through `run_command`, which needs your approval. Only import skills from sources you trust: a skill is a set of instructions the agent will follow.

## Security model
- **Approvals**: `write_file`, `edit_file`, `multi_edit`, `run_command`, `web_fetch`, Brave `web_search`, `skill_save` and `memory_add` stop and show the exact diff, command, URL or search query. `ask_user` only waits for your typed answer; an answer is never an approval. Choices: allow once, allow this exact call for the session (the exact command, file change or full URL is remembered for the session, nothing broader), deny. There is no persistent "always" and no wildcard.
- **Audit**: every write, command, skill/memory save, fetch, Brave search (query only) and denied approval is recorded in the audit log. `web_fetch` entries (also denials) contain host and path only, never the query string, fragment or credentials; memory note text is not logged.
- **Paths**: file tools only touch the configured workspace folders (and read the app's own data folder). `..`, symlinks/junctions, UNC paths and alternate data streams are refused. Secret-named files (`.env`, `*.pem`, `id_rsa`, `credentials*`, ...) cannot be read.
- **Writes**: existing files are copied to `<file>.bak.<timestamp>` first and written atomically.
- **No deletion**: the app has no delete tool, command or UI. Tests (`no_delete`) fail if deletion calls appear in the source.
- **Shell**: command + working directory shown before approval; working directory must be inside a workspace folder; environment is scrubbed (no `ANTHROPIC_*`, nothing named KEY/TOKEN/SECRET/PASSWORD); timeout (default 60 s, max 300 s); output capped at 20000 characters; the process is killed on Stop. Shell can be turned off in Settings. Approving a command still lets it do whatever a command can do: read it before you allow it.
- **Limits**: at most 25 tool rounds per message by default. `search_files` stops after 5 s and returns the results found so far (regular expressions only see the first 4096 bytes of a line); Stop cancels it.
- **Scheduled runs**: the model is only offered read-only tools, and the dispatcher refuses write/shell calls even if asked.
- **Secrets**: the API key lives in the OS keychain slot `anthropicKey` and the optional Brave key in `braveKey` (service `hermes-companion`); it is never put in settings, sessions, logs, events or the child process environment.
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
- Context management and prompt caching were tested only against a mock server: the real API's token accounting, cache behaviour, the "prompt is too long" error wording, and summary quality are unverified. The default 150000-token budget is a guess, not the model's real limit.
- `ask_user`, Brave search and Anthropic server search were tested only with mock servers: the real Brave API, the real Anthropic server tool (including how its result blocks round-trip through compaction), keychain access for the Brave key, and the `agent_answer` command through a real webview are unverified.
- Skill upload was tested only with synthetic zips and mock IPC: real `.skill` packages from Claude, the Windows file picker, symlink handling on Windows (the symlink tests are unix-only) and the real UI are unverified.
- Known minor issues in skill import (found in review, not fixed): a few invisible Unicode characters (e.g. U+206A-206F, U+FFF9, U+180B, U+FE01) get no warning; `COM¹`/`LPT³`-style names pass the `skill_view` file rule; hand-made supporting files with names over 100 bytes are hidden from the listing and names containing a comma make the listing ambiguous; old saved descriptions written fully inside quotes with backslashes (e.g. `"C:\new\table"`) are now read with escapes decoded; the `skill_view` `file` rule has no tool-level test.
- `web_fetch` was tested with a fake resolver and a local server, never against the internet; behind an environment proxy the address pinning only affects the local connection.
- Claude Code CLI backend: the CLI in the development container was not logged in, so no real CLI run was made. Tests use a fake `claude`. The stream-json event shapes beyond `system/init`, assistant text and `result` (partial `stream_event` wrapper, `tool_use`, `tool_result`) follow the documented SDK format and are unverified against a live CLI; `--permission-mode dontAsk`, `--permission-prompts none` and `--tools` behaviour is unverified live. Windows launching (`.exe` direct, `.cmd`/`.bat` guard) untested on Windows; `--setting-sources`/`--strict-mcp-config`/`--resume=<id>` follow `claude --help` only.

## Migration note
Old versions chatted with a Hermes server and read `HERMES_HOME`. Those screens (Tasks, Cron, Sessions, Skills, Memory from Hermes) and settings were removed; an old `settings.json` still loads (unknown fields are ignored). Previous Hermes data is not imported.

Environment variable for the API key: it is now `ANTHROPIC_API_KEY` (it was `HERMES_COMPANION_ANTHROPIC_KEY`). The old name is still read as a read-only fallback when `ANTHROPIC_API_KEY` is not set, but please rename it.
