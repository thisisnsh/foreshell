import json

import pytest

from foreshell import config, links
from foreshell.daemon import Engine
from foreshell.links import LinkError, Links, generalize, learned, suggest

MSG = lambda: "update readme"  # noqa: E731


@pytest.mark.parametrize("when,then,prev,want", [
    ("mkdir {a}", "cd {a}", "mkdir photos", "cd photos"),
    ("mkdir {a}", "cd {a}", "mkdir -p photos", "cd photos"),
    ("mkdir {a}", "cd {a}", "mkdir 'my dir'", "cd 'my dir'"),
    ("mkdir {a}", "cd {a}", "mkdir a b", None),
    ("mkdir {a}", "cd {a}", "rmdir photos", None),
    ("mkdir {a}", "cd {a}", "mkdir", None),
    ("cp {from} {to}", "diff {from} {to}", "cp a.txt b.txt", "diff a.txt b.txt"),
    ("mv {a} {b}", "mv {b} {a}", "mv x y", "mv y x"),
    ("git clone https://{host}/{user}/{repo}.git", "cd {repo}", "git clone https://github.com/me/app.git", "cd app"),
    ("git clone https://{host}/{user}/{repo}", "gh repo view {user}/{repo}", "git clone https://github.com/me/app",
     "gh repo view me/app"),
    ("git add {files...}", "git diff --cached {files...}", "git add a.py 'b c.py'", "git diff --cached a.py 'b c.py'"),
    ("git add ...", 'git commit -m "{message}"', "git add .", 'git commit -m "update readme"'),
    ("git add ...", "git status", "git add", "git status"),
    ("git checkout -b {b}", "git push -u origin {b}", "git checkout -b fix/x", "git push -u origin fix/x"),
    ("git checkout -b {b}", "git push -u origin {b}", "git checkout main", None),
    ("echo {{a}}", "echo {{a}} b", "echo {a}", "echo {a} b"),
    ("echo ${HOME}", "ls ${HOME}", "echo ${HOME}", "ls ${HOME}"),
    ("make {t}", 'echo "done {t}"', "make 'a$(x)'", 'echo "done a\\$(x)"'),       # escaped inside quotes
    ("get x/{n}", "rm {n}", "get 'x/a;reboot'", "rm 'a;reboot'"),                   # and quoted outside them
    ("test {a} {a}", "ok {a}", "test x x", "ok x"),
    ("test {a} {a}", "ok {a}", "test x y", None),
    ("make {t} && ls", "cat {t}", "make a && ls", "cat a"),
])
def test_templates(when, then, prev, want):
    links.validate(when, then, 50)
    assert suggest(when, then, prev, MSG) == want


@pytest.mark.parametrize("when,then,score,why", [
    ("", "ls", 50, "Both"), ("mkdir {a}", "cd {b}", 50, "{b}"), ("{x}", "ls", 50, "program name"),
    ("ls", "cat ...", 50, "first command"), ("ls", "pwd", 101, "0 to 100"), ("ls", "pwd", "9", "0 to 100"),
    ("ls", "mysql -phunter2", 50, "password"), ("ls\npwd", "ls", 50, "single line"), ("ls x{a...}", "cat {a}", 5, "separate"),
])
def test_bad_connections_say_why(when, then, score, why):
    with pytest.raises(LinkError, match=why.replace("{", r"\{")):
        links.validate(when, then, score)


def test_store_roundtrip_and_hand_edits():
    a = Links(config.LINKS)
    x = a.put("mkdir {a}", "cd {a}", 80)
    assert a.put("mkdir {a}", "cd {a}", 30).id == x.id and len(a.items) == 1  # same pair: updated
    y = a.put("ls", "pwd")
    a.put("ls", "pwd -P", 10, y.id)
    with pytest.raises(LinkError):
        a.put("mkdir {a}", "cd {a}", 1, y.id)
    b = Links(config.LINKS)
    assert [(i.when, i.then, i.score) for i in b.items] == [("mkdir {a}", "cd {a}", 30), ("ls", "pwd -P", 10)]
    config.LINKS.write_text("[{oops")
    b.refresh()
    assert b.error and len(b.items) == 2          # keeps working with the last good set
    with pytest.raises(LinkError, match="Fix the file"):
        b.put("a", "b")                           # and never overwrites the broken file
    assert config.LINKS.read_text() == "[{oops"
    config.LINKS.write_text(json.dumps([{"when": "a", "then": "b"}, {"when": "c", "then": "d"}]))
    b.refresh()
    assert not b.error and [i.id for i in b.items] == [1, 2] and b.items[0].score == links.DEFAULT_SCORE


@pytest.mark.parametrize("prev,cmd,want", [
    ("mkdir api", "cd api", ("mkdir {a}", "cd {a}")),
    ("git checkout -b x1", "git push -u origin x1", ("git checkout -b {a}", "git push -u origin {a}")),
    ("cp aa bb", "diff bb aa", ("cp {a} {b}", "diff {b} {a}")),
    ("git add README.md", 'git commit -m "docs"', ("git add ...", 'git commit -m "{message}"')),
    ("cd src && ls", "pwd", ("cd src && ls", "pwd")),
    ("awk '{print}' f1", "cat f1", ("awk ... {a}", "cat {a}")),
    ("echo '{x}' && ls", "pwd", ("echo '{{x}}' && ls", "pwd")),
])
def test_learned_connections_use_the_same_syntax(prev, cmd, want):
    assert generalize(prev, cmd) == want
    links.validate(*want, 50)
    got = suggest(*want, prev, MSG)
    assert got == (cmd if "{message}" not in want[1] else 'git commit -m "update readme"')


def test_learned_scores_are_shares():
    rows = learned([("mkdir a1", "cd a1", 2), ("mkdir b1", "cd b1", 1), ("mkdir c1", "ls", 1)], min_count=1)
    assert [(r["when"], r["then"], r["count"], r["score"]) for r in rows] == [("mkdir {a}", "cd {a}", 3, 75), ("mkdir ...", "ls", 1, 25)]


def engine():
    e = Engine(config.load(), llm=False)
    for i, c in enumerate(["git add a.py", "git push", "git add b.py", "git push", "git add c.py", "git push"]):
        e.record("s", "0", "1", "/w", c)
    return e


def offered(e, *hist, buffer=""):
    r = e.query({"history": list(hist), "buffer": buffer})
    return (r["candidates"][0]["cmd"] if r["candidates"] else None), r


def test_highest_score_wins():
    e = engine()
    assert offered(e, "git add z.py")[0] == "git push"
    x = Links(config.LINKS).put("git add {f}", "git diff --cached {f}", 100)
    top, r = offered(e, "git add z.py")
    assert top == "git diff --cached z.py" and r["connection"] == x.id and r["confidence"] == 1.0 and r["shown"]
    assert offered(e, "git add z.py", buffer="git d")[0] == "git diff --cached z.py"
    assert offered(e, "git add z.py", buffer="git p")[0] == "git push"  # typing something else rules it out
    Links(config.LINKS).put("git add {f}", "git diff --cached {f}", 1)
    assert offered(e, "git add z.py")[0] == "git push"


def test_zero_means_never_but_only_there():
    e = engine()
    Links(config.LINKS).put("git add ...", "git push", 0)
    assert "git push" not in [c["cmd"] for c in offered(e, "git add z.py")[1]["candidates"]]
    assert "git push" in [c["cmd"] for c in offered(e, "ls")[1]["candidates"]]


def test_zero_with_message_hides_real_messages():
    e = engine()
    e.record("s", "0", "1", "/w", "git add d.py")
    e.record("s", "0", "1", "/w", 'git commit -m "my words"')
    Links(config.LINKS).put("git add ...", 'git commit -m "{message}"', 0)
    assert not [c for c in offered(e, "git add d.py")[1]["candidates"] if "commit" in c["cmd"]]


def test_reused_arguments_get_a_lower_bar():
    e = Engine(config.load(), llm=False)
    for c in ["mkdir aa", "cd aa", "ls", "mkdir bb", "cd bb", "ls"]:
        e.record("s", "0", "1", "/w", c)
    d, _ = e.predict("t", "1", "/w", "")
    e.record("t", "0", "1", "/w", "mkdir cc")
    d, _ = e.predict("t", "2", "/w", "")
    assert d.top == "cd cc"
    e.cfg["min_confidence_next"] = e.cfg["min_confidence_bound"] = 1.0
    assert e.predict("t", "3", "/w", "")[0].top is None


def test_usage_is_measured():
    e = engine()
    e.cfg["min_confidence_next"] = 0.0
    e.record("s", "0", "1", "/w", "git add q.py")
    d, _ = e.predict("s", "1", "/w", "")
    assert d.top == "git push"
    e.accepted("s", "0", "git push")
    e.record("s", "0", "1", "/w", "git push")
    row = e.store.usage()[-1]
    assert row[1:] == (8, 1, 1, 1, 7, "history") or row[1:6] == (8, 1, 1, 1, 7)
    e.predict("s", "2", "/w", "")
    e.accepted("s", "0", "something else")   # accepted, then changed their mind
    e.record("s", "0", "1", "/w", "ls")
    assert e.store.usage()[-1][4:6] == (0, 0)
