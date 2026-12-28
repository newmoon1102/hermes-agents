#!/usr/bin/env python3
"""Lint Claude Code agent files against the /orchestrate agent template.

Usage: py -3 lint_agents.py <agents_dir>   (macOS/Linux: python3)
"""
import re
import sys
from pathlib import Path

REQUIRED_SECTIONS = ["## Start", "## Knowledge", "## Procedure", "## Technical checks", "## Common mistakes"]
MARKETING = re.compile(r"\b(powerful|comprehensive|seamless|robust|cutting-edge|state-of-the-art)\b", re.I)


def strip_fences(text: str) -> str:
    return re.sub(r"```.*?```", "", text, flags=re.S)


def lint(path: Path) -> list[str]:
    errs = []
    text = path.read_text(encoding="utf-8")
    m = re.match(r"^---\n(.*?)\n---\n(.*)$", text, re.S)
    if not m:
        return ["missing frontmatter"]
    fm, body = m.group(1), m.group(2)
    fields = dict(re.findall(r"^(\w+):\s*(.*)$", fm, re.M))
    for key in ("name", "description", "tools", "model"):
        if key not in fields:
            errs.append(f"frontmatter missing {key}")
    if fields.get("name") != path.stem:
        errs.append(f"name '{fields.get('name')}' != file stem '{path.stem}'")
    desc = fields.get("description", "")
    if len(desc) > 1024:
        errs.append(f"description too long ({len(desc)})")
    if MARKETING.search(desc):
        errs.append("marketing word in description")
    tools = [t.strip() for t in fields.get("tools", "").split(",")]
    if {"Agent", "Task"} & set(tools):
        errs.append("tools include Agent/Task")
    if "Read" not in tools or "Write" not in tools:
        errs.append("tools must include Read and Write")
    if "Edit" in tools and "FILES" not in body:
        errs.append("Edit granted but body never mentions FILES")
    if fields.get("model") not in ("haiku", "sonnet", "opus"):
        errs.append(f"model '{fields.get('model')}' not haiku/sonnet/opus")
    for sec in REQUIRED_SECTIONS:
        if sec not in body:
            errs.append(f"missing section {sec}")
    if "CONTRACT" not in body:
        errs.append("Start section does not point to the contract")
    outside = strip_fences(body)
    ph = [p for p in re.findall(r"<[a-z][^>\n]*>", outside)
          if p not in ("<TASK_ID>", "<ROOT>") and "<ROOT>/" not in p]
    placeholders = [p for p in ph if not re.match(r"<(line|date|paths|file:line)", p)]
    if placeholders:
        errs.append(f"template placeholders left: {placeholders[:3]}")
    checks = body.split("## Technical checks", 1)[-1].split("## Common mistakes", 1)[0]
    for line in [l for l in checks.splitlines() if l.startswith("- ")]:
        if "passes when" not in line and "is a finding" not in line:
            errs.append(f"technical check without pass condition: {line[:60]}")
    return errs


def main() -> int:
    d = Path(sys.argv[1] if len(sys.argv) > 1 else "agents")
    files = sorted(d.glob("*.md"))
    bad = 0
    for f in files:
        errs = lint(f)
        print(f"{'PASS' if not errs else 'FAIL'} {f.name}")
        for e in errs:
            print(f"  - {e}")
        bad += bool(errs)
    print(f"{len(files) - bad}/{len(files)} pass")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
