import time
from pathlib import Path

from foreshell import shellparse as sp
from foreshell.model import Context, Model
from foreshell.store import Event, history_to_events, is_sensitive, is_usable, read_zsh_history


def ev(cmd, t, sid="s", cwd="/w", exit=0):
    return Event(float(t), sid, cwd, cmd, exit)


def feed(model, cmds, sid="s", cwd="/w", t0=1000):
    hist = []
    for i, c in enumerate(cmds):
        e = ev(c, t0 + i, sid, cwd)
        model.observe(e, hist[-8:])
        hist.append(e)
    return hist


def predict(model, hist, buffer="", cwd="/w"):
    ctx = Context(history=hist[-8:], cwd=cwd, buffer=buffer, now=hist[-1].ts + 1 if hist else 0, use_git=False)
    r = model.rank(ctx)
    return r[0].cmd if r else None


# ----------------------------------------------------------------- shellparse
def test_lex_keeps_quotes_and_spans():
    s = """git commit -m "fix: it's \\"done\\"" && echo 'a b'"""
    toks = sp.lex(s)
    vals = [t.value for t in toks]
    assert vals == ["git", "commit", "-m", 'fix: it\'s "done"', "&&", "echo", "a b"]
    assert toks[3].raw(s).startswith('"') and toks[3].quote == '"'


def test_head():
    assert sp.head("git -C repo commit -m x") == "git commit"
    assert sp.head("sudo FOO=1 make test") == "make test"
    assert sp.head("ls -la") == "ls"
    assert sp.head("docker compose up -d") == "docker compose"


def test_abstract_binds_arguments_and_keeps_quoting():
    t = sp.abstract('cd "my dir"', 'mkdir -p "my dir"')
    assert t == "cd \x00last\x00"
    assert sp.instantiate(t, "mkdir other") == "cd other"
    assert sp.instantiate(t, "mkdir 'x y'") == "cd 'x y'"
    t = sp.abstract("git push -u origin feat/login", "git checkout -b feat/login")
    assert sp.instantiate(t, "git checkout -b fix/bug") == "git push -u origin fix/bug"


def test_message_slot():
    t = sp.abstract('git commit -m "update readme"', "git add README.md")
    assert t == 'git commit -m \x00msg"\x00'
    out = sp.instantiate(t, "git add x", msg_fn=lambda: 'say "hi"')
    assert out == 'git commit -m "say \\"hi\\""'
    assert sp.instantiate(t, "git add x", msg_fn=lambda: None) is None


# -------------------------------------------------------------------- privacy
def test_secrets_are_never_learned():
    for s in ["export OPENAI_API_KEY=sk-abcdefghijklmnopqrstuvwx", "curl -H 'Authorization: Bearer abcdefghijklmnop'",
              "mysql --password=hunter2", "git clone https://me:pw@github.com/x/y", "echo ghp_abcdefghijklmnopqrstuvwxyz"]:
        assert is_sensitive(s), s
        assert not is_usable(s)
    assert not is_usable(" ls")  # leading space = private
    assert is_usable("git status")


def test_zsh_history_parser(tmp_path: Path):
    p = tmp_path / "h"
    # metafied é (0xC3 0xA9 -> 0xC3 0x83 0x89) and a multi-line command
    p.write_bytes(b": 100:0;echo caf\xc3\x83\x89\n: 101:0;for i in 1 2\\\ndo echo $i\\\ndone\n: 102:3;ls\n")
    entries = read_zsh_history(p)
    assert [e[2] for e in entries] == ["echo café", "for i in 1 2\ndo echo $i\ndone", "ls"]
    evs = history_to_events(entries)
    assert [e.cmd for e in evs] == ["echo café", "ls"]  # multi-line not used for suggestions


# ---------------------------------------------------------------------- model
def test_git_add_then_commit_message_is_synthesized():
    m = Model()
    m.msg_fn = lambda cwd, prev, lower: None  # replaced below via fallback path
    from foreshell import msggen

    m.msg_fn = msggen.commit_message  # no git repo at /w -> falls back to `git add` args
    hist = feed(m, ["git status", "git add app.py", 'git commit -m "update app.py"', "git push",
                    "git add docs.md", 'git commit -m "update docs"', "git push"])
    hist += feed(m, ["git add README.md"], t0=2000)
    assert predict(m, hist) == 'git commit -m "update readme"'


def test_workflow_generalizes_to_new_arguments():
    m = Model()
    hist = feed(m, ["mkdir api", "cd api", "ls", "mkdir web", "cd web", "ls"])
    hist += feed(m, ["mkdir brand-new"], t0=2000)
    assert predict(m, hist) == "cd brand-new"


def test_prefix_completion_prefers_context():
    m = Model()
    # globally `git push` is more frequent, but after `git add` you commit
    hist = feed(m, ["git push"] * 3 + ["git add x", "git commit -m 'x'", "ls", "git add y", "git commit -m 'y'", "ls"])
    hist += feed(m, ["git add z"], t0=3000)
    assert predict(m, hist, buffer="git ") == "git commit -m 'update z'"


def test_online_learning_moves_weights():
    m = Model()
    hist = feed(m, ["make build", "make test", "make build", "make lint"])
    ctx = Context(history=hist[-1:], cwd="/w", now=2000, use_git=False)
    before = list(m.w["next"])
    r = m.rank(ctx)
    assert m.learn(r, "make lint", "next")
    assert m.w["next"] != before


def test_confidence_is_probability():
    m = Model()
    hist = feed(m, ["a", "b"] * 5)
    ctx = Context(history=hist[-1:], cwd="/w", now=2000, use_git=False)
    r = m.rank(ctx)
    c = m.confidence(r, "next", True)
    assert 0.0 < c < 1.0
