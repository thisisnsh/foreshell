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
import time
from pathlib import Path

from e2e_shell import BIN, ESC, LEFT, Term, check

UP, DOWN, RIGHT, ENTER = "\x1b[A", "\x1b[B", "\x1b[C", "\r"


def main():
    home = Path(tempfile.mkdtemp(prefix="fs-menu-"))
    (home / "config.json").write_text(json.dumps({"llm": {"enabled": False}}))
    env = dict(os.environ, TERM="xterm-256color", FORESHELL_HOME=str(home), LANG="en_US.UTF-8", PS1="$ ")
    env.pop("ENV", None)
    env.pop("HISTFILE", None)
    env["HOME"] = str(home)  # its shell history is read below
    (home / ".zsh_history").write_text("".join(f": {1700000000 + i}:0;{c}\n" for i, c in enumerate(["make lint", "make ship"] * 6)))
    t = Term(["/bin/sh"], env, str(home))
    t.pump(0.5)
    ok = True

    def screen(name):
        if "--show" in sys.argv:
            print(f"--- {name}", *(l.rstrip() for l in t.screen.display), sep="\n")
        return "\n".join(t.lines())

    config = lambda: json.loads((home / "config.json").read_text()).get("suggestions", {})
    mine = lambda: [(x["when"], x["then"], x["score"]) for x in json.loads((home / "connections.json").read_text()) if not x.get("removed")]
    t.send(f"{BIN} settings\r", 1.5)
    ok &= check("settings open", "Show the options" in screen("settings") and "What the AI sees" not in screen("settings"))
    t.send(RIGHT + DOWN + RIGHT + DOWN + RIGHT, 0.3)
    ok &= check("arrows change them", config() == {"list": "always", "flicker": False, "dismiss": "esc"}, str(config()))
    t.pump(1.2)  # the daemon hears about it
    asked = subprocess.run([BIN, "talk", str(home / "foreshell.sock")], input="C\n", env=env, capture_output=True, text=True).stdout
    ok &= check("the daemon uses them", asked == "C\x1fesc\x1foff\n", repr(asked))
    t.send("\t", 0.5)
    ok &= check("Tab goes to connections", "From the template" in screen("connections") and "+ New connection" in screen("connections"))
    t.send(ENTER + "zip {a}" + ENTER + "unzip {a}" + DOWN + DOWN + "zip my.zip", 0.3)
    ok &= check("a new one shows what it would do", "Suggests  unzip my.zip" in screen("new connection"))
    t.send(ENTER, 0.5)
    ok &= check("it's saved, and its command is open", mine() == [("zip {a}", "unzip {a}", 90)] and "After  zip {a}" in screen("one command"), str(mine()))
    t.send(LEFT + LEFT, 1.0)
    ok &= check("arrows change its score", mine()[0][2] == 89 and "99  first" in screen("score"), str(mine()))
    t.send("\x7f", 0.5)
    ok &= check("backspace removes it", mine() == [] and "Press u to undo" in screen("removed"))
    t.send("u", 0.5)
    ok &= check("u brings it back", mine() == [("zip {a}", "unzip {a}", 89)] and "It's back" in screen("undone"))
    t.send("\x7f", 0.5)
    t.send("\x1b", 0.5)
    ok &= check("and Esc goes back to the list", mine() == [] and "+ New connection" in screen("list"))
    t.send("mkdir photos", 0.3)
    ok &= check("typing finds the command", t.lines()[2].strip().startswith("› mkdir {dir}"), screen("search").strip().splitlines()[2])
    t.send(ENTER, 0.3)
    ok &= check("Enter opens it", "After  mkdir {dir}" in screen("found"))
    t.send(ESC, 0.2)
    t.send(ESC, 0.2)
    t.send(DOWN + ENTER + "mkdir photos" + ENTER, 0.6)
    ok &= check("trying a command", "cd photos" in screen("try"))
    t.send(ESC, 0.2)
    t.send("\t", 0.3)
    row = lambda name: next((l for l in t.lines() if name in l), "")
    def pick(name):
        t.send("\x1b[H", 0.1)
        for _ in range(20):
            if row(name).strip().startswith("›"):
                break
            t.send(DOWN, 0.05)
        t.send(ENTER, 0.3)

    guess = lambda: subprocess.run([BIN, "predict", "--after", "make lint"], env=env, capture_output=True, text=True).stdout
    # Nothing was read from the shell's history yet: choosing it does that first.
    pick("Connections use your history")
    t.send("", 1)
    ok &= check("back to the template", "‹ Off ›" in row("Connections use your history"), row("Connections use"))
    ok &= check("without the history", "make ship" not in guess(), guess())
    pick("Connections use your history")
    t.send("", 3)
    ok &= check("and to the template with the history", "‹ On ›" in row("Connections use your history") and "make ship" in guess(), guess())
    pick("Export connections")
    t.send(ENTER, 0.6)
    saved = home / "foreshell-connections.json"
    ok &= check("connections are exported", saved.exists() and "Exported 0 of your own" in screen("exported"))
    pick("Connections use your history")
    t.send("", 1)
    ok &= check("the history can be left out again", "make ship" not in guess(), guess())
    data = json.loads(saved.read_text())
    data["yours"].append({"when": "zip {a}", "then": "unzip {a}", "score": 60})
    data["learned"].append({"when": "make lint", "then": "make ship", "score": 88})
    saved.write_text(json.dumps(data))
    pick("Import connections")
    t.send(ENTER, 2)
    ok &= check("connections are imported", "Imported 1 of your own" in screen("imported") and mine() == [("zip {a}", "unzip {a}", 60)])
    ok &= check("and used at once", "make ship" in guess(), guess())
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

    def fs(*args):
        r = subprocess.run([BIN, *args], env=env, capture_output=True, text=True)
        return r.returncode, r.stdout

    start = time.time()
    code, text = fs("check", "--shell", "zsh")
    ok &= check("the first screen is quick", time.time() - start < 1.5, f"{time.time() - start:.2f}s")
    ok &= check("what needs fixing comes first, without the lesson", code == 1 and "✗  zsh" in text.splitlines()[3] and "How to use it" not in text, text)
    (home / ".zshrc").write_text("# >>> foreshell >>>\n# <<< foreshell <<<\n")
    code, text = fs("check", "--shell", "zsh")
    ok &= check("then how to use it, with an example", code == 0 and 'Example: type "git st"' in text and "git st[atus]" in text and "off (optional)" in text, text)
    ok &= check("and the commands", all(f"foreshell {c}" in text for c in ("settings", "connections", "predict", "stats", "forget TEXT")), text)
    fs("settings", "history", "on")
    ok &= check("the history is a setting", fs("settings", "history") == (0, "on\n") and "make ship" in guess(), guess())
    fs("forget", "make ship")
    fs("settings", "history", "off")
    ok &= check("what was forgotten doesn't come back", "read" not in fs("settings", "history", "on")[1] and "make ship\n" not in fs("predict", "make s")[1])
    program = "cat >/dev/null; echo tar -tf x.tgz"
    code, text = fs("settings", "ai", "command", program)
    ok &= check("ai is a setting", code == 0 and fs("settings", "ai")[1].startswith("on: command"), text)
    ok &= check("its own settings show then", "ai-timeout" in fs("settings")[1])
    code, text = fs("settings", "ai", "command", "exit 3")
    ok &= check("one that doesn't work isn't saved", code == 1 and program in fs("settings", "ai")[1], text)
    fs("settings", "ai", "off")
    ok &= check("ai can be turned off, and on as it was", "ai-timeout" not in fs("settings")[1] and fs("settings", "ai", "on")[0] == 0 and program in fs("settings", "ai")[1])
    ok &= check("a server elsewhere needs a yes", fs("settings", "ai", "server", "https://ai.example.com/v1")[0] == 1 and program in fs("settings", "ai")[1])
    code, text = fs("llm", "use", "ollama", "tiny")
    ok &= check("old commands say what to use now", code == 2 and "foreshell settings ai ollama tiny" in text, text)
    t.close()
    subprocess.run([BIN, "stop", "-q"], env=env)
    shutil.rmtree(home, ignore_errors=True)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
