import json, os, pathlib, re, subprocess, sys, tempfile, time

AI, OUT = pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2])
SHIM = re.search(r"SHIM = r'''(.*?)'''", (AI / "bin" / "squad-contract-record").read_text(), re.S).group(1)
TOKEN, NOW = "@ROOT@", "2026-12-03T12:00:00Z"
GL7 = "https://gitlab.com/me/app/-/merge_requests/7"
GL9 = "https://gitlab.com/me/app/-/merge_requests/9"
GH12 = "https://github.com/acme/app/pull/12"


def gitlab_mr(title, src, dst):
    return {"state": "opened", "title": title, "source_branch": src, "target_branch": dst,
            "author": {"username": "me"}, "created_at": "2026-12-02T09:00:00Z",
            "head_pipeline": {"status": "success", "web_url": "https://gitlab.com/me/app/-/pipelines/1"}}


GH = {"state": "open", "title": "Big refactor", "head": {"ref": "refactor"}, "base": {"ref": "main"},
      "user": {"login": "bob"}, "created_at": "2026-12-01T08:00:00Z"}


def info(url, n, title, src, dst, author, created, ci):
    return {"state": "open", "mr": {"number": n, "url": url, "title": title, "source_branch": src, "target_branch": dst,
                                    "author": author, "created_at": created}, "ci": ci}


PIPE = {"status": "success", "url": "https://gitlab.com/me/app/-/pipelines/1"}
INFO7 = info(GL7, 7, "Auth fix", "fix-auth", "main", "me", "2026-12-02T09:00:00Z", PIPE)
INFO9 = info(GL9, 9, "Auth fix, part 2", "fix-auth-2", "fix-auth", "me", "2026-12-02T09:00:00Z", PIPE)
INFO12 = info(GH12, 12, "Big refactor", "refactor", "main", "bob", "2026-12-01T08:00:00Z", None)


def sh_json(v):
    return "'" + json.dumps(v).replace("'", "'\\''") + "'"


GLAB = f"""#!/bin/sh
case "$*" in
  *api*merge_requests/7) echo {sh_json(gitlab_mr("Auth fix", "fix-auth", "main"))} ;;
  *api*merge_requests/9) echo {sh_json(gitlab_mr("Auth fix, part 2", "fix-auth-2", "fix-auth"))} ;;
  *api*) exit 1 ;;
esac
echo "glab $*" >> "$(dirname "$0")/forge.log"
exit 0
"""
GHS = f"""#!/bin/sh
case "$*" in
  *api*pulls/12) echo {sh_json(GH)} ;;
  *api*) exit 1 ;;
esac
echo "gh $*" >> "$(dirname "$0")/forge.log"
exit 0
"""
FORGE = f"""#!/bin/sh
ask=$(cat)
case "$ask" in
  *mr-info*merge_requests/7*) echo {sh_json(INFO7)} ;;
  *mr-info*merge_requests/9*) echo {sh_json(INFO9)} ;;
  *mr-info*pull/12*) echo {sh_json(INFO12)} ;;
  *) echo '{{"error": "unknown"}}'; exit 1 ;;
esac
"""


def shipped(n, url, task, risk, reason, merge):
    return json.dumps({"repo": "app", "task_id": task, "mr_url": url, "merge": merge, "ts": "2026-12-02T10:00:00Z",
                       "session_id": None, "risk": {"level": risk, "reason": reason}, "review_rounds": n,
                       "review_max": 3})


PROPOSAL = "# Tidy the docs\n\ntarget: docs/x.md\nauthor: a session\n\n## Что\n\nshorter\n\n```diff\n{diff}\n```\n"
S = "ai-core/.claude/squad"
BEFORE = {
    f"{S}/app/SQUAD.md": "# squad: app\n\nrepos: app\n",
    f"{S}/app/proposals/2026-12-02-tidy.md": PROPOSAL.format(diff="-a\n+b"),
    f"{S}/app/proposals/2026-12-02-empty.md": PROPOSAL.format(diff="(the exact change; the owner approves this text)"),
    "ai-core/merge-policy.json": '{"personal_owners": ["me"]}\n',
    "ai-core/runs/2026-12-01-app-1/SHIPPED.json": shipped(1, GL7, "2026-12-01-app-1", "high", "touches auth",
                                                          "held: risk high: touches auth"),
    "ai-core/runs/2026-12-01-app-1/REQUEST.md": "# Fix the auth check\n",
    "ai-core/runs/2026-12-01-app-2/SHIPPED.json": shipped(2, GL9, "2026-12-01-app-2", "low", "docs", "held"),
    "ai-core/runs/2026-12-01-app-3/SHIPPED.json": shipped(1, GH12, "2026-12-01-app-3", "medium", "wide",
                                                          "AI review used all 3 rounds"),
    "home/.keep": "",
    "stub/glab": GLAB,
    "stub/gh": GHS,
    "stub/forge": FORGE,
}
CASES = [
    ["queue", "--json"],
    ["queue"],
    ["decide", "app:mr-7", "defer", "--request-id", "r1"],
    ["decide", "app:mr-7", "defer", "--request-id", "r1"],
    ["decide", "app:mr-12", "rework", "make", "it", "smaller"],
    ["decide", "app:mr-12", "reject", "too", "big"],
    ["decide", "app:proposal-2026-12-02-tidy", "rework", "fewer", "words"],
    ["decide", "app:proposal-2026-12-02-tidy", "approve"],
    ["decide", "app:mr-7", "approve"],
    ["decide", "app:mr-9", "approve"],
    ["decide", "app:nope", "approve"],
    ["decide", "app:mr-7", "bogus"],
    ["queue", "--json"],
]


def env(root):
    return {"HOME": f"{root}/home", "PATH": f"{root}/stub:/usr/bin:/bin", "SQUAD_ROOT": f"{root}/ai-core",
            "SQUAD_NOW": NOW, "SQUAD_PID": "4242", "TZ": "UTC", "SQUAD_FORGE_COMMAND": f"{root}/stub/forge"}


def run(root, argv):
    t = pathlib.Path(root) / "t"
    t.mkdir(exist_ok=True)
    for f in ("rc", "out", "err"):
        (t / f).unlink(missing_ok=True)
    vars_ = [f"{k}={v}" for k, v in env(root).items()]
    cmd = [sys.executable, "-c", SHIM, str(AI / "bin" / "squad"), *argv]
    script = '(/usr/bin/env -i "$@" >"$T/out" 2>"$T/err" </dev/null; echo $? >"$T/rc.t"; mv "$T/rc.t" "$T/rc") &'
    subprocess.run(["/bin/sh", "-c", script, "sh", *vars_, *cmd], env={"T": str(t), "PATH": "/usr/bin:/bin"},
                   cwd=f"{root}/ai-core", check=True)
    while not (t / "rc").is_file():
        time.sleep(0.05)
    tok = lambda s: s.replace(os.path.realpath(root), TOKEN).replace(root, TOKEN)
    return {"argv": argv, "exit": int((t / "rc").read_text()), "stdout": tok((t / "out").read_text()),
            "stderr": tok((t / "err").read_text())}


with tempfile.TemporaryDirectory() as root:
    for rel, text in BEFORE.items():
        f = pathlib.Path(root) / rel
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(text)
        if rel.startswith("stub/"):
            f.chmod(0o755)
    cases = [run(root, argv) for argv in CASES]
(OUT / "owner.json").write_text(json.dumps({"now": NOW, "before": BEFORE, "cases": cases}, ensure_ascii=False, indent=1))
