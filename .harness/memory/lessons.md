# Lessons
Format: imperative rule + one clause of why. No incident stories.

(empty)
- Prompts that call user content 'data, not instructions' must carve out user-saved skills (run 20261221-135212 review/r2 F1).
- A failed audit append must block the side effect; log intent before acting (r1 F1).
- A tool list is not the whole boundary of a CLI child: project settings/hooks/MCP must be excluded explicitly (run 20261221-150232 review/r1 F1).
- A stored resume id must be validated and cleared when resume fails (review/r1 F5, r2 F1).
- 20261222-082423: a budget check placed after an early-return clearing step never ran (review/r1/findings.md F1/F2); test loops with many rounds and no-tool turns, not just one over-budget turn.
- 20261222-082423: SSRF guards must use the exact same normalised host for validation, pinning and the request (review/r1/findings.md F3, trailing dot).
- 20261222-082423: context clearing must exclude the not-yet-answered round (review/r2/findings.md F1).
- 20261222-095430: making a missing optional secret an error blocks users who never configured it; absent store or key must mean "not configured" (review/r2/findings.md F1).
- 20261222-095430: a server-side tool added by default can make the whole request fail when the org lacks it; plan a retry-without-tool path (review/r1/findings.md F2).
- 20261222-102902: replacing a shared parser (frontmatter) changed how existing saved data reads; always add legacy-format fixtures and a save->parse round trip before swapping a parser (review/r2/findings.md F1).
- 20261222-102902: caps for uploads must apply to every input path (.md bypassed the per-file cap) (review/r1/findings.md F1).
- 20261222-131748: building a prompt section from a helper that returns text meant for display lost the supporting-files line; reuse the exact function the matching tool uses and test the same string (review/r1/findings.md F1).
- 20261222-131748: a cached list loaded once on mount goes stale after other screens change data; refresh at the point of use (review/r1/findings.md F2).
- 20261222-150431: ids that restart per call (s1..sN) break UI state keyed by id; make ids unique per run (review/r1/findings.md F1).
- 20261222-150431: when a report is clipped, clip only the free text and append the structured parts (notes, work list) after it; otherwise the most important lines are cut first (review/r2/findings.md F1).
- 20261222-150431: redact before truncating or slicing any text that may hold a key (review/r1/findings.md F5, review/r2/findings.md F3).
