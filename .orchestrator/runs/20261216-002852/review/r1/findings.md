Checks run by the reviewer (round 1): npm run build exit 0; npm test 8 files / 64 tests passed; cargo test all suites passed; re-ran path_guard, parser_real_samples and apply with --nocapture: no "skip:" lines. Every type and field in model.rs was checked against types.ts, and every invoke arg and event name against Rust: all match. (Saved by the main session from the reviewer's returned text, because the reviewer's Write was blocked.)

## F1 [major] UNC proposal targets trigger outbound SMB access (credential leak) before the allowed-root check
- Where: src-tauri/src/fs_guard.rs:43-70 (check_raw), :128-139 (guard_write_existing), :157-168 (guard_write_new); src-tauri/src/proposals/resolve.rs:51-53; src/screens/InboxScreen.tsx:129-136 (selectBlock auto-previews)
- Evidence: check_raw rejects only `\\?\`, `\\.\`, `//?/`, `//./`, NUL, ADS colons and `..`, so the target `\\attacker.example\share\x.md` passes. resolve_target returns absolute paths unchanged. guard_write_existing then calls symlink_metadata and canonicalize on that path before comparing it with the roots. On Windows this opens an SMB session and sends the user's NTLM credentials. Selecting a pending block runs the preview automatically, so importing an LLM-generated proposal file is enough; no approval is needed. guard_read (proposals_import(path), hermes_file_read) has the same order.
- Suggested fix: reject UNC or //host paths lexically before any filesystem call, unless the server+share prefix equals that of a configured root (T2 section 6.4 allows \\wsl$ roots). Do a lexical under-root check before symlink_metadata/canonicalize and keep the canonical re-check after it. Add a path_guard test for a UNC target.

## F2 [minor] Stop pressed before chat_send returns does not stop the backend stream
- Where: src/screens/ChatScreen.tsx:96-106; src/state/chat.ts started/stop cases
- Evidence: while the invoke is pending and no event has arrived, state.streamId is null. onStop then skips chatStop, and the later `started` action is ignored because the phase is `stopped`. The Rust task and the Hermes run keep going.
- Suggested fix: keep the pending invoke; when it resolves after a local stop, call chatStop(streamId).

## F3 [minor] Truncated or error-carrying streams are reported as a successful reply
- Where: src-tauri/src/hermes/client.rs:262-283, :311-336; tests/chat_stream.rs:140-147
- Evidence: EOF without [DONE] and without a finish_reason emits Done + Status(Done), and the test asserts this. A data event `{"error":{...}}` is silently ignored, so the user sees a cut-off answer with no error.
- Suggested fix: emit E_PROTOCOL when the stream ends early without finish_reason, map a top-level `error` object to ChatEvent::Error, and update the test.

## F4 [minor] Audit failure after a successful write leaves the file changed but the block Pending and not undoable
- Where: src-tauri/src/proposals/service.rs:187-196
- Evidence: after write_plan succeeds, `self.audit.append(&e)?` returns early on E_AUDIT. The file is already rewritten and the backup exists, but there is no `apply` entry and set_status(Applied) never runs. Undo needs an `apply` entry (service.rs:238-241). audit_failure_aborts_apply only tests a failure of the intent append.
- Suggested fix: set the status before the final append, or return success with a warning; make undo also accept intent + backup; add a test that fails only the second append.

## F5 [minor] UI cannot retry failed/undone blocks or reject failed blocks, though the backend allows it
- Where: src/screens/InboxScreen.tsx:135, :348-379; backend service.rs:126, :154, :225
- Evidence: the backend allows approve for Pending|Failed|Undone and reject for Pending|Invalid|Failed. The UI shows no preview or actions for failed/undone blocks.
- Suggested fix: make the UI follow the backend state machine.

## F6 [minor] Loaded session history is sent back with tool-role messages that lack tool_call_id
- Where: src/screens/ChatScreen.tsx:60-74; src-tauri/src/hermes/client.rs:201-209
- Evidence: with sendFullHistory on (the default), tool messages go to /v1/chat/completions as `{"role":"tool","content"}` without tool_call_id. OpenAI-compatible validators reject this with HTTP 400, so continuing a tool-using session can fail with E_HTTP. Hermes's own tolerance is UNVERIFIED.
- Suggested fix: drop tool-role messages and empty tool-call stubs from the history, or send only the last user message when a session id is set.

## F7 [minor] Stream handle can leak when the task ends before it is registered
- Where: src-tauri/src/commands/chat.rs:47-64
- Evidence: the task is spawned before the insert into state.streams. If it fails fast, its remove() runs first and the entry stays in the map for good; a later chat_stop emits a spurious `stopped`.
- Suggested fix: register the handle under the lock before or atomically with the spawn.

## F8 [minor] Undo rename can overwrite an existing file on Windows (check-then-rename race)
- Where: src-tauri/src/fs_guard.rs:231-241; service.rs:273-274
- Evidence: free_sibling_name checks that the name is free, then std::fs::rename runs. On Windows that call uses REPLACE_EXISTING, so a file created in between is silently replaced. The no_delete grep test cannot detect this.
- Suggested fix: use a no-replace rename or copy with create_new.

## F9 [minor] Session id ".." is not encoded and can redirect the request to another endpoint
- Where: src-tauri/src/hermes/endpoints.rs:58-79
- Evidence: encode_segment keeps "."; "/api/sessions/../messages" normalizes to "/api/messages" on the same origin, so the origin check passes.
- Suggested fix: reject "." and ".." ids before joining.

## F10 [minor] Confirm dialog is not modal: no focus trap, and background controls stay active
- Where: src/screens/InboxScreen.tsx:384-414
- Evidence: the dialog has aria-modal="true", but Tab leaves it, Reject and the block list stay clickable, and focus is not restored on close.
- Suggested fix: use a native <dialog> with showModal(), or a focus trap plus inert on the background, and restore focus on close or Escape.
