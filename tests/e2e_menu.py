"""End-to-end check of the menus: `foreshell settings` and `foreshell connections` in a pty.

    python tests/e2e_menu.py [--show]

Needs what e2e_shell.py needs. Works on its own data, with its own daemon.
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from e2e_shell import BIN, ESC, LEFT, Term, check

UP, DOWN, RIGHT, ENTER = "\x1b[A", "\x1b[B", "\x1b[C", "\r"


def main():
    home = Path(tempfile.mkdtemp(prefix="fs-menu-"))
    (home / "config.json").write_text(json.dumps({"llm": {"enabled": False}}))
    env = dict(os.environ, TERM="xterm-256color", FORESHELL_HOME=str(home), LANG="en_US.UTF-8", PS1="$ ")
    env.pop("ENV", None)
    t = Term(["/bin/sh"], env, str(home))
    t.pump(0.5)
    ok = True

    def screen(name):
        if "--show" in sys.argv:
            print(f"--- {name}", *(l.rstrip() for l in t.screen.display), sep="\n")
        return "\n".join(t.lines())

    config = lambda: json.loads((home / "config.json").read_text()).get("suggestions", {})
    mine = lambda: [(x["when"], x["then"], x["score"]) for x in json.loads((home / "connections.json").read_text())]
    t.send(f"{BIN} settings\r", 1.5)
    ok &= check("settings open", "Options to choose from" in screen("settings"))
    t.send(RIGHT + DOWN + DOWN + DOWN + RIGHT, 0.3)
    ok &= check("arrows change them", config() == {"count": 6, "dismiss": "left-left"}, str(config()))
    t.pump(1.2)  # the daemon hears about it
    asked = subprocess.run([BIN, "talk", str(home / "foreshell.sock")], input="C\n", env=env, capture_output=True, text=True).stdout
    ok &= check("the daemon uses them", asked == "C\x1fleft-left\x1falways\n", repr(asked))
    t.send("\t", 0.5)
    ok &= check("Tab goes to connections", "Built in" in screen("connections") and "+ New connection" in screen("connections"))
    t.send(ENTER + "zip {a}" + ENTER + "unzip {a}" + DOWN + DOWN + "zip my.zip", 0.3)
    ok &= check("a new one shows what it would do", "Suggests  unzip my.zip" in screen("new connection"))
    t.send(ENTER, 0.5)
    ok &= check("it's saved, and its command is open", mine() == [("zip {a}", "unzip {a}", 90)] and "After  zip {a}" in screen("one command"), str(mine()))
    t.send(LEFT + LEFT, 1.0)
    ok &= check("arrows change its score", mine()[0][2] == 80 and "80  suggested" in screen("score"), str(mine()))
    t.send("\x7f", 0.5)
    # Nothing else follows zip, so that leads back to the list.
    ok &= check("backspace undoes it", mine() == [] and "+ New connection" in screen("undone"))
    t.send("mkdir photos", 0.3)
    ok &= check("typing finds the command", t.lines()[2].strip().startswith("› mkdir {dir}"), screen("search").strip().splitlines()[2])
    t.send(ENTER, 0.3)
    ok &= check("Enter opens it", "After  mkdir {dir}" in screen("found"))
    t.send(ESC, 0.2)
    t.send(ESC, 0.2)
    t.send(DOWN + ENTER + "mkdir photos" + ENTER, 0.6)
    ok &= check("trying a command", "cd photos" in screen("try"))
    t.send(ESC, 0.2)
    t.send(ESC, 0.5)
    # pyte has no second page, so look at what was asked of the terminal
    left = lambda: t.raw.count(b"\x1b[?1049h") == t.raw.count(b"\x1b[?1049l") == t.raw.count(b"\x1b[?7h\x1b[?25h")
    ok &= check("Esc closes it and the terminal is as before", left() and t.cursor_line().endswith("$"), t.cursor_line())
    t.send("stty -a | grep -c ' echo ' ; echo typed\r", 0.4)
    ok &= check("typing shows again", t.lines()[-2:] == ["typed", "$"], str(t.lines()[-3:]))
    t.send(f"{BIN} connections\r", 0.8)
    opened = not left()
    t.send("\x03", 0.4)
    ok &= check("Ctrl-C closes it", opened and left() and t.cursor_line().endswith("$"), t.cursor_line())
    t.send("clear\r", 0.2)
    t.send(f"{BIN} settings | cat\r", 0.6)
    ok &= check("a pipe gets plain text", "foreshell settings list always" in "\n".join(t.lines()))
    t.close()
    subprocess.run([BIN, "stop", "-q"], env=env)
    shutil.rmtree(home, ignore_errors=True)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
