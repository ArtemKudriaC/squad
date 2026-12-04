import json, pathlib, re, subprocess, sys, tempfile

AI, OUT = pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2])
OUT.mkdir(parents=True, exist_ok=True)
D = ".claude/squad/app"
FAKE = {
    "@FAKE_TELEGRAM@": ["123456789", ":AAbbCCddEEffGGhhIIjjKKllMMnnOOppQQr"],
    "@FAKE_SK@": ["sk-", "abcdefghijklmnopqrstu"],
    "@FAKE_SK_LONG@": ["sk-", "abcdefghijklmnopqrstuvwxyz0123"],
    "@FAKE_GHP@": ["ghp_", "abcdefghijklmnopqrstuvwxyz0123"],
    "@FAKE_GLPAT@": ["glpat-", "abcdefghijklmnopqrst"],
    "@FAKE_SLACK@": ["xoxb-", "1234567890"],
    "@FAKE_AWS@": ["AKIA", "ABCDEFGHIJKLMNOP"],
    "@FAKE_GITHUB_PAT@": ["github_pat_", "abcdefghij0123456789"],
    "@FAKE_SK_LIVE@": ["sk_live_", "abcdefghij012345"],
    "@FAKE_RK_LIVE@": ["rk_live_", "abcdefghij012345"],
    "@FAKE_WHSEC@": ["whsec_", "abcdefghij012345"],
    "@FAKE_GOOGLE@": ["AIza", "abcdefghijklmnopqrstuvwxyz0123"],
    "@FAKE_GOCSPX@": ["GOCSPX-", "abcdefghij012345"],
    "@FAKE_NPM@": ["npm_", "abcdefghijklmnopqrstuvwxyz0123"],
    "@FAKE_PRIVATE_KEY@": ["-----BEGIN RSA PRIVATE", " KEY-----"],
    "@FAKE_PASSWORD@": ["password", " = 'abcdefghij0123456789'"],
    "@FAKE_API_KEY@": ["API_KEY", ": \"abcdefghij0123456789\""],
    "@FAKE_AUTH_TOKEN@": ["Auth-Token", "='abcdefghij0123456789'"],
}
STUB = """#!/bin/sh
read line
echo '{"type":"control_response","response":{"response":{"commands":[
{"name":"lead","description":"Lead a squad (project)","argumentHint":"<project>"},
{"name":"mine","description":"My own (user)","argumentHint":""},
{"name":"tool:x","description":"A plugin one","argumentHint":"[n]"},
{"name":"help","description":"built in","builtin":true}]}}}' | tr -d '\\n'
echo
"""
SQUAD_MD = "# squad: app\n\nrepos: app\nskill: .claude/skills/lead-app/SKILL.md\n"
CASES = {
    "context": {
        "git": {f"{D}/SQUAD.md": SQUAD_MD, f"{D}/LEAD.md": "Focus on tests. Ünïcode é.\n"},
        "files": {".claude/skills/lead-app/SKILL.md": "---\nname: lead-app\n---\nLead the app.\n",
                  f"{D}/memory.md": "# memory: app\n\n2026-01-01: gone until 2026-01-02.\n2026-02-01: kept until "
                                    "2999-01-01\n2026-03-01: key @FAKE_SK_LONG@ and @FAKE_AWS@\n"},
        "argv": ["context", "app", "--json"],
    },
    "context-capped": {
        "git": {f"{D}/SQUAD.md": "# squad: app\n\nrepos: app\n"},
        "files": {f"{D}/memory.md": "# memory: app\n\n" + "2026-01-01: a line ö\n" * 1500},
        "argv": ["context", "app", "--json"],
    },
    "context-text": {
        "git": {f"{D}/SQUAD.md": "# squad: app\n\nrepos: app\n"},
        "files": {f"{D}/memory.md": "# memory: app\n"},
        "argv": ["context", "app"],
    },
    "context-secrets": {
        "git": {f"{D}/SQUAD.md": ""},
        "files": {f"{D}/memory.md": "# memory: app\r\n" + "".join(f"- {t}\n" for t in [
            "bot@FAKE_TELEGRAM@ end", "1234567:AAbbCCddEEffGGhhIIjjKKllMMnnOOppQQr short",
            "@FAKE_SK@", "xsk-abcdefghijklmnopqrstu", "sk-abcdefghijklmnopqrs",
            "@FAKE_GHP@", "ghx_abcdefghijklmnopqrstuvwxyz0123",
            "@FAKE_GLPAT@", "glpat-abcdefghijklmnopqrs", "@FAKE_SLACK@", "xoxz-1234567890",
            "@FAKE_AWS@", "AKIAABCDEFGHIJKLMNOPQ", "AKIAABCDEFGHIJKLMNOPq",
            "@FAKE_GITHUB_PAT@", "github_pat_abcdefghij", "@FAKE_SK_LIVE@",
            "@FAKE_RK_LIVE@", "@FAKE_WHSEC@", "whsec_abcdefghij0123",
            "@FAKE_GOOGLE@", "AIzaabcdefghij", "@FAKE_GOCSPX@",
            "GOCSPX-abc", "@FAKE_NPM@", "npm_abc",
            "@FAKE_PRIVATE_KEY@ x", "-----BEGIN PUBLIC KEY----- x",
            "@FAKE_PASSWORD@", "@FAKE_API_KEY@", "@FAKE_AUTH_TOKEN@",
            "access_token=abcdefghij0123456789", "secret: 'short'", "mypassword='abcdefghij0123456789'",
            "github_pat_ééééééééééabcde", "line until 2020-01-01\r", "line until 2999-01-01"])},
        "argv": ["context", "app", "--json"],
    },
    "propose": {
        "git": {f"{D}/SQUAD.md": "# squad: app\n\nrepos: app\n",
                f"{D}/LEAD.md": "# lead\n\none\ntwo\nthree\nfour\nfive\nold\nsix\nseven\neight\nnine\n"},
        "argv": ["propose", "app", "lead-md-cockpit-120000", "Say new"],
        "stdin": "# lead\n\none\ntwo\nthree\nfour\nfive\nnew\nsix\nseven\neight\nnine\n",
    },
    "propose-new-file": {
        "git": {f"{D}/SQUAD.md": "# squad: app\n\nrepos: app\n"},
        "argv": ["propose", "app", "squad-md-cockpit-120000", "A squad file"],
        "stdin": "# squad: app\n\nrepos: app\nnote: x",
    },
    "propose-bad-slug": {
        "git": {f"{D}/SQUAD.md": "# squad: app\n\nrepos: app\n"},
        "argv": ["propose", "app", "Bad_Slug", "Nope"],
        "stdin": "text\n",
    },
    "commands": {
        "argv": ["commands", "--json"],
    },
}


def real(text):
    return re.sub(r"@FAKE_[A-Z_]+@", lambda m: "".join(FAKE[m.group(0)]), text)


def fake(text):
    for ph, parts in sorted(FAKE.items(), key=lambda kv: -len("".join(kv[1]))):
        text = text.replace("".join(parts), ph)
    return text


def snap(root):
    return {str(f.relative_to(root)): f.read_text() for f in root.rglob("*")
            if f.is_file() and ".git" not in f.parts and "stub" not in f.parts}


for name, c in CASES.items():
    with tempfile.TemporaryDirectory() as t:
        root = pathlib.Path(t)
        for rel, text in {**c.get("git", {}), **c.get("files", {})}.items():
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            (root / rel).write_text(real(text))
        (root / "stub").mkdir(exist_ok=True)
        (root / "stub" / "claude").write_text(STUB)
        (root / "stub" / "claude").chmod(0o755)
        git = ["git", "-C", t, "-c", "user.name=t", "-c", "user.email=t@t"]
        subprocess.run([*git, "init", "-q"], check=True)
        if c.get("git"):
            subprocess.run([*git, "add", *c["git"]], check=True)
            subprocess.run([*git, "commit", "-qm", "seed"], check=True)
        before = snap(root)
        env = {"PATH": "/usr/bin:/bin", "SQUAD_ROOT": t, "HOME": f"{t}/home", "CLAUDE_CONFIG_DIR": f"{t}/home/.claude",
               "SQUAD_CLAUDE": f"{t}/stub/claude", "CLAUDE_CODE_SESSION_ID": "s-1", "TZ": "UTC"}
        r = subprocess.run([sys.executable, "-I", str(AI / "bin" / "squad"), *c["argv"]], cwd=t, env=env,
                           input=real(c.get("stdin", "")), capture_output=True, text=True)
        after = snap(root)
        wrote = {k: fake(v) for k, v in after.items() if before.get(k) != v and not k.endswith(".commands.json")}
        used = json.dumps(c)
        out = {"git": c.get("git", {}), "files": c.get("files", {}), "argv": c["argv"], "stdin": c.get("stdin", ""),
               "stdout": fake(r.stdout.replace(t, "@ROOT@")), "stderr": fake(r.stderr.replace(t, "@ROOT@")),
               "exit": r.returncode, "wrote": wrote, "fake": {ph: p for ph, p in FAKE.items() if ph in used}}
        (OUT / f"{name}.json").write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
        print(name, r.returncode, r.stderr.strip()[:200])
