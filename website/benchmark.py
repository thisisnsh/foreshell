#!/usr/bin/env python3
"""Time how long zsh suggestion plugins take to show grey text on this computer.

    python3 benchmark.py
    python3 benchmark.py --rounds 100 --history 20000
    python3 benchmark.py --add mytool 'source ~/mytool/mytool.zsh'

It opens a real zsh for each tool, with an empty configuration, a made-up history and its own
folder. It types one letter, waits for the rest of the command to appear, clears the line and does it again.
Your own shell, history and settings aren't read or changed. Needs Python 3.8 or newer and zsh.
"""
import argparse, fcntl, os, pty, random, select, shutil, signal, statistics, struct, subprocess, sys, tempfile, termios, time
from pathlib import Path

COMMAND = "zzbench alpha bravo charlie"  # a function that does nothing
LETTER, REST = COMMAND[0].encode(), COMMAND[1:].encode()
AUTOSUGGESTIONS = [
    "~/.oh-my-zsh/custom/plugins/zsh-autosuggestions", "~/.zsh/zsh-autosuggestions",
    "/opt/homebrew/share/zsh-autosuggestions", "/usr/local/share/zsh-autosuggestions",
    "/home/linuxbrew/.linuxbrew/share/zsh-autosuggestions",
    "/usr/share/zsh-autosuggestions", "/usr/share/zsh/plugins/zsh-autosuggestions"]


class Shell:
    def __init__(self, folder, env):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(folder)
            os.execvpe("zsh", ["zsh", "-i"], env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 110, 0, 0))

    def send(self, data):
        os.write(self.fd, data)

    def wait(self, text, secs):
        """Seconds until the text is printed, or None."""
        start, seen = time.perf_counter(), b""
        while (left := start + secs - time.perf_counter()) > 0:
            if select.select([self.fd], [], [], left)[0]:
                try:
                    seen += os.read(self.fd, 65536)
                except OSError:
                    return None
                if text in seen:
                    return time.perf_counter() - start
        return None

    def settle(self, secs=0.15):
        """Read until it has been quiet for this long."""
        while select.select([self.fd], [], [], secs)[0]:
            try:
                if not os.read(self.fd, 65536):
                    return
            except OSError:
                return

    def close(self):
        try:
            os.kill(self.pid, signal.SIGKILL)
            os.waitpid(self.pid, 0)
        except OSError:
            pass
        os.close(self.fd)


def write_history(file, lines):
    rng, now = random.Random(1), int(time.time()) - lines
    words = ["build", "test", "main", "docs", "src", "api", "web", "logs", "data", "tmp"]
    tools = ["git log", "ls", "cat", "grep -r", "docker run", "npm run", "make", "ssh", "cd", "cargo test"]
    file.write_text("".join(f": {now + n}:0;{rng.choice(tools)} {rng.choice(words)}-{rng.randrange(lines)}\n" for n in range(lines)))


def run(lines, args, folder, extra):
    """The times of one tool in ms, one per round. Rounds without a suggestion are None."""
    write_history(folder / "history", args.history)
    (folder / ".zshrc").write_text("\n".join([
        "unsetopt beep", f"HISTFILE='{folder}/history'", f"HISTSIZE={args.history + 1000}", f"SAVEHIST={args.history + 1000}",
        "setopt extended_history", "zzbench() { : }", "PROMPT='ready> '", *lines]) + "\n")
    drop = ("ZSH_AUTOSUGGEST", "FORESHELL")
    env = {k: v for k, v in os.environ.items() if not k.startswith(drop)}
    env.update(ZDOTDIR=str(folder), TERM="xterm-256color", skip_global_compinit="1", **extra)
    shell = Shell(folder, env)
    try:
        if shell.wait(b"ready> ", 20) is None:
            sys.exit("zsh didn't show a prompt")
        shell.settle(1.0)
        for _ in range(3):  # run it a few times, so that every tool knows it
            shell.send(COMMAND.encode() + b"\r")
            shell.settle(0.4)
        times = []
        for _ in range(args.rounds):
            shell.send(LETTER)
            took = shell.wait(REST, 2)
            times.append(took and took * 1000)
            shell.settle()
            shell.send(b"\x15")  # Ctrl-U clears the line
            shell.settle()
            if len(times) == 3 and not any(times):
                break  # it doesn't suggest anything
        return times
    finally:
        shell.close()


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--rounds", type=int, default=40, help="how many times to type the letter (40)")
    p.add_argument("--history", type=int, default=5000, help="how many commands the made-up history has (5000)")
    p.add_argument("--add", nargs=2, action="append", default=[], metavar=("NAME", "LINE"), help="another tool, and the line for .zshrc that loads it")
    args = p.parse_args()
    if not shutil.which("zsh"):
        sys.exit("zsh isn't installed")

    tools, foreshell = [], shutil.which("foreshell") or shutil.which(os.path.expanduser("~/.foreshell/bin/foreshell"))
    found = [f for d in AUTOSUGGESTIONS if (f := Path(d).expanduser() / "zsh-autosuggestions.zsh").exists()]
    if found:
        tools.append(("zsh-autosuggestions", [f"source '{found[0]}'"]))
    if foreshell:
        tools.append(("foreshell", None))
    tools += [(name, [line]) for name, line in args.add]
    if not tools:
        sys.exit("Found no zsh-autosuggestions and no foreshell. Name a tool with --add")

    print(f"{args.rounds} rounds, {args.history} commands in the history. Times are in milliseconds.\n")
    print(f"{'':22}{'middle':>8}{'slowest 5%':>12}{'missed':>8}")
    for name, lines in tools:
        # A short path: the address of a Unix socket can't be long
        with tempfile.TemporaryDirectory(prefix="bench-", dir="/tmp") as tmp:
            folder, extra = Path(tmp), {}
            if lines is None:
                home = folder / "fs"
                home.mkdir(mode=0o700)
                extra = {"FORESHELL_HOME": str(home), "FORESHELL_BIN": foreshell}
                own = {**os.environ, **extra}
                quiet = dict(env=own, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                for setting in (["flicker", "off"], ["ai", "off"]):  # the flicker draws the text bit by bit
                    subprocess.run([foreshell, "settings", *setting], **quiet)
                subprocess.run([foreshell, "start", "--quiet"], **quiet)
                lines = [f"source '{home}/shell/foreshell.zsh'"]
            try:
                times = run(lines, args, folder, extra)
            finally:
                if extra:
                    subprocess.run([foreshell, "stop", "--quiet"], **quiet)
        got = sorted(t for t in times if t is not None)
        if got:
            slow = got[min(len(got) - 1, int(len(got) * 0.95))]
            print(f"{name:22}{statistics.median(got):8.1f}{slow:12.1f}{len(times) - len(got):8}")
        else:
            print(f"{name:22}{'no suggestion appeared':>28}")


if __name__ == "__main__":
    main()
