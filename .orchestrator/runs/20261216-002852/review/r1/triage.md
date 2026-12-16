F1 accept. confirmed in app/src-tauri/src/fs_guard.rs:43-70 check_raw has no UNC rejection and guard_write_existing canonicalizes before the root check at :128-139; fix assigned to T4 rerun
F2 accept. state.streamId is null while chat_send is pending per app/src/screens/ChatScreen.tsx:96-106; fix assigned to T5 rerun
F3 accept. app/src-tauri/tests/chat_stream.rs:140-147 asserts a truncated stream ends as Done, which hides errors; fix assigned to T4 rerun
F4 accept. app/src-tauri/src/proposals/service.rs:187-196 returns early after the write when the second audit append fails; fix assigned to T4 rerun
F5 accept. backend state machine at app/src-tauri/src/proposals/service.rs:126 allows retry and reject but app/src/screens/InboxScreen.tsx:135 hides them; fix assigned to T5 rerun
F6 accept. app/src/screens/ChatScreen.tsx:60-74 forwards tool-role messages without tool_call_id; fix assigned to T5 rerun
F7 accept. confirmed in app/src-tauri/src/commands/chat.rs:47-64 the task is spawned before the handle insert; fix assigned to T4 rerun
F8 accept. app/src-tauri/src/fs_guard.rs:231-241 checks the name then renames, and rename replaces on Windows; fix assigned to T4 rerun
F9 accept. confirmed in app/src-tauri/src/hermes/endpoints.rs:58-79 encode_segment keeps dots so a ".." id normalizes away; fix assigned to T4 rerun
F10 accept. app/src/screens/InboxScreen.tsx:384-414 has aria-modal without focus trapping; fix assigned to T5 rerun
