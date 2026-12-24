import shutil
import subprocess
import time

import pytest

from foreshell import board, config, links, providers, starters, store
from foreshell.daemon import Engine, screen
from foreshell.links import Links
from foreshell.store import Event


def engine(**over):
    cfg = config.load()
    cfg["suggestions"].update(over)
    return Engine(cfg, llm=False)


def run(e, *cmds, sid="s", cwd="/w"):
    for x in cmds:
        e.record(sid, "0", "1", cwd, x)


def after(e, prev, buffer=""):
    r = e.query({"history": [prev], "buffer": buffer, "k": 20})
    return {x["cmd"]: x["score"] for x in r["candidates"]}, r


# ------------------------------------------------------------------ starters
def test_starters_are_valid_and_harmless():
    for x in starters.CONNECTIONS:
        links.validate(x.when, x.then, x.score)
        assert not providers.is_destructive(x.then), x.then
        assert links.suggest(x.when, x.then, board.example(x.when), lambda: "m"), x.when
    for c in starters.COMMANDS:
        assert not providers.is_destructive(c) and not store.is_sensitive(c), c


def test_day_one():
    e = engine()
    assert after(e, "mkdir photos")[1]["candidates"][0]["cmd"] == "cd photos" and after(e, "mkdir photos")[1]["shown"]
    assert next(iter(after(e, "git clone https://github.com/me/app.git")[0])) == "cd app"
    assert next(iter(after(e, "git clone https://github.com/me/app")[0])) == "cd app"
    assert next(iter(after(e, "pwd", "git s")[0])) == "git status"
    assert not after(engine(starters=False), "mkdir photos")[0]


def test_starters_fade_as_habits_form():
    e = engine()
    first = after(e, "mkdir x")[0]["cd x"]
    for i in range(40):
        run(e, f"mkdir d{i}", "code .")
    scores, _ = after(e, "mkdir x")
    assert next(iter(scores)) == "code ." and first == 90


def test_personal_history_comes_before_starter_commands():
    e = engine()
    run(e, "git stash list")
    assert next(iter(after(e, "pwd", "git st")[0])) == "git stash list"


# -------------------------------------------------------------- final scores
def test_the_number_you_set_is_the_number_that_counts():
    e = engine()
    run(e, *["make", "make test"] * 5)
    mine = Links(config.LINKS)
    mine.put("make", "make install", 70)
    mine.put("make", "make docs", 71)
    mine.put("make", "make test", 5)          # learned, but turned down
    scores, r = after(e, "make")
    assert list(scores)[:2] == ["make docs", "make install"] and scores["make test"] == 5
    assert scores["make docs"] == 71 and r["confidence"] == 0.71


def test_options_reach_the_shell_in_order():
    e = engine(count=3, list="always")
    for n, s in ((1, 40), (2, 90), (3, 60), (4, 50)):
        Links(config.LINKS).put("make", f"echo {n}", s)
    run(e, "make")
    d, _ = e.predict("s", "1", "/w", "")
    assert e._reply("1", d, d.top) == ["S", "1", "echo 2", "list", "echo 2", "echo 3", "echo 4"]
    e.cfg["suggestions"]["next"] = False      # nothing appears before you type, not even the list
    d, _ = e.predict("s", "2", "/w", "")
    assert e._reply("2", d, d.top) == ["S", "2", "", "", "echo 2", "echo 3", "echo 4"]
    d, _ = e.predict("s", "3", "/w", "echo")
    assert e._reply("3", d, d.top)[3] == "list"


def test_board_groups_every_source_with_real_scores():
    e = engine()
    run(e, "git add a.py", 'git commit -m "x"', "git add b.py", "git push", "git add c.py", "git push")
    Links(config.LINKS).put("git add {f}", "git diff --cached {f}", 77)
    rows = links.learned([("git add a.py", 'git commit -m "x"', 1), ("git add b.py", "git push", 2)], min_count=1)
    groups = board.build(rows, Links(config.LINKS).items, True, lambda c: e.query({"after": c})["after"])
    add = [g for g in groups if g["when"].startswith("git add")]
    assert len(add) == 1                       # `git add {f}` and `git add ...` are the same kind of command
    opts = {o["then"]: o for o in add[0]["options"]}
    assert opts["git diff --cached {f}"]["score"] == 77 and opts["git push"]["kind"] == "learned" and opts["git status"]["kind"] == "starter"
    assert [o["offered"] for o in add[0]["options"]].count(True) == 1 and add[0]["options"][0]["offered"]
    assert add[0]["options"][0]["score"] == max(o["score"] for o in add[0]["options"])


# ------------------------------------------------------------------ all tabs
def test_a_new_tab_continues_from_the_others():
    e = engine()
    run(e, "mkdir photos", sid="one", cwd="/w")
    run(e, "ls", sid="two", cwd="/elsewhere")
    assert e.predict("new", "1", "/w", "")[0].top == "cd photos"      # same folder wins over most recent
    run(e, "pwd", sid="new", cwd="/w")
    assert [x.cmd for x in e.predict("new", "2", "/w", "")[1].history] == ["pwd"]   # then it's on its own


def test_ai_sees_this_tab_topped_up_from_the_others():
    e = engine()
    run(e, *[f"echo {i}" for i in range(60)], sid="one")
    run(e, "make", sid="two")
    seen = [x.cmd for x in e.for_llm("two")]
    assert seen[-1] == "make" and seen[-2] == "echo 59" and len(seen) == 50
    assert len(e.for_llm("one")) >= 60
    e.cfg["llm"]["context"] = "recent"
    assert len(e.for_llm("one")) == 10 and [x.cmd for x in e.for_llm("two")] == ["make"]
    e.cfg["llm"]["context"] = "none"
    assert e.for_llm("one") == []


def test_commands_from_shells_without_foreshell(monkeypatch, tmp_path):
    now = time.time()
    hist = tmp_path / "hist"
    monkeypatch.setattr(store, "default_history_files", lambda: [("zsh", hist)])
    e = engine()
    hist.write_text(f": {int(now - 900)}:0;before foreshell\n")
    e.follow_history_files()                       # first look only sets the starting point
    assert not e.store.all()
    e.store.mark(now - 800)
    e.store.add(Event(now - 295, "s", "/w", "seen here", 0, 5000))
    with hist.open("a") as f:
        for ago, cmd in ((700, "make other"), (300, "seen here"), (200, "export API_KEY=abc"), (5, "still running")):
            f.write(f": {int(now - ago)}:0;{cmd}\n")
    e.follow_history_files()
    assert sorted(x.cmd for x in e.store.all()) == ["make other", "seen here"] and "make other" in e.model.count
    e.store.forget("make other")
    e.follow_history_files()
    assert [x.cmd for x in e.store.all()] == ["seen here"]   # forgotten stays forgotten


@pytest.mark.parametrize("pane", ["", "%1; rm x", "0"])
def test_screen_refuses_odd_panes(pane):
    assert screen(("/tmp/s", pane)) == "" and screen(None) == ""


def test_board_scores_commit_messages():
    e = engine()
    run(e, *[c for i in range(12) for c in (f"git add f{i}.py", f'git commit -m "update f{i}"')])
    rows = links.learned([(f"git add f{i}.py", f'git commit -m "update f{i}"', i) for i in range(12)], min_count=1)
    g = next(g for g in board.build(rows, [], True, lambda c: e.query({"after": c})["after"]) if g["when"].startswith("git add"))
    assert "{message}" in g["options"][0]["then"] and g["options"][0]["offered"] and g["options"][0]["score"] > 50


def test_importing_again_counts_nothing_twice(monkeypatch, tmp_path):
    import argparse
    from foreshell import cli
    hist, now = tmp_path / "hist", time.time()
    hist.write_text("".join(f": {int(now - 500 + i)}:0;make {i}\n" for i in range(5)))
    monkeypatch.setattr(store, "default_history_files", lambda: [("zsh", hist)])
    s = store.Store(config.DB)
    s.mark(now - 1000)
    store.new_in_files(s, now)
    for _ in range(2):
        cli.cmd_import(argparse.Namespace(file=None))
        store.new_in_files(store.Store(config.DB), time.time())
    assert sorted(x.cmd for x in store.Store(config.DB).all()) == [f"make {i}" for i in range(5)]


@pytest.mark.skipif(not shutil.which("tmux"), reason="needs tmux")
def test_the_screen_is_read_from_tmux_without_secrets(tmp_path_factory):
    import tempfile
    d = tempfile.mkdtemp(prefix="fs", dir="/tmp")  # socket paths must be short
    sock, tm = d + "/s", ["tmux", "-f", "/dev/null", "-S", d + "/s"]
    try:
        subprocess.run([*tm, "new-session", "-d", "-x", "80", "-y", "20", "printf 'error: no module x\\nAPI_KEY=abcdef123456\\n'; sleep 20"], check=True)
        pane = subprocess.run([*tm, "list-panes", "-F", "#{pane_id}"], capture_output=True, text=True).stdout.strip()
        end = time.time() + 5
        while time.time() < end and "no module" not in screen((sock, pane)):
            time.sleep(0.1)
        text = screen((sock, pane))
        assert "error: no module x" in text and "abcdef" not in text
    finally:
        subprocess.run([*tm, "kill-server"], capture_output=True)
        shutil.rmtree(d)
