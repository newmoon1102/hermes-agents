# Report: Hermes desktop app (Tauri+React)  (run 20261216-002852)
## Result
Built "Hermes Companion", a Tauri 2 + React + TypeScript desktop client for Hermes Agent in `app/`: chat with SSE streaming, sessions, skills/memory/cron viewers, proposal inbox with diff, approve (backup + atomic write + audit log), reject and undo, audit screen, light/dark theme. Frontend builds, 70 frontend and 71 Rust tests pass, a debug exe builds and its window opens and responds. Not tested against a real Hermes server or inspected visually.

## Outputs
- app/ — the Tauri + React project (README.md inside)
- .orchestrator/runs/20261216-002852/outputs/T1-hermes-interfaces.md — Hermes integration research
- .orchestrator/runs/20261216-002852/outputs/T2-architecture.md — architecture and spec
- app/src-tauri/target/debug/hermes-companion.exe — debug build (generated)

## Verification
VERDICT: PASS — AC1-AC6 met as written in brief.md (AC3 proven against an in-process mock server, as the brief specifies). Not verified: real Hermes server, visual layout, OS keychain commands, modal inert behaviour in WebView2.
Review: 2 rounds, 12 findings: 10 accept (all verified fixed by round 2), 0 reject, 2 defer (both minor)

## Deviations from the request / assumptions used
- Product name "Hermes Companion" (npm package hermes-desktop) to stay apart from the official Hermes Desktop that T1 found; docs host hermesagent.com (redirect from nousresearch.com) ownership unverified.
- skill-curator actions are acknowledge-only; only learning-reviewer proposals write files, and only after explicit confirmation.
- Hermes API field names come from model-summarised docs; unverified items are marked UNVERIFIED in T1.
- Out-of-plan changes `accept`ed: .omc/state/* and app/.omc/state/* (oh-my-claudecode hook state, user approved accept) ; app/dist/* (vite build artifacts from npm run build run by the main session and T5).
- Reviewers could not write findings files (harness blocked their Write); the main session saved their returned text as findings.md.

## Agents / skills created
| Name | Kind | Recommendation |
| (none) | - | - |

## Next steps
Fix the two deferred minor issues (audit-screen undo for apply_intent entries; per-call stop token in ChatScreen) and have a reviewer re-check; then try the app against a real Hermes API server.
