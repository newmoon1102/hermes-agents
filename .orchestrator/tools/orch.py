#!/usr/bin/env python3
"""orch.py - tracks one orchestration run of the orchestrate skill.

State is stored in <ROOT>/.orchestrator/runs/<RUN_ID>/status.json

Commands:
  init    <ROOT> "<title>"                           -> create a run, print RUN_ID
  add     <ROOT> <RUN_ID> <TASK_ID> "<goal>" [--agent A] [--deps T1,T2] [--out path] [--files a,b]
  update  <ROOT> <RUN_ID> <TASK_ID> [--goal G] [--agent A] [--deps T1,T2] [--out path] [--files a,b]
          (change the plan; --deps "" or --files "" to clear)
  set     <ROOT> <RUN_ID> <TASK_ID> <pending|running|done|failed|blocked|skipped> ["note"]
          (done: must be running, OUT non-empty, note cites a real file,
          no project file changed outside --files)
  ready   <ROOT> <RUN_ID>                            -> ready tasks + stuck tasks
  show    <ROOT> <RUN_ID>                            -> progress table (markdown)
  state   <ROOT> <RUN_ID> "<stage>" "<next step>" ["<open risks>"]  -> write STATE.md
  resume  <ROOT> [RUN_ID]                            -> latest unfinished run: what to do next
  triage  <ROOT> <RUN_ID> [N]                        -> check review/rN (default: latest round)
  verdict <ROOT> <RUN_ID> <PASS|PARTIAL|FAIL|UNREVIEWED> "<evidence / reason>"
  finish  <ROOT> <RUN_ID>                            -> close the run only when evidence is sufficient
  accept  <ROOT> <RUN_ID> <path1,path2> "<reason>"   -> record an out-of-plan change (user confirmed)
  inventory [<ROOT>]                                 -> existing agents/skills (user + project)
"""
import hashlib
import json
import os
import re
import subprocess
import sys
from datetime import datetime

STATES = ("pending", "running", "done", "failed", "blocked", "skipped")
ICON = {"pending": "⏳", "running": "▶️", "done": "✅", "failed": "❌",
        "blocked": "⛔", "skipped": "⏭️"}
DEAD = ("failed", "skipped")
VERDICTS = ("PASS", "PARTIAL", "FAIL", "UNREVIEWED")
MAX_ROUNDS = 2
FIND = re.compile(r"^##\s*(F\d+)\b(.*)$", re.M)
TRI = re.compile(r"^\s*(F\d+)\s+(accept|reject|defer)\.\s*(.*)$", re.M)
SEV = re.compile(r"\[(blocker|major|minor)\]", re.I)
NO_FINDINGS = re.compile(r"không có phát hiện|no findings", re.I)


SKIP_DIRS = {".git", ".orchestrator", "node_modules", "__pycache__", ".venv", "venv",
             ".pytest_cache", ".mypy_cache"}
BOOKKEEPING = {"status.json", "events.log", "STATE.md"}


def cites_file(note, root, rid):
    """Does the note cite at least one real, non-empty file? A bare number or `command` is not enough."""
    for tok in re.findall(r"[^\s`\"',;()<>\[\]]+", note):
        tok = re.sub(r"(:\d+(-\d+)?)?[.:]*$", "", tok)
        if not tok or os.path.basename(tok) in BOOKKEEPING:
            continue
        for base in (run_dir(root, rid), root):
            p = os.path.join(base, tok)
            if os.path.isfile(p) and os.path.getsize(p) > 0:
                return True
    return False


def project_listing(root):
    """Project files. Git repo: respects .gitignore. Not git: walk the directory."""
    try:
        r = subprocess.run(["git", "-C", root, "ls-files", "-z", "-co", "--exclude-standard"],
                           capture_output=True)
        if r.returncode == 0:
            return [os.fsdecode(x) for x in r.stdout.split(b"\0") if x]
    except OSError:
        pass
    res = []
    for d, subs, names in os.walk(root):
        subs[:] = [x for x in subs if x not in SKIP_DIRS]
        links = [x for x in subs if os.path.islink(os.path.join(d, x))]
        res += [os.path.relpath(os.path.join(d, x), root) for x in names + links]
    return res


def snapshot(root):
    snap = {}
    for rel in project_listing(root):
        rel = os.path.normpath(rel)
        parts = rel.split(os.sep)
        generated = (len(parts) > 2 and parts[0] == ".claude"
                     and parts[1] in ("agents", "skills") and parts[2].startswith("gen-"))
        if generated or SKIP_DIRS.intersection(parts):
            continue
        p = os.path.join(root, rel)
        if os.path.islink(p):
            snap[rel] = "link:" + os.readlink(p)
        elif os.path.isfile(p):
            h = hashlib.sha256()
            with open(p, "rb") as f:
                for chunk in iter(lambda: f.read(1 << 20), b""):
                    h.update(chunk)
            snap[rel] = h.hexdigest()
    return snap


def snap_file(root, rid, name):
    return os.path.join(run_dir(root, rid), "snap", name + ".json")


def write_snap(root, rid, name):
    p = snap_file(root, rid, name)
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "w", encoding="utf-8") as f:
        json.dump(snapshot(root), f)


def allowed_paths(root, t):
    out = os.path.relpath(out_path(root, t["_rid"], t["out"]), root)
    return t.get("files", []) + [out]


def stray_changes(root, rid, name, tasks, data):
    """Files changed since the snapshot that no task in `tasks` is allowed to touch."""
    with open(snap_file(root, rid, name), encoding="utf-8") as f:
        old = json.load(f)
    new = snapshot(root)
    ok = list(data.get("accepted", {}))
    for t in tasks:
        ok += allowed_paths(root, dict(t, _rid=rid))
    return sorted(p for p in set(old) | set(new)
                  if old.get(p) != new.get(p)
                  and not any(a == "." or p == a or p.startswith(a + os.sep) for a in ok))


def now():
    return datetime.now().strftime("%Y-%m-%d %H:%M:%S")


def run_dir(root, rid):
    return os.path.join(root, ".orchestrator", "runs", rid)


def load(root, rid):
    p = os.path.join(run_dir(root, rid), "status.json")
    if not os.path.exists(p):
        sys.exit(f"Run {rid} not found at {p}")
    with open(p, encoding="utf-8") as f:
        return json.load(f)


def save(root, rid, data):
    data["updated"] = now()
    p = os.path.join(run_dir(root, rid), "status.json")
    tmp = p + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(data, f, ensure_ascii=False, indent=1)
    os.replace(tmp, p)


def log_event(root, rid, *cols):
    with open(os.path.join(run_dir(root, rid), "logs", "events.log"), "a",
              encoding="utf-8") as f:
        f.write("\t".join([now(), *cols]) + "\n")


def pop_opt(args, name):
    if name in args:
        i = args.index(name)
        if i + 1 >= len(args):
            sys.exit(f"Missing value for {name}")
        val = args[i + 1]
        del args[i:i + 2]
        return val
    return None


def out_path(root, rid, out):
    return out if os.path.isabs(out) else os.path.join(run_dir(root, rid), out)


def has_content(p):
    if os.path.isfile(p):
        return os.path.getsize(p) > 0
    return os.path.isdir(p) and any(os.scandir(p))


def cmd_init(args):
    root, title = args[0], args[1]
    rid = datetime.now().strftime("%Y%m%d-%H%M%S")
    os.makedirs(os.path.join(root, ".orchestrator", "runs"), exist_ok=True)
    base, n = rid, 1
    while True:
        d = run_dir(root, rid)
        try:
            os.mkdir(d)  # fails if it exists: never overwrite another run
            break
        except FileExistsError:
            n += 1
            rid = f"{base}-{n}"
    for sub in ("tasks", "outputs", "logs", "review"):
        os.makedirs(os.path.join(d, sub), exist_ok=True)
    write_snap(root, rid, "base")
    save(root, rid, {"run_id": rid, "title": title, "created": now(), "tasks": []})
    print(rid)


def split_list(s):
    return [x.strip() for x in (s or "").split(",") if x.strip()]


def project_files(root, s):
    """Normalize to ROOT-relative paths so overlaps compare correctly."""
    res = []
    for x in split_list(s):
        rel = os.path.relpath(os.path.join(root, x), root)
        if rel.split(os.sep)[0] == ".." or any(c in x for c in "*?["):
            sys.exit(f"--files must be inside ROOT and use no wildcards: {x}")
        res.append(rel)
    return res


def overlap(a, b):
    """Files/dirs shared by two lists (a dir includes the files inside it)."""
    def inside(x, y):
        x, y = os.path.normpath(x), os.path.normpath(y)
        return y == "." or x == y or x.startswith(y + os.sep)
    return sorted({x for x in a for y in b if inside(x, y) or inside(y, x)})


def check_deps(data, tid, deps):
    graph = {t["id"]: t["deps"] for t in data["tasks"]}
    missing = [x for x in deps if x not in graph]
    if missing:
        sys.exit(f"Undeclared dependencies: {missing}")
    seen, todo = set(), list(deps)
    while todo:
        x = todo.pop()
        if x == tid:
            sys.exit(f"Dependency cycle through {tid}")
        if x not in seen:
            seen.add(x)
            todo += graph[x]


def cmd_add(args):
    agent = pop_opt(args, "--agent") or "main"
    deps = pop_opt(args, "--deps")
    out = pop_opt(args, "--out")
    files = pop_opt(args, "--files")
    root, rid, tid, goal = args[:4]
    data = load(root, rid)
    if any(t["id"] == tid for t in data["tasks"]):
        sys.exit(f"Task {tid} already exists")
    files = project_files(root, files)
    deps = split_list(deps)
    check_deps(data, tid, deps)
    data["tasks"].append({"id": tid, "goal": goal, "agent": agent, "deps": deps, "files": files,
                          "out": out or f"outputs/{tid}.md", "state": "pending",
                          "attempts": 0, "note": "", "updated": now()})
    save(root, rid, data)
    print(f"+ {tid}")


def cmd_update(args):
    opts = {k: pop_opt(args, f"--{k}") for k in ("goal", "agent", "deps", "out", "files")}
    root, rid, tid = args[:3]
    data = load(root, rid)
    if data.get("finished"):
        sys.exit("Run is closed (finish).")
    t = next((x for x in data["tasks"] if x["id"] == tid), None)
    if not t:
        sys.exit(f"No task {tid}")
    if t["state"] in ("running", "done"):
        sys.exit(f"{tid} is {t['state']}: set {tid} pending before changing the plan")
    changed = {k: v for k, v in opts.items() if v is not None}
    if not changed:
        sys.exit("Nothing to change")
    if "deps" in changed:
        changed["deps"] = split_list(changed["deps"])
    if "files" in changed:
        changed["files"] = project_files(root, changed["files"])
    if "deps" in changed:
        check_deps(data, tid, changed["deps"])
    t.update(changed, updated=now())
    log_event(root, rid, tid, "update", json.dumps(changed, ensure_ascii=False))
    save(root, rid, data)
    print(f"~ {tid}: {', '.join(changed)}")


def cmd_set(args):
    root, rid, tid, state = args[:4]
    note = args[4] if len(args) > 4 else ""
    if state not in STATES:
        sys.exit(f"State must be one of {STATES}")
    data = load(root, rid)
    if data.get("finished"):
        sys.exit("Run is closed (finish). Create a new run for more work.")
    for t in data["tasks"]:
        if t["id"] == tid:
            break
    else:
        sys.exit(f"No task {tid}")
    if state in ("running", "done"):
        st = {x["id"]: x["state"] for x in data["tasks"]}
        wait = [d for d in t["deps"] if st[d] != "done"]
        if wait:
            sys.exit(f"Refused {state}: dependencies not done: {','.join(wait)}")
    if state == "running":
        for x in data["tasks"]:
            both = overlap(t.get("files", []), x.get("files", []))
            if x is not t and x["state"] == "running" and both:
                sys.exit(f"Refused running: {x['id']} is editing {','.join(both)}")
    if state == "done":
        if t["state"] != "running":
            sys.exit(f"Refused done: {tid} is not running (set running before doing the work).")
        p = out_path(root, rid, t["out"])
        if not has_content(p):
            sys.exit(f"Refused done: OUT {p} does not exist or is empty.")
        if not cites_file(note, root, rid):
            sys.exit("Refused done: the note must cite a real file (relative to RUN_DIR or ROOT), "
                     "e.g. \"12/12 criteria PASS, see outputs/T1.md\".")
        if os.path.exists(snap_file(root, rid, tid)):
            # Tasks running at the same time may be the editor, so count their permissions too.
            peers = [x for x in data["tasks"] if x is t or x["state"] == "running"
                     or x.get("done_seq", 0) > t.get("snap_seq", 0)]
            stray = stray_changes(root, rid, tid, peers, data)
            if stray:
                sys.exit("Refused done: files changed outside --files: " + ", ".join(stray[:20]) +
                         "\nCheck who changed them. Never revert changes of unknown origin yourself: ask the user.")
            os.remove(snap_file(root, rid, tid))
        data["seq"] = t["done_seq"] = data.get("seq", 0) + 1
        t["evidence"] = note
    if state == "running":
        t["attempts"] += 1
        # Re-dispatch keeps the old snapshot: a bad change from the last attempt must not become "allowed".
        if not os.path.exists(snap_file(root, rid, tid)):
            write_snap(root, rid, tid)
            t["snap_seq"] = data.get("seq", 0)
    t["state"], t["updated"] = state, now()
    if note:
        t["note"] = note
    log_event(root, rid, tid, state, note)
    save(root, rid, data)
    print(f"{tid} -> {state}")


def ready_tasks(data):
    st = {t["id"]: t["state"] for t in data["tasks"]}
    return [t for t in data["tasks"]
            if t["state"] == "pending" and all(st[d] == "done" for d in t["deps"])]


def chained_tasks(data):
    """Pending tasks with a failed/skipped dependency: they will never become ready on their own."""
    st = {t["id"]: t["state"] for t in data["tasks"]}
    res = []
    for t in data["tasks"]:
        bad = [d for d in t["deps"] if st[d] in DEAD]
        if t["state"] == "pending" and bad:
            res.append((t, bad))
    return res


def cmd_ready(args):
    data = load(args[0], args[1])
    r = ready_tasks(data)
    busy = {t["id"]: t.get("files", []) for t in data["tasks"] if t["state"] == "running"}
    for t in r:
        clash = [i for i, f in busy.items() if overlap(t.get("files", []), f)]
        if clash:
            print(f"WAIT\t{t['id']}\tfile overlap with {','.join(clash)}")
            continue
        busy[t["id"]] = t.get("files", [])
        print(f"{t['id']}\t{t['agent']}\t{t['goal']}")
    for t, bad in chained_tasks(data):
        print(f"STUCK\t{t['id']}\tdependency {','.join(bad)} failed/skipped -> "
              f"set {t['id']} skipped \"dependency {','.join(bad)} broken\" or change deps with update --deps")
    if not r:
        left = [t for t in data["tasks"] if t["state"] not in ("done", "skipped", "failed")]
        print("(no tasks left)" if not left else
              "(no ready tasks — see running/blocked/STUCK tasks)")


def cmd_show(args):
    data = load(args[0], args[1])
    ts = data["tasks"]
    n = len(ts)
    nd = sum(t["state"] in ("done", "skipped", "failed") for t in ts)
    pct = round(100 * nd / n) if n else 0
    bar = "█" * (pct // 10) + "░" * (10 - pct // 10)
    print(f"## {data['title']}  (run {data['run_id']})")
    if data.get("stage"):
        print(f"Stage: {data['stage']} — Next: {data.get('next', '')}")
    print(f"Progress: {bar} {nd}/{n} ({pct}%) — updated {data.get('updated', '')}\n")
    print("| Task | Agent | State | Attempts | Deps | Note |")
    print("|---|---|---|---|---|---|")
    for t in ts:
        print(f"| {t['id']} | {t['agent']} | {ICON[t['state']]} {t['state']} | "
              f"{t['attempts']} | {','.join(t['deps']) or '-'} | {t['note'][:60]} |")


def cmd_state(args):
    root, rid, stage, nxt = args[:4]
    risks = args[4] if len(args) > 4 else "(none)"
    data = load(root, rid)
    data.update(stage=stage, next=nxt, risks=risks)
    save(root, rid, data)
    with open(os.path.join(run_dir(root, rid), "STATE.md"), "w", encoding="utf-8") as f:
        f.write(f"# STATE — {data['title']} (run {rid})\n\n"
                f"Stage: {stage}\nNext: {nxt}\nOpen risks: {risks}\n"
                f"Updated: {data['updated']}\n")
    log_event(root, rid, "-", "state", f"{stage} | next: {nxt}")
    print(f"STATE: {stage} -> {nxt}")


def cmd_resume(args):
    root = args[0]
    base = os.path.join(root, ".orchestrator", "runs")
    rid = args[1] if len(args) > 1 else None
    if not rid:
        runs = sorted(os.listdir(base), reverse=True) if os.path.isdir(base) else []
        rid = next((r for r in runs if os.path.exists(os.path.join(base, r, "status.json"))
                    and not load(root, r).get("finished")), None)
        if not rid:
            print("(no unfinished run)")
            return
    data = load(root, rid)
    if data.get("finished"):
        print(f"Run {rid} was closed at {data['finished']} — verdict "
              f"{data.get('verdict', {}).get('value')}. Nothing to resume.")
        return
    print(f"RUN_ID: {rid}\nTitle: {data['title']}")
    print(f"Stage: {data.get('stage', '(not set)')}\nNext: {data.get('next', '(not set)')}")
    print(f"Open risks: {data.get('risks', '(not set)')}")
    cnt = {s: sum(t['state'] == s for t in data['tasks']) for s in STATES}
    print("Counts: " + ", ".join(f"{k} {v}" for k, v in cnt.items() if v))
    for t in data["tasks"]:
        if t["state"] == "running":
            p = out_path(root, rid, t["out"])
            hint = ("OUT has content -> check against criteria, then set done or re-dispatch"
                    if has_content(p) else "OUT empty -> set pending, then re-dispatch")
            print(f"IN-FLIGHT\t{t['id']}\t{hint}")
        elif t["state"] == "blocked":
            print(f"BLOCKED\t{t['id']}\t{t['note']}")
    for t in ready_tasks(data):
        print(f"READY\t{t['id']}\t{t['goal']}")
    for t, bad in chained_tasks(data):
        print(f"STUCK\t{t['id']}\tdependency {','.join(bad)} broken")
    lp = os.path.join(run_dir(root, rid), "logs", "events.log")
    if os.path.exists(lp):
        with open(lp, encoding="utf-8") as f:
            tail = f.readlines()[-10:]
        print("Last events:\n" + "".join("  " + x for x in tail), end="")


def rounds(root, rid):
    d = os.path.join(run_dir(root, rid), "review")
    if not os.path.isdir(d):
        return []
    return sorted((int(m.group(1)) for x in os.listdir(d)
                   if (m := re.fullmatch(r"r(\d+)", x))))


def check_round(root, rid, n):
    """Returns (errors, number of accepted findings)."""
    d = os.path.join(run_dir(root, rid), "review", f"r{n}")
    fp, tp = os.path.join(d, "findings.md"), os.path.join(d, "triage.md")
    if not os.path.isfile(fp) or os.path.getsize(fp) == 0:
        return [f"r{n}: findings.md missing (reviewer not finished or failed)"], 0
    ftxt = open(fp, encoding="utf-8").read()
    finds = {}
    for fid, rest in FIND.findall(ftxt):
        m = SEV.search(rest)
        finds[fid] = m.group(1).lower() if m else "blocker"  # no severity given = blocker
    if not finds:
        return ([] if NO_FINDINGS.search(ftxt) else
                [f"r{n}: findings.md has no '## F<n>' section and no 'Không có phát hiện' / 'No findings' line"]), 0
    tri = {}
    if os.path.isfile(tp):
        for fid, dec, why in TRI.findall(open(tp, encoding="utf-8").read()):
            tri[fid] = (dec, why.strip())
    errs, acc = [], 0
    for fid, sev in finds.items():
        if fid not in tri:
            errs.append(f"r{n}: {fid} [{sev}] has no triage line")
            continue
        dec, why = tri[fid]
        if not cites_file(why, root, rid):
            errs.append(f"r{n}: {fid} reason cites no real file: '{why[:60]}'")
        if dec == "defer" and sev == "blocker":
            errs.append(f"r{n}: {fid} is a blocker and cannot be deferred")
        acc += dec == "accept"
    rej = sum(tri.get(f, ("",))[0] == "reject" for f in finds)
    if rej * 2 > len(finds):
        print(f"WARNING r{n}: reject {rej}/{len(finds)} — re-read; you may be defending your own work")
    return errs, acc


def cmd_triage(args):
    root, rid = args[0], args[1]
    rs = rounds(root, rid)
    if not rs:
        sys.exit("No review round yet (review/r1/findings.md).")
    n = int(args[2]) if len(args) > 2 else rs[-1]
    errs, acc = check_round(root, rid, n)
    for e in errs:
        print("ERROR " + e)
    if errs:
        sys.exit(1)
    print(f"r{n} OK — {acc} finding accept" +
          (" -> after fixing, open a new round so a fresh reviewer checks the fixes" if acc else ""))


def cmd_verdict(args):
    root, rid, val, why = args[:4]
    if val not in VERDICTS:
        sys.exit(f"Verdict must be one of {VERDICTS}")
    if not why.strip():
        sys.exit("Verdict needs evidence or a reason.")
    data = load(root, rid)
    if val == "PASS" and not cites_file(why, root, rid):
        sys.exit("Verdict PASS must cite a real evidence file.")
    data["verdict"] = {"value": val, "why": why, "at": now()}
    log_event(root, rid, "-", "verdict", f"{val}: {why}")
    save(root, rid, data)
    print(f"verdict -> {val}")


def cmd_finish(args):
    root, rid = args[0], args[1]
    data = load(root, rid)
    errs = []
    for t in data["tasks"]:
        if t["state"] in ("pending", "running", "blocked"):
            errs.append(f"{t['id']} is still {t['state']}")
        elif t["state"] == "done" and not has_content(out_path(root, rid, t["out"])):
            errs.append(f"{t['id']} is done but OUT {t['out']} is missing / empty")
    v = data.get("verdict", {}).get("value")
    if not v:
        errs.append("no verdict yet (orch.py verdict ...)")
    bad = [t["id"] for t in data["tasks"] if t["state"] in DEAD]
    if v == "PASS" and bad:
        errs.append(f"verdict PASS but tasks failed/skipped: {','.join(bad)}")
    rs = rounds(root, rid)
    if not rs and v and v != "UNREVIEWED":
        errs.append("no review round yet; if review is impossible, use verdict UNREVIEWED with a reason")
    last_acc = 0
    for n in rs:
        e, last_acc = check_round(root, rid, n)
        errs += e
    if v == "PASS" and rs and last_acc:
        errs.append(f"round r{rs[-1]} has {last_acc} accepted findings but the fixes were not "
                    "re-checked by a fresh reviewer (open round r{0}) — or use verdict PARTIAL".format(rs[-1] + 1))
    if v == "PASS" and len(rs) > MAX_ROUNDS:
        errs.append(f"{len(rs)} review rounds, over the limit of {MAX_ROUNDS} — use verdict PARTIAL")
    if os.path.exists(snap_file(root, rid, "base")):
        ran = [t for t in data["tasks"] if t["attempts"]]
        stray = stray_changes(root, rid, "base", ran, data)
        if stray:
            errs.append("files changed outside the plan: " + ", ".join(stray[:20]) +
                        " — ask the user, then revert or `accept` with a reason")
    rp = os.path.join(run_dir(root, rid), "report.md")
    if not has_content(rp):
        errs.append("report.md missing")
    for e in errs:
        print("REFUSED: " + e)
    if errs:
        sys.exit(1)
    data["finished"] = now()
    log_event(root, rid, "-", "finish", v)
    save(root, rid, data)
    print(f"Run {rid} closed — {v}")


def cmd_accept(args):
    root, rid, paths, why = args[:4]
    data = load(root, rid)
    if data.get("finished"):
        sys.exit("Run is closed (finish).")
    if not why.strip():
        sys.exit("accept needs a reason.")
    for p in project_files(root, paths):
        if p == ".":
            sys.exit("Cannot accept the whole ROOT.")
        data.setdefault("accepted", {})[p] = why
        log_event(root, rid, "-", "accept", f"{p}: {why}")
        print(f"accept {p}")
    save(root, rid, data)


def frontmatter(path):
    try:
        with open(path, encoding="utf-8") as f:
            txt = f.read(4000)
    except OSError:
        return {}
    m = re.match(r"^---\s*\n(.*?)\n---", txt, re.S)
    if not m:
        return {}
    fm = {}
    for line in m.group(1).splitlines():
        if ":" in line and not line.startswith(" "):
            k, v = line.split(":", 1)
            fm[k.strip()] = v.strip().strip('"')
    return fm


def cmd_inventory(args):
    root = args[0] if args else os.getcwd()
    home = os.path.expanduser("~")
    places = [("agent", "user", os.path.join(home, ".claude", "agents")),
              ("agent", "project", os.path.join(root, ".claude", "agents")),
              ("skill", "user", os.path.join(home, ".claude", "skills")),
              ("skill", "project", os.path.join(root, ".claude", "skills"))]
    print("| Kind | Scope | Name | Description | Path |")
    print("|---|---|---|---|---|")
    for kind, scope, base in places:
        if not os.path.isdir(base):
            continue
        for name in sorted(os.listdir(base)):
            p = os.path.join(base, name)
            if kind == "agent" and name.endswith(".md"):
                fp = p
            elif kind == "skill" and os.path.isfile(os.path.join(p, "SKILL.md")):
                fp = os.path.join(p, "SKILL.md")
            else:
                continue
            fm = frontmatter(fp)
            desc = fm.get("description", "")[:120].replace("|", "/")
            print(f"| {kind} | {scope} | {fm.get('name', name)} | {desc} | {fp} |")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    cmd, args = sys.argv[1], sys.argv[2:]
    need = {"init": 2, "add": 4, "update": 3, "set": 4, "ready": 2, "show": 2, "state": 4,
            "resume": 1, "triage": 2, "verdict": 4, "finish": 2, "inventory": 0, "accept": 4}
    if cmd not in need:
        sys.exit(__doc__)
    if len([a for a in args if not a.startswith("--")]) < need[cmd]:
        sys.exit(__doc__)
    globals()[f"cmd_{cmd}"](args)


if __name__ == "__main__":
    main()
