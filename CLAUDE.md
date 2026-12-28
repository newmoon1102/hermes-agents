# hermes-agents
> Initialized by project-init — last scan: 2026-12-16 — 7 files (6 project files + 1 OMC session record)

## 1. Overview
- Purpose: a small kit of three Claude Code subagents adapted from NousResearch's Hermes Agent mechanisms (learning loop, curator, session search), meant to complement the `/orchestrate` skill and its 7 core agents.
- Domain / technology: Claude Code agent definitions (Markdown + YAML frontmatter), one Python 3 lint script. No build, no dependencies.
- Content language: Vietnamese (README, WORK-LANES) and English (agent files). Japanese terms appear unchanged (e.g. 方式設計書, 要件定義).
- Status: the README says the agents passed only a structural lint and were never run on a real project ("Chưa kiểm chứng"). Not git-tracked.

## 2. Folder map
| Path | Contents | Role |
|---|---|---|
| `README.md` | Agent table, install steps, how to hook into /orchestrate | reference |
| `WORK-LANES.md` | Which Hermes mechanism maps to which agent; work areas A–F; proposed learning-loop workflow | reference |
| `agents/session-recall.md` | haiku; searches past records, returns cited brief; read-only | source (deliverable) |
| `agents/learning-reviewer.md` | sonnet; proposes skill/agent/memory updates after a run | source (deliverable) |
| `agents/skill-curator.md` | opus; audits skill library, produces merge/fix plan | source (deliverable) |
| `tools/lint_agents.py` | Lints agent files against the /orchestrate agent template | tool |
| `.omc/` | oh-my-claudecode session record (tool state, not project content) | ignore |

Stats: 4 `.md` project files + 1 `.py` + 1 `.json` (OMC). Most important: the three files in `agents/`.

## 3. Main inputs & reference documents
- `WORK-LANES.md` — read first to understand why each agent exists and the 5-step loop (recall → work → review → approve → monthly curate).
- `README.md` — install (`agents/*.md` → `~/.claude/agents/` or `<project>/.claude/agents/`, then restart Claude Code) and lint command.
- `tools/lint_agents.py` — the source of truth for what a valid agent file looks like.

## 4. Working process (harness)
Apply to every non-trivial request in this folder:

1. **Analyze the input** — goal, scope, output format, definition of done. Read relevant `.harness/memory/` files. If missing info would cause costly rework, ask one question first.
2. **Search for information** — this folder first (map in section 2), then the external `/orchestrate` agent contract (`agent-contract.md`, not in this folder), then web if needed. Cite sources; raw results go to `.harness/work/`.
3. **Propose** — for design choices give 2–3 options with pros/cons and a recommendation; for clear tasks go straight to a draft.
4. **Check & revise** — agent files must pass `tools/lint_agents.py`; names match file stems; no Agent/Task tools; Technical checks each have a "passes when" condition; consistent with decisions.md.
5. **Optimize** — keep agent files lean; English for agent files; save deliverables in `agents/` (or `.harness/output/` for reports).
6. **Remember** — update decisions / glossary / lessons; write a 3–5 line summary in `.harness/memory/sessions/`.

## 5. Output conventions
- Replies and confirmations: Vietnamese. Agent/skill files and memory files: English. Japanese terms unchanged.
- Agent file template (enforced by lint): frontmatter `name` (= file stem), `description` (≤1024 chars, no marketing words), `tools` (must include Read and Write; never Agent/Task), `model` (haiku|sonnet|opus); sections `## Start`, `## Knowledge`, `## Procedure`, `## Technical checks`, `## Common mistakes`; Start must point to the CONTRACT.
- Every Technical check line must contain "passes when" (or "is a finding").
- Lint command: `py -3 tools/lint_agents.py agents` (macOS/Linux: `python3`). On the Windows machine plain `python` was the Windows Store stub.
- File naming for reports: `<type>_<topic>_v<N>.<ext>` in `.harness/output/`.

## 6. Memory
- Read at session start: `CLAUDE.md` → `.harness/memory/context.md` → other files as needed.
- Write only what the user said/decided or what was verified; no guesses, no secrets.
- Keep lean: merge/summarize a memory file once it exceeds ~200 lines.

## 7. Natural-language commands
| User says | Action |
|---|---|
| "quét lại", "init lại", "cập nhật CLAUDE.md" | Re-run project-init in update mode |
| "tóm tắt dự án" | Answer from sections 1–3 + context.md |
| "tìm <X>" | Harness step 2, return results with paths |
| "đề xuất cho <X>" | Steps 1→3, stop and wait for the user's choice |
| "làm <X>" | Run all 6 steps |
| "review <file>" | Step 4 on that file |
| "ghi nhớ: <...>" / "quên <...>" | Update / delete in memory |
| "hôm qua làm gì" | Read the latest `.harness/memory/sessions/` |

## 8. Notes & items to confirm
- README/WORK-LANES mention `/orchestrate`, `agent-contract.md`, `STATE.md`, `.orchestrator/`, and 7 core agents — none exist in this folder (inferred: they live in the user's `~/.claude`). Needs user confirmation.
- Lint verified at init: `py -3 tools/lint_agents.py agents` → 3/3 PASS (`python` is the Windows Store stub; use `py -3`).
- The three agents have never been run on a real project (per README).

## User notes
<!-- Written by the user; project-init never overwrites this section -->
