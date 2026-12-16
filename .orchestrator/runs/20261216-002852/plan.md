# Plan: Hermes desktop app (run 20261216-002852)

| ID | Goal | Agent | Deps | Output | Files | Criteria |
|---|---|---|---|---|---|---|
| T1 | Research Hermes integration surfaces + Windows support | document-specialist | - | outputs/T1-hermes-interfaces.md | - | AC2 |
| T2 | Architecture + feature spec | architect | T1 | outputs/T2-architecture.md | - | spec covers AC3-5 |
| T3 | Scaffold Tauri 2 + React + TS | executor | T2 | outputs/T3-scaffold.md | app/ | AC1 |
| T4 | Rust backend (connection, streaming, settings, apply+backup+audit) | executor | T3 | outputs/T4-backend.md | app/src-tauri/ | AC3,5,6 |
| T5 | React UI (chat, sessions, skills/memory, cron, proposal review) | designer | T3 | outputs/T5-ui.md | app/src/ | AC3,4 |
| T6 | Integrate, build, test, README | main | T4,T5 | outputs/T6-integration.md | app/ | AC1,6 |

```
Wave 1: T1
Wave 2: T2
Wave 3: T3
Wave 4: T4, T5 (parallel, disjoint files)
Wave 5: T6 (main) -> independent review (max 2 rounds) -> report
```

Agents are all existing (no gen-* agents needed). T1/T2 are read/design only. T4 and T5 share the Tauri command contract defined in T2 (command names + TS types), so they stay in sync without touching each other's files.
