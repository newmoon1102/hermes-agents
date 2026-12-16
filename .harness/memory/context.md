# Project context

## Goal (seen in README.md / WORK-LANES.md)
Add three Hermes-Agent-inspired subagents to the user's /orchestrate toolkit:
- `session-recall` (haiku) — cited brief of past decisions/work before starting or resuming.
- `learning-reviewer` (sonnet) — after a run, proposes skill/agent/memory updates; never edits skills.
- `skill-curator` (opus) — audits skill library, proposes merges/description fixes; never deletes.

## Principles (from WORK-LANES.md section 3)
No agent self-verifies its own work; skills are never deleted, only proposed for change; lessons are written as imperative + why; environment failures never become rules.

## Work areas the agents serve (WORK-LANES.md section 2)
A. AI toolkit (skills, agents, harness) · B. COBOL migration · C. Japanese documents · D. App building (要件定義, React, iOS, VPS) · E. FDE / Japanese energy domain · F. Knowledge base (Obsidian, RAG).

## Status
Structure-linted only (per README); not yet run on a real project. README suggests trying `skill-curator` first (read-only, low risk).

## Stakeholders
Single user/owner; no other stakeholders named in the files.
