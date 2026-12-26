"""End-to-end check: drive a real interactive shell in a pty, render it with pyte.

    python tests/e2e_shell.py zsh [--omz]
    python tests/e2e_shell.py bash [--shell /path/to/bash]
    add --llm to have Apple's model write the commit message, instead of a stand-in

It starts without history, or with that of FORESHELL_HOME, which is only read. Each run works
on its own copy with its own daemon, so several can run at the same time. Needs pyte, and
`cargo build --release` first.
"""
from __future__ import annotations

import json
import os
import pty
import re
import select
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import shutil

import pyte

ROOT = Path(__file__).resolve().parent.parent
BIN = os.environ.get("FORESHELL_TEST_BIN") or str(ROOT / "target" / "release" / "foreshell")
COLS, ROWS = 110, 30
ESC, LEFT = "\x1b", "\x1b[D"


class Term:
    def __init__(self, argv, env, cwd):
        self.screen = pyte.Screen(COLS, ROWS)
        self.raw = b""  # everything it printed
        self.bells = 0
        self.screen.bell = self._bell  # before ByteStream, which looks its handlers up once
        self.stream = pyte.ByteStream(self.screen)
        pid, fd = pty.fork()
        if pid == 0:
            os.chdir(cwd)
            os.execve(argv[0], argv, env)
        self.pid, self.fd = pid, fd
        import fcntl, struct, termios
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))

    def _bell(self, *args):
        self.bells += 1

    def pump(self, secs=0.3):
        end = time.time() + secs
        while time.time() < end:
            r, _, _ = select.select([self.fd], [], [], 0.05)
            if r:
                try:
                    data = os.read(self.fd, 65536)
                except OSError:
                    return
                self.raw += data
                self.stream.feed(data)

    def send(self, s: str, wait=0.4):
        for ch in re.findall(r"\x1b\[[0-9;]*[A-Za-z]|.", s, re.S):  # a terminal sends an arrow at once
            os.write(self.fd, ch.encode())
            self.pump(0.02)
        self.pump(wait)

    def cursor_line(self) -> str:
        return self.screen.display[self.screen.cursor.y].rstrip()

    def ghost(self) -> str:
        """Text to the right of the cursor rendered in grey (fg=8 / brightblack)."""
        y = self.screen.cursor.y
        row = self.screen.buffer[y]
        out = []
        for x in range(self.screen.cursor.x, COLS):
            ch = row[x]
            if ch.fg in ("brightblack", "808080", "8") or ch.fg.startswith("bright_black"):
                out.append(ch.data)
            elif ch.data != " ":
                break
        return "".join(out).rstrip()

    def ghost_or_flame(self) -> str:
        """Everything to the right of the cursor, whatever its shade."""
        return self.cursor_line()[self.screen.cursor.x:].rstrip()

    def lines(self):
        return [l.rstrip() for l in self.screen.display if l.strip()]

    def close(self):
        try:
            os.write(self.fd, b"exit\r")
            time.sleep(0.2)
            os.kill(self.pid, 9)
        except OSError:
            pass


def closed(t):
    return not [l for l in t.lines() if "›" in l]


def usage(home):
    db = sqlite3.connect(f"file:{home}/history.db?mode=ro", uri=True)
    cmds = [c for c, in db.execute("SELECT cmd FROM events WHERE source='live' ORDER BY id DESC LIMIT 1")]
    rows = db.execute("SELECT accepted, source FROM usage ORDER BY id DESC LIMIT 1").fetchall()
    db.close()
    return [(c, *r) for c, r in zip(cmds, rows)]


def check(label, cond, detail=""):
    print(("  ✓ " if cond else "  ✗ ") + label + (f"   [{detail}]" if detail else ""))
    return cond


def check_zsh_replies(plugin, env, tmp):
    # The 8192-byte read splits a UTF-8 character. Its tail and the next two
    # replies arrive together. Echo exactly what reached the reply handler.
    data = ("x" * 8191 + "é\nsecond\nthird\n").encode()
    stream = tmp / "replies"
    stream.write_bytes(data)
    probe = """
        source "$1"
        _fs_reply() { print -r -- "$1" }
        exec 3<"$2"
        _fs_on_reply 3
        _fs_on_reply 3
        (( $+builtins[sysread] )) || _fs_on_reply 3
    """
    out = subprocess.check_output(["zsh", "-fic", probe, "probe", plugin, stream], env=env, cwd=tmp)
    assert out == data, "partial or combined zsh replies were lost"


def main():
    shell = sys.argv[1] if len(sys.argv) > 1 else "zsh"
    omz = "--omz" in sys.argv
    src = Path(os.environ.get("FORESHELL_HOME", "/nonexistent"))
    tmp = Path(tempfile.mkdtemp(prefix="fs-e2e-"))
    # Work on a throwaway copy: the test's own commands would otherwise be learned.
    home = str(tmp / "home")
    os.makedirs(home, mode=0o700)
    if (src / "history.db").exists():  # a plain copy would miss what's still in the WAL
        a, b = sqlite3.connect(f"file:{src / 'history.db'}?mode=ro", uri=True), sqlite3.connect(f"{home}/history.db")
        a.backup(b)
        a.close(), b.close()
    llm = "--llm" in sys.argv
    ai = {} if llm else {"provider": "command", "sees": "changes", "command": "cat >/dev/null; sleep 1.5; echo Fixed the thing"}
    Path(home, "config.json").write_text(json.dumps({"llm": ai, "suggestions": {"flicker": False, "dismiss": "esc"}}))
    Path(home, "suggestions.json").write_text(json.dumps(
        [{"when": "echo {a} {b}", "then": "printf %s {a}", "count": 400, "ts": 1},
         {"when": "echo {a} {b}", "then": "printf %s-%s {b} {a}", "count": 600, "ts": 2}]))
    repo = tmp / "repo"
    repo.mkdir()
    subprocess.run(["git", "init", "-q"], cwd=repo)
    (repo / "README.md").write_text("hi\n")
    env = {k: v for k, v in os.environ.items() if k not in ("ZDOTDIR",)}
    env.update(TERM="xterm-256color", FORESHELL_HOME=home, FORESHELL_BIN=BIN,
               HISTFILE=str(tmp / "hist"), PS1="$ ", PROMPT="$ ", LANG="en_US.UTF-8")
    env["skip_global_compinit"] = "1"  # Ubuntu's zsh may ask about folder permissions when it starts
    plugin = ROOT / "shell" / f"foreshell.{shell}"
    if shell == "zsh":
        check_zsh_replies(plugin, env, tmp)
        rc = tmp / ".zshrc"
        lines = ['HISTFILE="%s/hist"' % tmp]
        if omz:
            lines += ['export ZSH="$HOME/.oh-my-zsh"', 'ZSH_THEME=""', "DISABLE_AUTO_UPDATE=true",
                      "plugins=(git zsh-autosuggestions zsh-syntax-highlighting)", "source $ZSH/oh-my-zsh.sh",
                      'HISTFILE="%s/hist"' % tmp]
        lines += ["PROMPT='$ '", f"source {plugin}"]
        rc.write_text("\n".join(lines) + "\n")
        env["ZDOTDIR"] = str(tmp)
        argv = [shutil.which("zsh"), "-i"]
    else:
        rc = tmp / ".bashrc"
        rc.write_text(f"PS1='$ '\nHISTFILE={tmp}/hist\nsource {plugin}\n")
        bash = "/opt/homebrew/bin/bash" if Path("/opt/homebrew/bin/bash").exists() else "/bin/bash"
        if "--shell" in sys.argv:
            bash = sys.argv[sys.argv.index("--shell") + 1]
        argv = [bash, "--rcfile", str(rc), "-i"]

    subprocess.run([BIN, "start", "-q"], env=env, check=True)
    t = Term(argv, env, repo)
    for _ in range(50):  # keys typed before the prompt could go to something else
        t.pump(0.2)
        if t.cursor_line().endswith("$"):
            break
    else:
        print("no prompt after 10 seconds:", *t.lines(), sep="\n    | ")
    t.pump(2.0 if omz else 0.8)
    ok = True
    print(f"{shell}{' + oh-my-zsh/zsh-autosuggestions/zsh-syntax-highlighting' if omz else ''}:")
    if shell == "zsh":
        t.send("git st", wait=0.5)
        g = t.ghost()
        ok &= check("ghost text while typing 'git st'", g.startswith("atus"), f"line={t.cursor_line()!r} ghost={g!r}")
        t.bells = 0
        t.send("\x1b[C", wait=0.3)
        ok &= check("→ accepts it", t.cursor_line().endswith("git status"), t.cursor_line())
        ok &= check("→ doesn't beep", t.bells == 0, f"bells={t.bells}")
        t.send("\x15", wait=0.3)  # Ctrl-U
        t.send("git add README.md\r", wait=2.0)
        ok &= check("nothing on an empty line", not t.ghost(), f"ghost={t.ghost()!r}")
        t.send("g", wait=0.4)
        g = t.ghost()
        ok &= check("one letter gives what follows the last command", g.startswith("it commit"), f"ghost={g!r}")
        t.send("\x7f", wait=0.4)
        ok &= check("nothing again once it's cleared", not t.ghost(), f"ghost={t.ghost()!r}")
        t.send("g", wait=0.4)
        t.send("\x1b[C", wait=0.3)
        ok &= check("→ fills it in", "git commit -m" in t.cursor_line(), t.cursor_line())
        t.send("\x15", wait=0.3)
        t.send("echo one two\r", wait=0.8)
        t.bells = 0
        t.send("\x1b[B", wait=0.3)
        ok &= check("↓ on an empty line shows nothing", closed(t) and not t.ghost() and not t.bells, t.cursor_line())
        t.send("p", wait=0.4)
        t.send("\x1b[B", wait=0.3)
        rows = [l.strip() for l in t.lines()[-6:]]
        ok &= check("↓ lists the options and moves to the second", t.ghost() == "rintf %s one" and "› printf %s one" in rows
                    and "printf %s-%s two one" in rows, str(rows))
        t.send("\x1b[A", wait=0.3)
        ok &= check("↑ goes back to the first", t.ghost() == "rintf %s-%s two one", t.ghost())
        t.send("\x1b[A", wait=0.3)
        ok &= check("↑ on the first closes the list", closed(t) and t.ghost() == "rintf %s-%s two one", str(t.lines()[-3:]))
        t.send("\x1b[B", wait=0.3)
        t.send(ESC, wait=0.15)
        ok &= check("Esc dismisses the list and the grey text", closed(t) and not t.ghost(), str(t.lines()[-3:]))
        t.bells = 0
        t.send(ESC, wait=0.2)
        t.send("ri", wait=0.5)
        ok &= check("they stay away while you type", t.cursor_line().endswith("$ pri") and not t.ghost(), t.cursor_line())
        ok &= check("a second Esc doesn't beep or eat a key", t.bells == 0, f"bells={t.bells}")
        t.send("\x15", wait=0.3)
        t.send("git st", wait=0.5)
        t.send(ESC, wait=0.2)
        t.send("\x1b[B", wait=0.5)
        ok &= check("↓ brings them back", t.ghost() == "atus" and closed(t), f"ghost={t.ghost()!r}")
        t.send(ESC, wait=0.2)
        t.send("\x1b[C", wait=0.4)
        ok &= check("so does →, without accepting", t.ghost() == "atus" and t.screen.cursor.x == 8, f"ghost={t.ghost()!r} x={t.screen.cursor.x}")
        t.send(ESC, wait=0)
        t.pump(0.13)
        ok &= check("Esc dismisses grey text at once", not t.ghost() and t.screen.cursor.x == 8,
                    f"ghost={t.ghost()!r} x={t.screen.cursor.x}")
        t.send("\x15", wait=0.5)
        t.send("p", wait=0.5)
        ok &= check("clearing the line starts afresh", t.ghost() == "rintf %s-%s two one", f"ghost={t.ghost()!r}")
        t.send("\x15", wait=0.3)
        t.send("git st", wait=0.5)
        t.send(ESC, wait=0.2)
        t.send("\x7f" * 6, wait=0.5)
        t.send("p", wait=0.5)
        ok &= check("so does deleting it letter by letter", t.ghost() == "rintf %s-%s two one", f"ghost={t.ghost()!r}")
        t.send(ESC, wait=0.2)
        t.send("\x03", wait=0.6)
        t.send("p", wait=0.5)
        ok &= check("the next prompt has suggestions again", t.ghost() == "rintf %s-%s two one", f"ghost={t.ghost()!r}")
        t.send("\x15zzqq", wait=0.4)
        t.bells = 0
        t.send("\x1b[B", wait=0.3)
        ok &= check("↓ with nothing to offer doesn't beep", t.bells == 0 and t.cursor_line().endswith("$ zzqq"),
                    f"bells={t.bells} {t.cursor_line()}")
        t.send("\x15", wait=0.3)
        t.send("echo ab", wait=0.4)
        t.send("\x1b", wait=0.9)
        t.send("b", wait=0.3)
        t.send("X", wait=0.3)
        ok &= check("Esc then a letter still works", "echo Xab" in t.cursor_line(), t.cursor_line())
        t.send("\x15p", wait=0.5)
        t.send("\x1b[B", wait=0.3)
        t.send("r", wait=0.4)
        ok &= check("typing closes the list", not [l for l in t.lines() if "›" in l], str(t.lines()[-3:]))
        t.send("\x15", wait=0.5)
        t.send("\x1b[A", wait=0.3)
        ok &= check("↑ still goes through history", t.cursor_line().endswith("$ echo one two"), t.cursor_line())
        first = t.cursor_line()
        t.send("\x1b[A", wait=0.3)
        ok &= check("↑ again goes further back", t.cursor_line() != first, t.cursor_line())
        t.send("\x1b[B\x1b[B", wait=0.6)
        t.send("\x15p", wait=0.6)
        ok &= check("a suggestion you set, two variables", t.ghost() == "rintf %s-%s two one", f"ghost={t.ghost()!r}")
        t.send("\x1b[C\r", wait=0.8)
        ok &= check("counted as used", usage(home)[-1:] == [("printf %s-%s two one", 1, "yours")], str(usage(home)[-1:]))
        for _ in range(2):
            t.send("uname -s |\r  sed 's/zz/ab/\r  s/yy/cd/'\r", wait=0.8)
        t.send("una", wait=0.5)
        ok &= check("a command with several lines is one suggestion", t.cursor_line().endswith("$ uname -s | sed 's/zz/ab/")
                    and t.screen.display[t.screen.cursor.y + 1].strip() == "s/yy/cd/'", str(t.lines()[-3:]))
        t.send("\x1b[C", wait=0.3)
        ok &= check("→ fills in all of it", t.lines()[-1].strip() == "s/yy/cd/'" and t.screen.cursor.x > 5, str(t.lines()[-3:]))
        t.send("\x03", wait=0.4)
        (repo / "a.py").write_text("def login(): return redirect('/home')\n")
        t.send("git add a.py\r", wait=0.3)
        t.send("git c", wait=0.3)
        if not llm:
            ok &= check("a commit has a message from the files first", t.ghost().lower() == 'ommit -m "add readme and a.py"', t.ghost())
        t.pump(6 if llm else 2)
        ok &= check("and then the one the AI wrote", len(t.ghost()) > 20 and "a.py" not in t.ghost() if llm else t.ghost() == 'ommit -m "Fixed the thing"', t.ghost())
        t.send("\x1b[B", wait=0.3)
        ok &= check("the other one is the next option", t.ghost().lower() == 'ommit -m "add readme and a.py"', t.ghost())
        t.send("\x15", wait=0.3)
        if not llm:
            (repo / "b.py").write_text("x = 1\n")
            t.send("git add b.py\r", wait=0.3)
            t.send('git commit -m "a', wait=0.1)
            t.send("\x7f\x7f", wait=0.2)
            t.send('"A' if "Add" in t.ghost() else '"a', wait=2.2)
            ok &= check("the AI doesn't get in the way of typing along", ", a.py and b.py" in t.ghost(), t.cursor_line())
            t.send("\x15", wait=0.3)
        for n in range(8):
            (repo / f"folder{n}").mkdir()
            os.utime(repo / f"folder{n}", (1000 - n, 1000 - n))
        (repo / "folder0" / "in side").mkdir()
        os.utime(repo / "folder0", (2000, 2000))
        (repo / "Makefile").write_text("deploy:\n\ttouch ran\n")
        t.send("cd fo", wait=0.5)
        ok &= check("a folder you never went to", t.ghost() == "lder0", f"ghost={t.ghost()!r}")
        t.send("\x1b[B", wait=0.3)
        rows = [l.strip() for l in t.lines()]
        ok &= check("↓ shows five of them, and how many are left", "› cd folder1" in rows and "cd folder4" in rows
                    and "cd folder5" not in rows and "↓ 3 more" in rows, str(rows[-7:]))
        t.send("\x1b[B" * 6, wait=0.4)
        rows = [l.strip() for l in t.lines()]
        ok &= check("the list scrolls", t.ghost() == "lder7" and rows[-5:] == ["cd folder3", "cd folder4", "cd folder5", "cd folder6", "› cd folder7"], str(rows[-7:]))
        t.send("\x1b[A" * 7, wait=0.4)
        ok &= check("and back", t.ghost() == "lder0" and "› cd folder0" in [l.strip() for l in t.lines()], str(t.lines()[-6:]))
        t.send("\x15", wait=0.3)
        t.send("ls fo", wait=0.5)
        t.send("\x1b[C", wait=0.5)
        ok &= check("→ on a folder goes on with what's in it", t.cursor_line().rstrip().endswith("ls folder0/in\\ side/") and t.ghost() == "in\\ side/", t.cursor_line())
        t.send("\x15", wait=0.3)
        for n in range(30):
            (repo / f"many{n:02}").mkdir()
            os.utime(repo / f"many{n:02}", (900 - n, 900 - n))
        (repo / "many0z").mkdir()
        os.utime(repo / "many0z", (1, 1))
        t.send("echo\r", wait=0.5)
        t.send("cd m", wait=0.5)
        had = t.ghost() == "any00"
        t.send("any0", wait=0.5)  # along the grey text
        t.send("\x1b[B" * 10, wait=0.5)
        ok &= check("typing along a list that was cut off gets the rest", had and t.ghost() == "z", f"ghost={t.ghost()!r}")
        t.send("\x15", wait=0.3)
        t.send("cd many2", wait=0.5)
        t.send("\x7f", wait=0.5)
        had = t.ghost() == "20"
        t.send("\x1b[B", wait=0.3)
        ok &= check("so does deleting, and the grey text stays", had and t.ghost() == "00", f"ghost={t.ghost()!r}")
        t.send("\x15", wait=0.3)
        t.send("make d", wait=0.5)
        ok &= check("a make target, without running make", t.ghost() == "eploy" and not (repo / "ran").exists(), f"ghost={t.ghost()!r}")
        t.send("\x15", wait=0.3)
        t.send("git st", wait=0.5)
        t.send("\r", wait=0.8)
        enter_line = [l for l in t.lines() if l.startswith("$ git st")]
        ok &= check("Enter leaves no ghost text behind", enter_line and enter_line[-1] == "$ git st",
                    repr(enter_line[-1] if enter_line else None))
        t.send("zq\x1b[D\x1b[D", wait=0.3)
        ok &= check("← / editing mid-line still works", t.screen.cursor.x == 2, f"x={t.screen.cursor.x}")
        t.send("\x15", wait=0.2)
        fs = [BIN]
        subprocess.run(fs + ["restart", "-q"], env=env)
        t.pump(0.5)
        t.send("git st", wait=0.6)
        ok &= check("survives a daemon restart", t.ghost().startswith("atus"), f"ghost={t.ghost()!r}")
        t.send("\x15", wait=0.2)

        def shades():
            y, x = t.screen.cursor.y, t.screen.cursor.x
            return tuple(t.screen.buffer[y][i].fg for i in range(x, COLS) if t.screen.buffer[y][i].data != " ")

        def frames(secs):  # the different looks of the grey text during that time
            seen, end = [], time.time() + secs
            while time.time() < end:
                t.pump(0.03)
                if t.cursor_line().endswith("$ git status") and shades()[-1:] and (not seen or seen[-1] != shades()):
                    seen.append(shades())
            return seen

        subprocess.run(fs + ["settings", "flicker", "on"], env=env, stdout=subprocess.DEVNULL)
        t.pump(0.5)
        t.bells = 0
        t.send("git st", wait=0)
        seen = frames(3)
        calm = ("brightblack",) * 4
        ok &= check("a new suggestion flickers, each character by itself",
                    len(seen) > 8 and any(len(set(f)) > 2 for f in seen), f"{len(seen)} frames, like {seen[len(seen) // 2]}")
        t.send("\x15", wait=0.5)
        t.send("git comm", wait=0)  # one that's long enough to watch
        grown = [len(t.ghost_or_flame())]
        end = time.time() + 0.8
        while time.time() < end:
            t.pump(0.01)
            grown.append(len(t.ghost_or_flame()))
        steps = sorted(set(grown))
        ok &= check("its characters appear one after another", len(steps) >= 5 and grown[-1] == steps[-1]
                    and sorted(grown[grown.index(max(1, min(grown))):]) == grown[grown.index(max(1, min(grown))):], str(steps))
        t.send("\x15", wait=0.5)
        t.send("git st", wait=0)
        frames(2)
        ok &= check("and it keeps going", len(frames(1)) > 4)
        t.send("a", wait=0.3)
        ok &= check("typing along it keeps the rest", len(shades()) == 3 and t.cursor_line().endswith("$ git status"), str(shades()))
        t.send(ESC, wait=0.2)
        ok &= check("Esc dismisses it while it flickers", t.cursor_line().endswith("$ git sta"), t.cursor_line())
        t.send("\x15", wait=0.5)
        t.send("git st", wait=0.5)
        t.send("\x1b[C", wait=0.5)
        ok &= check("→ accepts it while it flickers", t.cursor_line().endswith("$ git status") and not shades(), t.cursor_line())
        ok &= check("flickering doesn't beep", t.bells == 0, f"bells={t.bells}")
        t.send("\x15", wait=0.5)
        t.send("git st", wait=0.5)
        subprocess.run(fs + ["settings", "flicker", "off"], env=env, stdout=subprocess.DEVNULL)
        t.pump(0.5)
        ok &= check("it isn't left half burnt when the daemon goes", shades() == calm, str(shades()))
        t.send("\x15", wait=0.2)
        t.send("zz$KEYTIMEOUT", wait=0.2)
        t.send("\x01echo \r", wait=0.6)
        ok &= check("Esc gives zsh its waiting time back", "zz40" in t.lines(), str(t.lines()[-3:]))

        def typed(key):  # the state after typing with the suggestion there, and then pressing it
            t.send("\x03", wait=0.3)
            t.send("git st", wait=0.5)
            had = t.ghost() == "atus"
            for k in key:
                t.send(k, wait=0.1)
            t.pump(0.6)
            return had, t.cursor_line().endswith("$ git status"), t.screen.cursor.x

        for name, key, others in (("left", [LEFT], []), ("esc", [ESC], [[LEFT]])):
            subprocess.run(fs + ["settings", "dismiss", name], env=env, stdout=subprocess.DEVNULL)
            t.bells = 0
            t.send("\r", wait=0.5)
            ok &= check(f"dismiss {name}", typed(key) == (True, False, 8) and not t.bells, f"{t.cursor_line()} x={t.screen.cursor.x} bells={t.bells}")
            for o in others:
                had, _, x = typed(o)
                t.send("\x1b[C", wait=0.3)
                ok &= check("  one ← only moves", had and x == 7 and t.ghost() == "atus", f"x={x} ghost={t.ghost()!r}")
        subprocess.run(fs + ["settings", "flicker", "on"], env=env, stdout=subprocess.DEVNULL)
        t.send("\x03", wait=0.3)
        t.send("bindkey -v\r", wait=0.8)
        t.send("git st", wait=0.5)
        t.send(ESC, wait=0.7)
        t.send("x", wait=0.3)
        ok &= check("in vi mode, Esc is still for commands", t.cursor_line().endswith("$ git s"), t.cursor_line())
        t.send("\x03", wait=0.3)
        t.send("bindkey -e\r", wait=0.5)
        subprocess.run(fs + ["settings", "flicker", "off"], env=env, stdout=subprocess.DEVNULL)
        subprocess.run(fs + ["stop", "-q"], env=env)
        t.pump(0.3)
        t.send("git st", wait=3.0)                  # finds no daemon -> spawns one in the background
        t.send("a", wait=0.6)                       # a fresh request now reaches the new daemon
        ok &= check("auto-starts the daemon when it's not running", t.ghost().startswith("tus"),
                    f"ghost={t.ghost()!r}")
        t.send("\x15", wait=0.3)
        t.send("git st", wait=0.5)
        t.send(ESC, wait=0.2)
        t.send("ash list\r", wait=1.0)
        db = sqlite3.connect(f"file:{home}/history.db?mode=ro", uri=True)
        row = db.execute("SELECT typed, accepted, dismissed FROM usage ORDER BY id DESC LIMIT 1").fetchone()
        db.close()
        ok &= check("what was typed and dismissed is counted", row == (1, 0, "git status"), str(row))
    else:
        t.send("git add README.md\r", wait=1.5)
        hint = [l for l in t.lines() if "↳" in l]
        major = int(subprocess.run([argv[0], "-c", "echo ${BASH_VERSINFO[0]}"], capture_output=True,
                                   text=True).stdout.strip() or 0)
        if major < 4:
            ok &= check("hint line predicts next command", bool(hint) and "git commit" in hint[-1], hint[-1] if hint else "none")
        else:
            ok &= check("nothing before you type", not hint, str(hint))
        if major < 4:
            t.send("\x1d", wait=0.4)
            ok &= check("Ctrl-] inserts it, quotes intact", bool(hint) and t.cursor_line() == "$ " + hint[-1].split("↳ ")[-1].split("   ")[0] and t.cursor_line().endswith('"'), t.cursor_line())
            t.send("\x15", wait=0.2)
        else:
            t.send("\x1b[C", wait=0.6)
            ok &= check("→ on an empty line does nothing", t.cursor_line().endswith("$"), t.cursor_line())
            t.send("g\x1b[C", wait=0.6)
            ok &= check("→ completes with what follows the last command", "git commit" in t.cursor_line(), t.cursor_line())
            t.send("\x15", wait=0.2)
            t.send("git st\x1b[C", wait=0.6)
            ok &= check("→ completes what you typed", t.cursor_line().endswith("git status"), t.cursor_line())
            t.send("\x15", wait=0.2)
            (repo / "some where").mkdir()
            t.send("cd so\x1b[C", wait=0.8)
            ok &= check("→ completes a folder you never went to", t.cursor_line().endswith("$ cd some\\ where"), t.cursor_line())
            t.send("\x15", wait=0.2)
            t.send("ls\x1b[D\x1b[D\x1b[C", wait=0.4)
            ok &= check("→ mid-line just moves", t.cursor_line().endswith("$ ls") and t.screen.cursor.x == 3, f"x={t.screen.cursor.x}")
            t.send("\x05\x15", wait=0.2)
        t.send("echo one two\r", wait=1.0)
        hint = [l for l in t.lines() if "↳" in l][-1:]
        if major < 4:
            ok &= check("a suggestion you set, two variables", bool(hint) and "printf %s-%s two one" in hint[0], str(hint))
        else:
            t.send("p\x1b[C", wait=0.6)
            ok &= check("a suggestion you set, two variables", t.cursor_line().endswith("$ printf %s-%s two one"), t.cursor_line())
            t.send("\x1b[C", wait=1.0)
            ok &= check("→ again gives the next option", t.cursor_line().endswith("$ printf %s one"), t.cursor_line())
            for _ in range(9):
                if t.cursor_line().endswith("$ p"):
                    break
                t.send("\x1b[C", wait=0.3)
            ok &= check("→ after the last option brings back what you typed", t.cursor_line().endswith("$ p"), t.cursor_line())
            t.send("\x1b[C\r", wait=1.0)
            ok &= check("counted as used", usage(home)[-1:] == [("printf %s-%s two one", 1, "yours")], str(usage(home)[-1:]))
            for _ in range(2):
                t.send("uname -s |\r  sed 's/zz/ab/\r  s/yy/cd/'\r", wait=0.8)
            t.send("una\x1b[C", wait=0.6)
            ok &= check("a command with several lines is one suggestion", any(l.endswith("sed 's/zz/ab/") for l in t.lines()[-2:]) and "s/yy/cd/'" in t.lines()[-1], str(t.lines()[-3:]))
            t.send("\x03", wait=0.4)
            (repo / "a.py").write_text("def login(): return redirect('/home')\n")
            t.send("git add a.py\r", wait=6 if llm else 2.5)
            t.send("git c\x1b[C", wait=0.6)
            ok &= check("the AI wrote the commit message", 'git commit -m "' in t.cursor_line() and "a.py" not in t.cursor_line().lower() if llm else t.cursor_line().endswith('git commit -m "Fixed the thing"'), t.cursor_line())
            t.send("\x1b[C", wait=0.6)
            ok &= check("→ again gives the one from the files", t.cursor_line().lower().endswith('add readme and a.py"'), t.cursor_line())
            t.send("\x03", wait=0.3)
    t.close()
    subprocess.run([BIN, "stop", "-q"], env=env)
    print("\n".join("    | " + l for l in t.lines()[-8:]))
    shutil.rmtree(tmp, ignore_errors=True)  # it holds a copy of the history
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
