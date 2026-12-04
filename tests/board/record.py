#!/usr/bin/env python3
import base64, importlib.machinery, importlib.util, pathlib, sys, tempfile

core = pathlib.Path(sys.argv[1]).resolve()
loader = importlib.machinery.SourceFileLoader("rec", str(core / "bin" / "squad-contract-record"))
spec = importlib.util.spec_from_loader("rec", loader)
rec = importlib.util.module_from_spec(spec)
loader.exec_module(rec)
S, case, world, card, j = rec.S, rec.case, rec.world, rec.card, rec.j
OUT = pathlib.Path(__file__).resolve().parent
LEAD = rec.LEAD
DESK = {"CLAUDE_CODE_SESSION_ID": "5e55e55e-0000-4000-8000-00000000000d"}


def ev(n, actor, kind, text=None, thread="t1", **more):
    e = {"n": n, "ts": "2026-12-03T11:00:00Z", "thread": thread, "actor": actor, "type": kind}
    if text is not None:
        e["text"] = text
    e.update(more)
    return rec.json.dumps(e, ensure_ascii=False) + "\n"


T1 = {f"{S}/app/threads/t1.events.jsonl": ev(1, "owner", "message", "Как дела с экспортом?") +
      ev(2, "desktop-5e55e55e", "message", "Готово, @you посмотри", mentions=["owner"])}
W1 = {**card("w1"), **rec.running("w1", task_id="2026-12-03-app-1")}


def cases():
    c = {}
    c["post-lead-thread"] = case(world(**T1), "post", "app", "t1", "Принято, беру в работу", **LEAD)
    c["post-lead-attach"] = case(world(**T1, **{"home/notes v1.txt": "строка 1\nline 2\n"}), "post", "app", "t1",
                                 "the notes", "--attach", "../home/notes v1.txt", **LEAD)
    c["post-lead-attach-twice"] = case(world(**T1, **{"home/a.txt": "a\n", f"{S}/app/threads/t1/a.txt": "old\n"}),
                                       "post", "app", "t1", "again", "--attach", "../home/a.txt", **LEAD)
    c["post-attach-missing"] = case(world(**T1), "post", "app", "t1", "x", "--attach", "../home/none.txt", **LEAD)
    c["post-attach-secret"] = case(world(**T1, **{"home/env.txt": "token ghp_" + "a" * 36 + "\n"}), "post", "app", "t1",
                                   "x", "--attach", "../home/env.txt", **LEAD)
    c["post-reopen"] = case(world(**{f"{S}/app/threads/t1.events.jsonl": ev(1, "owner", "message", "hi") +
                                     ev(2, "owner", "resolve")}), "post", "app", "t1", "one more thing", **LEAD)
    c["post-owner-worker"] = case(world(**W1, **{f"{S}/app/cards/w1.events.jsonl": ev(1, "squad", "run", "started", thread="w1")}),
                                  "post", "app", "w1", "@worker-w1 add the column «Итого»")
    c["post-lead-card-attach"] = case(world(**W1, **{"home/spec.md": "# spec\n"}), "post", "app", "w1", "the spec",
                                      "--attach", "../home/spec.md", **LEAD)
    c["post-no-member"] = case(world(**T1), "post", "app", "t1", "ask @nobody", **LEAD)
    c["post-no-thread"] = case(world(), "post", "app", "nope", "hi", **LEAD)
    c["post-no-project"] = case(world(), "post", "zz", "t1", "hi", **LEAD)
    c["post-empty"] = case(world(**T1), "post", "app", "t1", "  ", **LEAD)
    c["post-lead-long"] = case(world(**T1), "post", "app", "t1", "x" * 141, **LEAD)
    c["read-upto"] = case(world(**T1), "read", "app", "t1", "1")
    c["read-all"] = case(world(**T1, **{f"{S}/app/reads.json": j({"owner": {"t1": 1}, "lead-app": {"t1": 2}})}),
                         "read", "app", "t1")
    c["read-never-back"] = case(world(**T1, **{f"{S}/app/reads.json": j({"owner": {"t1": 2}})}), "read", "app", "t1", "1")
    c["read-no-message"] = case(world(**T1), "read", "app", "t1", "3")
    c["react-up"] = case(world(**T1), "react", "app", "t1", "2", "👍")
    c["react-down-own"] = case(world(**T1), "react", "app", "t1", "1", "👎")
    c["react-other-emoji"] = case(world(**T1), "react", "app", "t1", "2", "🎉")
    c["react-not-message"] = case(world(**{f"{S}/app/threads/t1.events.jsonl": ev(1, "owner", "resolve")}),
                                  "react", "app", "t1", "1", "👍")
    c["react-no-n"] = case(world(**T1), "react", "app", "t1", "9", "👍")
    c["resolve"] = case(world(**T1), "resolve", "app", "t1", **DESK)
    c["resolve-again"] = case(world(**{f"{S}/app/threads/t1.events.jsonl": ev(1, "owner", "message", "hi") +
                                       ev(2, "owner", "resolve")}), "resolve", "app", "t1")
    c["resolve-card"] = case(world(**W1), "resolve", "app", "w1")
    c["settle"] = case(world(**T1, **{f"{S}/app/board.json": j({"settled": {"t0": 4}, "snoozed": {}})}), "settle", "app", "t1")
    c["settle-agent"] = case(world(**T1), "settle", "app", "t1", **LEAD)
    return c


def hide_secrets(packed):
    shape = "gh" + "p_"
    for part in ("before", "after"):
        for rel, v in packed[part].items():
            if isinstance(v, str) and shape in v:
                packed[part][rel] = {"base64": base64.b64encode(v.encode()).decode()}
    return packed


def main():
    for f in OUT.glob("*.json"):
        f.unlink()
    with tempfile.TemporaryDirectory(prefix="squad-board-rec-") as t:
        for name, c in cases().items():
            cdir = pathlib.Path(t) / name
            rec.put_tree(c["files"], cdir / "before")
            (cdir / "cmd").write_text(j(c["cmd"]) + "\n")
            res = rec.run_case(cdir)
            rec.write_result(cdir, res)
            (OUT / f"{name}.json").write_text(j(hide_secrets(rec.pack(cdir))) + "\n")
            print(f"recorded {name}: exit {res['exit'].decode().strip()} {res['stdout'].decode()[:200]!r} "
                  f"{res['stderr'].decode()[:200]!r}")


main()
