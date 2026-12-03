import importlib.machinery, importlib.util, io, json, os, pathlib, sys, tempfile

AI, OUT = pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2])
OUT.mkdir(parents=True, exist_ok=True)
sys.path.insert(0, str(AI / "bin"))
import squad_fence as f

STATUSES = [None, "queued", "running", "stopping", "interrupted", "failed", "stalled", "waits_owner", "stopped",
            "needs_owner", "done", "cancelled", "bogus"]
TITLE = "Ünïcode \"q\" \\ \t tab \u0001 ctl é 😀 </script>"

rows = []
with tempfile.TemporaryDirectory() as t:
    for frm in STATUSES:
        for to in STATUSES:
            wf = pathlib.Path(t) / "workers" / "k.json"
            if wf.exists():
                wf.unlink()
            start = None
            if frm is not None:
                start = json.dumps({"key": "k", "status": frm, "failures": 1, "title": TITLE}, ensure_ascii=False, indent=1)
                wf.parent.mkdir(parents=True, exist_ok=True)
                wf.write_text(start)
            data = {**f.read(wf), "status": to, "note": "ü"}
            try:
                f.put(wf, data)
                rows.append({"from": frm, "to": to, "start": start, "wrote": wf.read_text(), "refused": None})
            except f.Refused as e:
                after = wf.read_text() if wf.exists() else None
                assert after == start
                rows.append({"from": frm, "to": to, "start": start, "wrote": None, "refused": str(e)})
(OUT / "fence-moves.json").write_text(json.dumps(rows, ensure_ascii=False, indent=1))

CASES = [
    ({"status": "running", "dispatch": 2, "attempt": 1}, {"dispatch": 2, "attempt": 1}, {"status": "done"}),
    ({"status": "running", "dispatch": 2, "attempt": 1}, {"dispatch": 1, "attempt": 1}, {"status": "done"}),
    ({"status": "running", "dispatch": 2, "attempt": 1}, {"status": ("running", "stopping")}, {"status": "failed"}),
    ({"status": "queued", "dispatch": 2}, {"status": ("running", "stopping")}, {"status": "failed"}),
    ({"status": "queued", "dispatch": 2}, {"status": ("running",)}, {"status": "running"}),
    ({"status": "queued"}, {"session": "s-1"}, {"status": "running"}),
    ({"status": "queued", "session": "it's"}, {"session": "x"}, {"status": "running"}),
    ({"status": "queued", "ok": True}, {"ok": False}, {"status": "running"}),
    ({"status": "queued", "n": [1, "a", None]}, {"n": {"a": 1}}, {"status": "running"}),
]
cas = []
with tempfile.TemporaryDirectory() as t:
    wf = pathlib.Path(t) / "workers" / "k.json"
    wf.parent.mkdir(parents=True)
    for rec, expect, data in CASES:
        start = json.dumps(rec, ensure_ascii=False, indent=1)
        wf.write_text(start)
        try:
            f.put(wf, {**rec, **data}, expect)
            out = {"wrote": wf.read_text(), "refused": None}
        except f.Refused as e:
            assert wf.read_text() == start
            out = {"wrote": None, "refused": str(e)}
        cas.append({"start": start, "expect": [[k, list(v) if isinstance(v, tuple) else v, isinstance(v, tuple)]
                                               for k, v in expect.items()], "data": {**rec, **data}, **out})
(OUT / "fence-expect.json").write_text(json.dumps(cas, ensure_ascii=False, indent=1))

rec = {"key": "k", "status": "running", "failures": 2, "card": "/x/cards/k.md", "prior_status": None, "list": [],
       "map": {}, "nested": {"a": [1, 2.5, -3, 1e20, True, False, None, {"b": "ü"}]}, "title": TITLE,
       "big": 12345678901234567890, "neg": -0.0, "small": 1e-07, "ts": "2026-12-03T18:52:00Z"}
with tempfile.TemporaryDirectory() as t:
    wf = pathlib.Path(t) / "workers" / "k.json"
    wf.parent.mkdir(parents=True)
    wf.write_text(json.dumps(rec, ensure_ascii=False, indent=1))
    before = wf.read_text()
    f.put(wf, {**f.read(wf), "status": "failed", "reason": "lease lost"}, {"status": "running"})
    (OUT / "record-before.json").write_text(before)
    (OUT / "record-after.json").write_text(wf.read_text())

T = 1764787967.75
cases = []
with tempfile.TemporaryDirectory() as root:
    os.environ["SQUAD_ROOT"] = root
    os.environ.pop("SQUAD_LEASE_SEC", None)
    loader = importlib.machinery.SourceFileLoader("squad_py", str(AI / "bin" / "squad"))
    sq = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    loader.exec_module(sq)
    sq.time.time = lambda: T
    st = pathlib.Path(root) / ".claude" / "squad" / "p1"
    (st / "news").mkdir(parents=True)
    NEWS = "Owner: use \"quotes\" and ü 😀\r\nline two\rline three\n\ttab \u0001\n"
    for name, key, payload, news in [
        ("pre-plain", "k1", '{"hook_event_name": "PreToolUse", "tool_input": {"command": "ls"}}', None),
        ("pre-timeout", "k1", '{"hook_event_name": "PreToolUse", "tool_input": {"timeout": 120000}}', None),
        ("pre-timeout-frac", "k1", '{"hook_event_name": "PreToolUse", "tool_input": {"timeout": 1500}}', None),
        ("pre-timeout-cap", "k1", '{"hook_event_name": "PreToolUse", "tool_input": {"timeout": 9000000}}', None),
        ("pre-timeout-bool", "k1", '{"hook_event_name": "PreToolUse", "tool_input": {"timeout": true}}', None),
        ("pre-news-kept", "k1", '{"hook_event_name": "PreToolUse"}', "kept"),
        ("post-no-news", "k2", '{"hook_event_name": "PostToolUse"}', None),
        ("post-news", "k3", '{"hook_event_name": "PostToolUse", "tool_name": "Bash"}', NEWS),
        ("bad-payload", "k4", 'not json', None),
        ("list-payload", "k4", '[1]', None),
        ("bad-key", "K_5", '{"hook_event_name": "PostToolUse"}', None),
    ]:
        nf = st / "news" / f"{key}.md"
        if nf.exists():
            nf.unlink()
        if news is not None:
            nf.write_bytes(news.encode())
        r = sq.lease("p1", key, payload)
        out = io.StringIO()
        if r != "":
            print(r, file=out)
        lf = st / "leases" / f"{key}.json"
        cases.append({"name": name, "key": key, "payload": payload, "news": news, "stdout": out.getvalue(),
                      "lease": lf.read_text() if lf.exists() else None,
                      "news_left": nf.read_text() if nf.exists() else None})
        if lf.exists():
            lf.unlink()
(OUT / "lease.json").write_text(json.dumps({"now": T, "cases": cases}, ensure_ascii=False, indent=1))
print("ok", OUT)
