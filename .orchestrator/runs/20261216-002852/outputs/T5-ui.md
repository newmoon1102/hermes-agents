# T5: React UI (change record)

## Files changed (all under `app/src/`; `src/api/*` untouched)
- **State (pure reducers)**: `state/connection.ts`, `state/chat.ts`, `state/inbox.ts`, `state/settings.ts` (validation and allowed-roots helpers).
- **i18n**: `i18n/vi.ts` (all UI strings, English keys, `t()`, `errorText()`, `toCommandError()`).
- **Screens**: `screens/{Settings,Chat,Sessions,Skills,Memory,Cron,Inbox,Audit}Screen.tsx`.
- **Components / hooks**: `components/{Sidebar,StatusBanner,ThemeToggle,ErrorPanel,EmptyState,Loading,OfflineNotice,AsyncView,PlainText,DiffView}.tsx`, `hooks/useLoad.ts`.
- **App shell**: `App.tsx` (rewritten; connection polling every 30 s while focused, theme, navigation), `main.tsx` (imports CSS), `styles/theme.css`, `styles/app.css`.
- **Tests**: `__tests__/{chatReducer,inboxReducer,connectionReducer,settingsState}.test.ts`, `commandsContract.test.ts`, `chatScreen.test.tsx`, `inboxScreen.test.tsx`, `appShell.test.tsx`; helpers `test/ipc.ts`, `test/fixtures.ts`; `test/setup.ts` extended (cleanup, clearMocks). `__tests__/smoke.test.tsx` (T3 placeholder) removed because `App` is no longer a placeholder; `appShell.test.tsx` replaces it.

## Screens implemented
| Screen | States covered | Test |
|---|---|---|
| Settings | loading, load error, first-run hint, field validation, save error (ErrorPanel incl. E_KEYCHAIN text), test result rows with latency, offline probe rows | appShell (renders with values), settingsState (validation) |
| Chat | empty, connecting, streaming, stopped, error bubble + retry, offline (Send disabled, draft kept), session picker | chatScreen (5 tests) |
| Sessions | skeleton, error + retry, empty, stale data note, offline notice, CLI warning, "Mở trong Chat" | appShell (empty state reachable) |
| Skills | skeleton, error, empty (link to Settings), read-only/enabled badges, detail load/error | appShell (empty state) |
| Memory | skeleton, error, empty, per-file missing, tabs, gauge via `<progress>` + text | appShell (empty state) |
| Cron | skeleton, error, empty, source badge ("từ đĩa"), outputs list/viewer | appShell (empty state) |
| Inbox | skeleton, list error, empty, parse issues, deny reasons, preview loading/error, confirm dialog, acknowledge-only curator, online warning | inboxScreen (8 tests) |
| Audit | skeleton, error, empty, paging (Tải thêm), detail, Undo on apply rows | appShell (empty state) |

## Commands run
| Command (cwd `app/`) | Exit | Key output |
|---|---|---|
| `npx tsc --noEmit -p tsconfig.json` (first) | 1 | 2 errors: `loadHistory`/`retry` actions missing in `chat.ts` (a script edit had not applied) |
| `npx tsc --noEmit -p tsconfig.json` (after fix) | 0 | no output |
| `npm test` | 0 | `Test Files 8 passed (8)`, `Tests 64 passed (64)` |
| `npm run build` | 0 | `46 modules transformed`, `dist/assets/index-*.js 287.68 kB`, `built in 506ms` |
| grep `dangerouslySetInnerHTML\|fetch(\|XMLHttpRequest\|fs import` over `src/` excluding tests | n/a | no matches |
| grep for literal JSX text, `aria-label="`, `placeholder="` | n/a | only two `aria-hidden` decorative glyphs (⚠, ⛔); no literal words |

Fix rounds used: 1 of 2.

## Deviations from T2
- Inbox preview is not requested for curator blocks (T2 says acknowledge-only, no file write), so Approve for them needs no preview and calls `proposal_approve(blockRef, null)`.
- The confirm dialog is an inline `role="dialog" aria-modal` panel (not `<dialog>`), because jsdom lacks `showModal`. Esc closes it and focus moves into it.
- Backup name in the dialog is the pattern `FILE.bak.YYYYMMDD-HHMMSS` (the real timestamp is chosen by the backend at approve time).
- Chat stays mounted (hidden) while other screens are shown, so a running stream is not lost on navigation. Other screens mount on demand.
- Chat adopts the first stream id seen when events arrive before `chat_send` resolves, to avoid a race with the backend emitting early.
- Markdown is shown as plain text in `<pre>` (no renderer), per T2 §6.1.
- Sessions "dữ liệu cũ" uses the last good list that `useLoad` keeps when a refresh fails; it is memory-only.

## Open issues
- `FileEntry.relPath` from `cron_outputs` is not specified as relative to HERMES_HOME or to the job output dir. The UI passes it to `hermes_file_read` as `relPath` if it starts with `cron/`, otherwise as `cron/output/{jobId}/{relPath}` (`outputPath()` in `CronScreen.tsx`). T4 should confirm or the contract should state it.
- Undo for a block that was applied in an earlier session finds its audit id by scanning the latest 200 audit entries via `audit_list`. A `blockRef -> auditId` field on `ProposalBlock` would be more robust.
- `ProposalBlock.applicable` is false for curator blocks by contract, so the UI uses the format (`skillCurator`) rather than `applicable` to decide acknowledge-only.
- `ChatDoneEvent.sessionId` is used to update the picker value; if the backend returns an id not in `sessions_list`, it is added as a bare option.
- `settings_get` failing at startup leaves the theme on "system" and the banner URL empty; the Settings screen shows the error with Retry.
- Not verified in a real Tauri window (no T4 backend yet): visual layout at 1200x800 / 900 px was done by CSS media queries (breakpoint 1000 px stacks columns) but not inspected in a browser.
- Dependencies: `@testing-library/user-event` is not installed, so tests use `fireEvent`.

## Round 1 fixes
| Finding | Fix | Files | Tests (all in app/src/__tests__) | Result |
|---|---|---|---|---|
| F2 Stop before chat_send resolves | `stopPending` ref set by Stop when no stream id yet; when `chat_send` resolves, `chat_stop(streamId)` is called and `started` is not dispatched | screens/ChatScreen.tsx | chatScreen: "stop pressed before chat_send resolves calls chat_stop once the stream id arrives" (chat_stop 0 calls before resolve, exactly 1 with `late-1` after) | pass |
| F5 Inbox follows backend state machine | `canApproveStatus` (pending, failed, undone) and `canRejectStatus` (pending, invalid, failed) in state; preview auto-loads, Approve and Reject render per those sets; `approveDecision` uses them | state/inbox.ts, screens/InboxScreen.tsx | inboxScreen: failed block retry+approve and reject; undone block approvable, not rejectable; invalid reject-only; rejected block has no actions and no preview | pass |
| F6 No tool-role or empty stubs in history | `toRequestMessages` drops `tool` messages and empty assistant messages (also in last-message-only mode) | state/chat.ts | chatScreen: loaded history with tool and empty-assistant rows, asserts exact `chat_send` messages | pass |
| F10 Truly modal confirm | jsdom has no `showModal`, so: dialog rendered outside the screen section in a fixed backdrop; section gets `inert` + `aria-hidden` while open; Tab/Shift+Tab trapped; Escape closes; focus moves into dialog and returns to the Approve trigger on close (if still mounted) | screens/InboxScreen.tsx, styles/app.css | inboxScreen: "confirm dialog is modal..." checks inert, focus, Tab wrap both ways, Escape, focus restored, no approve call | pass |

Commands: `npm run build` exit 0; `npm test` exit 0 -> 8 files, 70 tests passed (was 64; +6). No i18n additions needed (existing keys reused); no new dependencies; `src/api/*` and `src-tauri/` untouched.

## Verification
- Round 1 rerun: `npm run build` exit 0; `npm test` 8 files, 70 tests pass (F2, F5, F6, F10 covered above).
- Checks run: `npx tsc --noEmit` -> exit 0; `npm test` -> 8 files, 64 tests pass; `npm run build` -> exit 0; greps for forbidden APIs and literal strings (see table above); `ls app/` shows no new top-level files (only `dist/` rebuilt).
- Criteria: C1 PASS (`npm run build` exit 0; `npm test` 64/64); C2 PASS (appShell test clicks all 8 sidebar items, each renders and gets `aria-current="page"`); C3 PASS (inboxScreen: approve-with-confirm asserts no `proposal_approve` before the confirm click, refused-proposal disabled with E_READ_ONLY_TARGET reason, reject asserts no approve call, undo both via audit lookup and via same-session audit id); C4 PASS (chatScreen: streamed tokens out of order and other-stream ignored, Stop calls `chat_stop` and ignores late tokens, `E_UNREACHABLE` error and offline status); C5 PASS (grep no matches); C6 PASS (only `app/src/` and this OUT written; `src-tauri/`, `mock/`, `package.json`, configs untouched); C7 PASS (grep finds no literal user-visible text outside `i18n/vi.ts`; decorative glyphs are `aria-hidden`).
- Assumptions: curator actions acknowledge-only, per T2 §5.4; decorative icon glyphs and the "HTTP" label in probe rows are not translated; `commandsContract` uses a table of the 24 expected commands and also asserts that it equals the exported wrappers.
