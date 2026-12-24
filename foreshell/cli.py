"""foreshell command line."""
from __future__ import annotations

import argparse
import json
import os
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path
from typing import Any, Dict, List, Optional

from . import __version__, config

US = "\x1f"
MARK_BEGIN = "# >>> foreshell >>>"
MARK_END = "# <<< foreshell <<<"

# --------------------------------------------------------------------------- utils
_tty = sys.stdout.isatty()


def c(code: str, s: str) -> str:
    return f"\033[{code}m{s}\033[0m" if _tty else s


_silent = False


def say(msg: str = "") -> None:
    if not _silent:
        print(msg, flush=True)


def step(msg: str) -> None:
    say(c("1;36", "▸ ") + msg)


def confirm(q: str, assume_yes: bool) -> bool:
    if assume_yes or not sys.stdin.isatty():
        return True
    ans = input(f"{q} [Y/n] ").strip().lower()
    return ans in ("", "y", "yes")


# ------------------------------------------------------------------------- daemon
def request(line: str, timeout: float = 3.0) -> Optional[str]:
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(timeout)
    try:
        s.connect(str(config.SOCK))
        s.sendall(line.encode() + b"\n")
        buf = b""
        while not buf.endswith(b"\n"):
            chunk = s.recv(65536)
            if not chunk:
                break
            buf += chunk
        return buf.decode("utf-8", "replace").rstrip("\n")
    except OSError:
        return None
    finally:
        s.close()


def daemon_pid() -> Optional[int]:
    r = request("PING", timeout=1.0)
    if r and r.startswith("PONG"):
        try:
            return int(r.split(US)[1])
        except (IndexError, ValueError):
            return -1
    return None


def start(quiet: bool = False) -> bool:
    if daemon_pid():
        return True
    config.ensure_home()
    if config.LOG.exists() and config.LOG.stat().st_size > 5_000_000:
        config.LOG.write_text("")
    with open(config.LOG, "a") as logf:
        subprocess.Popen(
            [sys.executable, "-m", "foreshell", "daemon"],
            stdin=subprocess.DEVNULL, stdout=logf, stderr=logf,
            start_new_session=True, close_fds=True,
        )
    for _ in range(100):
        time.sleep(0.05)
        if daemon_pid():
            if not quiet:
                say(c("32", "✓ ") + "daemon running")
            return True
    if not quiet:
        say(c("31", "✗ ") + f"daemon failed to start; see {config.LOG}")
    return False


def stop(quiet: bool = False) -> None:
    pid = daemon_pid()
    if not pid or pid < 0:
        try:
            pid = int(config.PIDFILE.read_text())
        except (OSError, ValueError):
            pid = None
    if pid:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        for _ in range(60):
            time.sleep(0.05)
            if not daemon_pid():
                break
    if not quiet:
        say("daemon stopped")


# ------------------------------------------------------------------------ install
def wrapper_path() -> Path:
    return config.HOME / "bin" / "foreshell"


def write_wrapper() -> Path:
    """A stable entry point for shell plugins, whatever installed us (pipx/uv/venv)."""
    p = wrapper_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(f'#!/bin/sh\nexec {shlex.quote(sys.executable)} -m foreshell "$@"\n')
    p.chmod(0o755)
    return p


def rc_files(shell: str) -> List[Path]:
    home = Path.home()
    if shell == "zsh":
        return [Path(os.environ.get("ZDOTDIR", str(home))) / ".zshrc"]
    files = [home / ".bashrc"] if (home / ".bashrc").exists() else []
    # macOS terminals start bash as a login shell, which reads .bash_profile
    if sys.platform == "darwin" or (home / ".bash_profile").exists() or not files:
        files.append(home / ".bash_profile")
    return files


def rc_block(shell: str) -> str:
    script = config.SHELL_DIR / f"foreshell.{shell}"
    lines = [MARK_BEGIN, "# AI next-command suggestions. Remove with: foreshell uninstall"]
    if os.environ.get("FORESHELL_HOME"):
        lines.append(f"export FORESHELL_HOME={shlex.quote(str(config.HOME))}")
    lines += [
        f"export FORESHELL_BIN={shlex.quote(str(wrapper_path()))}",
        f"[ -f {shlex.quote(str(script))} ] && . {shlex.quote(str(script))}",
        MARK_END,
    ]
    return "\n".join(lines) + "\n"


def strip_block(text: str) -> str:
    out, skipping = [], False
    for line in text.splitlines(keepends=True):
        if line.strip() == MARK_BEGIN:
            skipping = True
            continue
        if skipping:
            if line.strip() == MARK_END:
                skipping = False
            continue
        out.append(line)
    return "".join(out)


def add_to_rc(path: Path, block: str) -> None:
    text = path.read_text() if path.exists() else ""
    if MARK_BEGIN in text:
        new = strip_block(text)
    else:
        new = text
        if text:
            backup = path.with_name(path.name + ".foreshell-backup")
            if not backup.exists():
                backup.write_text(text)
    if new and not new.endswith("\n"):
        new += "\n"
    path.write_text(new + ("\n" if new else "") + block)


def detect_shells(arg: Optional[str]) -> List[str]:
    if arg == "all":
        return ["zsh", "bash"]
    if arg:
        return [arg]
    sh = os.path.basename(os.environ.get("SHELL", "zsh"))
    return [sh] if sh in ("zsh", "bash") else []


def cmd_install(a: argparse.Namespace) -> int:
    global _silent
    from .daemon import install_shell_scripts
    from .store import Store

    shells = detect_shells(a.shell)
    if not shells:
        say(f"\n  {c('31', '✗')}  foreshell works in zsh and bash, and your shell is {os.path.basename(os.environ['SHELL'])}")
        say(f"     to set it up in zsh anyway:  {c('1', 'foreshell install --shell zsh')}\n")
        return 1
    if not a.yes and sys.stdin.isatty():
        files = ", ".join(_tilde(rc) for sh in shells for rc in rc_files(sh))
        if not confirm(f"\n  Set up foreshell in {files}?", False):
            return 1
    if _tty:
        print(c("2", "\n  Learning from your history..."), end="", flush=True)
    _silent = True
    try:
        config.ensure_home()
        write_wrapper()
        install_shell_scripts()
        for sh in shells:
            for rc in rc_files(sh):
                add_to_rc(rc, rc_block(sh))
        store = Store(config.DB)
        if not a.no_import and (store.count("import") == 0 or a.reimport):
            cmd_import(argparse.Namespace(file=None, quiet=True))
        if not a.no_train:
            cmd_train(argparse.Namespace(llm=False, epochs=2, iters=None, quiet=True))
        stop(quiet=True)
        start(quiet=True)
    finally:
        _silent = False
        if _tty:
            print("\r\033[K\033[A", end="", flush=True)
    return cmd_check(argparse.Namespace(shell=shells[0]))


def _tilde(path: Any) -> str:
    return str(path).replace(os.path.expanduser("~"), "~", 1)


def cmd_check(a: argparse.Namespace) -> int:
    """What's set up on this machine, what isn't, and the exact next step for each."""
    from . import check

    shells = [a.shell] if getattr(a, "shell", None) else detect_shells(None)
    shell = shells[0] if shells else None
    rows = check.run(shell, os.path.basename(os.environ.get("SHELL", "")))
    bad = any(row.level == "bad" for row in rows)
    marks = {"ok": c("32", "✓"), "off": c("33", "○"), "bad": c("31", "✗")}
    say()
    say("  " + (c("1", "foreshell needs one more thing") if bad else c("1", "foreshell is ready")))
    say()
    for row in rows:
        say(f"  {marks[row.level]}  {row.name:<10}{row.text}")
        for text, cmd in row.steps:
            say(" " * 15 + c("2", text) + ("  " if text and cmd else "") + c("1", cmd))
    say()
    if bad:
        return 1
    for line in check.lesson(shell or "zsh", c):
        say("  " + line)
    say()
    if not os.environ.get("FORESHELL_BIN"):
        say("  " + c("1", "Open a new tab to start"))
    say("  " + c("2", "Settings, stats and connections  ") + f"{check.me()} ui")
    say()
    return 0


def cmd_uninstall(a: argparse.Namespace) -> int:
    stop(quiet=True)
    for sh in ("zsh", "bash"):
        for rc in rc_files(sh):
            if rc.exists() and MARK_BEGIN in rc.read_text():
                rc.write_text(strip_block(rc.read_text()).rstrip("\n") + "\n")
                step(f"removed hook from {rc}")
    if a.purge:
        shutil.rmtree(config.HOME, ignore_errors=True)
        step(f"deleted {config.HOME} (history, weights, adapters)")
    else:
        say(f"Your data is still in {config.HOME} (use --purge to delete it).")
    say("To remove the program too:  pipx uninstall foreshell   (or: uv tool uninstall foreshell)")
    return 0


# ------------------------------------------------------------------ data & training
def cmd_import(a: argparse.Namespace) -> int:
    from .store import Store, default_history_files, history_to_events, read_bash_history, read_zsh_history

    store = Store(config.DB)
    files = [("bash" if "bash" in a.file else "zsh", Path(a.file))] if a.file else default_history_files()
    if not files:
        say("no shell history found")
        return 0
    store.delete_source("import")
    total = 0
    before = store.first_live_ts()
    if before is None and not a.file:  # the whole history is read again below
        store.delete_source("file")
        store.mark(time.time())
    for kind, path in files:
        entries = read_zsh_history(path) if kind == "zsh" else read_bash_history(path)
        evs = history_to_events(entries, before=before, fallback_end=path.stat().st_mtime, tag="import")
        total += store.add_many(evs)
        step(f"imported {len(evs)} commands from {path} " + c("2", f"({len(entries) - len(evs)} skipped: "
             "secrets, multi-line, private)"))
    return 0


def cmd_train(a: argparse.Namespace) -> int:
    from .store import Store
    from .train import build_llm_dataset, run_lora, train_ranker

    store = Store(config.DB)
    events = store.all()
    if not events:
        say("nothing to learn from yet")
        return 0
    step(f"training ranker on {len(events)} commands (online replay)")
    t0 = time.time()
    model = train_ranker(events, config.WEIGHTS, epochs=a.epochs, verbose=False)
    say(c("2", f"  {model.updates} updates in {time.time() - t0:.1f}s → {config.WEIGHTS}"))
    if a.llm:
        from . import llm as llm_mod

        if not llm_mod.available():
            say(c("31", "mlx-lm is not installed. ") + "Install the LLM extra first:  pipx inject foreshell mlx-lm"
                "   (or: pip install 'foreshell[llm]')")
            return 1
        from .providers import MLX_MODEL

        cfg = config.load()
        base = (cfg["llm"]["model"] if cfg["llm"]["provider"] == "mlx" else None) or MLX_MODEL
        n = build_llm_dataset(events, config.LLM_DATA_DIR, ctx_len=cfg["llm"]["context_commands"])
        step(f"LoRA post-training {base} on your history: {n}")
        iters = a.iters or min(1000, max(200, n["train"] // 8))
        rc = run_lora(base, config.LLM_DATA_DIR, config.ADAPTER_DIR, iters=iters)
        if rc != 0:
            say(c("31", "LoRA training failed"))
            return rc
        config.set_path(cfg, "llm.adapter", str(config.ADAPTER_DIR))
        cfg["llm"].update(enabled=True, provider="mlx", model=base)
        config.save(cfg)
        step(f"adapter saved to {config.ADAPTER_DIR}; LLM enabled")
    if daemon_pid():
        stop(quiet=True)
        start(quiet=True)
        step("daemon restarted with new weights")
    return 0


def cmd_eval(a: argparse.Namespace) -> int:
    from .store import Store
    from .train import evaluate

    events = Store(config.DB).all()
    if len(events) < 50:
        say("need at least 50 commands of history to evaluate")
        return 1
    cfg = config.load()
    step(f"replaying {len(events)} commands; scoring the newest {int(a.holdout * 100)}% as unseen")
    res = evaluate(events, holdout=a.holdout, keystrokes=True, min_conf_next=cfg["min_confidence_next"])
    for k, v in res.items():
        say(f"  {k:<52} {v}")
    if a.llm:
        _eval_llm(events, a.llm, cfg)
    return 0


def _eval_llm(events, n: int, cfg: Dict[str, Any]) -> None:
    from . import llm as llm_mod
    from .providers import MLX_MODEL
    from .store import is_usable

    if not llm_mod.available():
        say("mlx-lm not installed; skipping LLM eval")
        return
    sessions: Dict[str, list] = {}
    samples = []
    for ev in events:
        h = sessions.setdefault(ev.session or "?", [])
        if is_usable(ev.cmd) and h:
            samples.append((list(h[-cfg["llm"]["context_commands"]:]), ev))
        if is_usable(ev.cmd):
            h.append(ev)
    samples = samples[-n:]  # newest = held out from LoRA training (chronological split)
    variants = [("base", None)]
    if cfg["llm"].get("adapter") and Path(cfg["llm"]["adapter"], "adapters.safetensors").exists():
        variants.append(("lora", cfg["llm"]["adapter"]))
    for name, adapter in variants:
        m = llm_mod.LLM((cfg["llm"]["model"] if cfg["llm"]["provider"] == "mlx" else None) or MLX_MODEL, adapter)
        ok0 = ok3 = 0
        t0 = time.time()
        for hist, ev in samples:
            p, _ = m.predict(hist, ev.cwd, None, "")
            ok0 += p == ev.cmd
            p, _ = m.predict(hist, ev.cwd, None, ev.cmd[:3])
            ok3 += p == ev.cmd
        dt = (time.time() - t0) / (2 * len(samples)) * 1000
        say(f"  LLM[{name}] next-command exact {100 * ok0 / len(samples):.1f}%   after 3 chars "
            f"{100 * ok3 / len(samples):.1f}%   ({dt:.0f} ms/prediction, n={len(samples)})")


def cmd_predict(a: argparse.Namespace) -> int:
    q = {"buffer": a.buffer or "", "cwd": a.cwd or os.getcwd(), "k": a.k, "history": a.after or []}
    r = request("Q" + US + json.dumps(q)) if daemon_pid() else None
    if r is None:
        from .daemon import Engine

        res = Engine(config.load(), llm=False).query(q)
    else:
        res = json.loads(r)
    if res["history"]:
        say(c("2", "after: " + "  ⏎  ".join(res["history"][-3:])))
    say(c("2", f"confidence {res['confidence']:.2f}" + ("" if res["shown"] else " (not offered)")))
    for i, cand in enumerate(res["candidates"]):
        why = ", ".join(f"{f} {x:+.2f}" for f, x in cand["why"])
        say(f"{i + 1}. {c('1', cand['cmd'])}  " + c("2", f"[{cand['source']}] {why}"))
    return 0


def _bar(v: float, top: float, width: int = 24) -> str:
    return "█" * max(1 if v else 0, round(width * v / top)) if top else ""


def _table(title: str, rows: List[Any], fmt) -> None:
    if rows:
        say("\n" + c("1", title))
        for row in rows:
            say("  " + fmt(row))


def cmd_stats(a: argparse.Namespace) -> int:
    from . import stats
    from .store import Store

    store = Store(config.DB)
    d = stats.compute(store.all(), store.usage(), days=a.days, top=a.n)
    if a.json:
        say(json.dumps(d, indent=2))
        return 0
    h = d["help"]
    say(c("1", "Is foreshell helping?"))
    if h["commands"]:
        say(f"  typing saved      {c('1;32', str(h['saved_pct']) + '%')}  ({h['chars_saved']:,} of {h['chars_total']:,} characters)")
        say(f"  suggestions used  {h['accepted_pct']}% of commands  ({h['accepted']:,} of {h['commands']:,})")
        say(f"  next command      offered {h['offered']:,} times, right {h['offered_right_pct']}%")
        if h["by_source"]:
            say("  came from         " + ", ".join(f"{k} {n}" for k, n in h["by_source"]))
        say(c("2", f"  measured since {h['since']}"))
    else:
        say(c("2", "  Nothing measured yet. Use a new terminal tab for a while, then look again."))
    say("\n" + c("1", "Your shell"))
    say(f"  {d['commands']:,} commands{' since ' + d['since'] if d['since'] else ''}, {d['unique']:,} different")
    say(f"  {d['today']} today, {d['week']} in the last 7 days ({d['week_before']} the week before), {d['streak']}-day streak")
    peak = max(d["by_hour"]) if d["by_hour"] else 0
    if peak:
        hr = d["by_hour"].index(peak)
        say(f"  busiest hour {hr:02d}:00-{(hr + 1) % 24:02d}:00")
    top = max((k for _, k in d["top_commands"]), default=0)
    _table("Most used", d["top_commands"], lambda r: f"{r[1]:>5}  {c('34', f'{_bar(r[1], top):<24}')}  {r[0][:70]}")
    _table("Worth an alias (characters typed so far)", d["alias_ideas"][:5], lambda r: f"{r[2]:>6,}  {r[1]}×  {r[0][:80]}")
    _table("Fails most", d["failing"][:5], lambda r: f"{r[1]:>5} of {r[2]:<5} {r[0][:80]}")
    _table("Most time spent waiting", d["slow"][:5], lambda r: f"{r[1] // 60:>4}m {r[1] % 60:02d}s  {r[0][:80]}")
    say("\n" + c("2", "Charts and connections: foreshell ui"))
    return 0


# --------------------------------------------------------------------- connections
def _score(n: int) -> str:
    return f"{n:>3} {'█' * round(n / 10):<10}"


def cmd_connections(a: argparse.Namespace) -> int:
    from . import board, stats
    from .links import LinkError, Links, learned
    from .store import Store

    mine = Links(config.LINKS)
    try:
        if a.action == "add":
            if len(a.args) != 2:
                raise LinkError("Usage: foreshell connections add 'mkdir {a}' 'cd {a}' --score 90")
            x = mine.put(a.args[0], a.args[1], 90 if a.score is None else a.score)
            step(f"saved {x.id}:  {x.when}  →  {x.then}  (score {x.score})")
        elif a.action in ("set", "remove"):
            if len(a.args) != 1 or not a.args[0].isdigit():
                raise LinkError(f"Usage: foreshell connections {a.action} ID")
            if a.action == "remove":
                x = mine.remove(int(a.args[0]))
                step(f"removed {x.id}:  {x.when}  →  {x.then}")
            else:
                x = mine.get(int(a.args[0]))
                x = mine.put(a.when or x.when, a.then or x.then, x.score if a.score is None else a.score, x.id)
                step(f"saved {x.id}:  {x.when}  →  {x.then}  (score {x.score})")
        elif a.action == "hide":
            if len(a.args) != 2:
                raise LinkError("Usage: foreshell connections hide 'git add ...' 'git push'")
            x = mine.put(a.args[0], a.args[1], 0)
            step(f"never suggesting after  {x.when}  :  {x.then}")
        else:
            if mine.error:
                say(c("31", mine.error))
            start(quiet=True)
            rows = learned(stats.transitions(Store(config.DB).all()))
            groups = board.build(rows, mine.items, config.load()["suggestions"]["starters"], _finals)
            for g in groups[: a.n]:
                say(f"\n{c('2', 'after')}  {c('1', g['when'])}")
                for o in g["options"][:6]:
                    mark = c("32", "›") if o["offered"] else " "
                    tag = f"yours, id {o['id']}" if o["kind"] == "yours" else o["kind"]
                    bar = f"{'█' * round(o['score'] / 10):<10}"
                    say(f"  {mark} {o['score']:>3} {c('32' if o['offered'] else '34', bar)}  {o['then']}  " + c("2", tag))
            say("\n" + c("2", "› is what gets offered. Change scores in the browser:  ") + "foreshell ui")
    except LinkError as e:
        say(c("31", "✗ ") + str(e))
        return 1
    return 0


def _finals(commands: List[str]) -> Optional[List[Dict[str, Any]]]:
    r = request("Q" + US + json.dumps({"after": commands}), timeout=10)
    return json.loads(r).get("after") if r else None


def cmd_settings(a: argparse.Namespace) -> int:
    from . import settings
    from .links import LinkError

    cfg = config.load()
    if a.name is None:
        group = ""
        for x in settings.SETTINGS:
            if x.group != group:
                group = x.group
                say("\n" + c("1", group))
            say(f"  {x.name:<12}{c('36', settings.show(x, settings.get(cfg, x))):<18}  {x.label}")
        say("\n" + c("2", "Change one:  ") + "foreshell settings list always" + c("2", "     In the browser:  ") + "foreshell ui\n")
        return 0
    try:
        if a.value is None:
            x = settings.BY_NAME.get(a.name)
            if x is None:
                raise LinkError(f"There is no setting called {a.name}.")
            say(settings.show(x, settings.get(cfg, x)))
            return 0
        x = settings.put(cfg, a.name, a.value)
    except LinkError as e:
        say(c("31", "✗ ") + str(e))
        return 1
    config.save(cfg)
    if daemon_pid():
        stop(quiet=True)
        start(quiet=True)
    step(f"{x.name} is {settings.show(x, settings.get(cfg, x))}")
    return 0


def cmd_ui(a: argparse.Namespace) -> int:
    from . import ui

    start(quiet=True)

    def query(q: Dict[str, Any]) -> Optional[Dict[str, Any]]:
        r = request("Q" + US + json.dumps(q))
        return json.loads(r) if r else None

    return ui.run(ui.App(query, lambda: (stop(True), start(True)), _finals), a.port, not a.no_open, say)


def cmd_status(a: argparse.Namespace) -> int:
    from . import providers
    from .store import Store

    pid = daemon_pid()
    cfg = config.load()
    store = Store(config.DB)
    say(f"daemon     {c('32', f'running (pid {pid})') if pid else c('31', 'stopped')}")
    say(f"data       {config.HOME}")
    say(f"history    {store.count('import')} imported + {store.count('live')} recorded live")
    say(f"weights    {'trained' if config.WEIGHTS.exists() else 'priors only'}")
    say(f"ai model   {providers.status(cfg['llm'])}")
    from .links import Links

    mine = Links(config.LINKS)
    say(f"connections {len(mine.items)} of yours" + (f"  ({mine.error})" if mine.error else ""))
    hooks = [str(rc) for sh in ("zsh", "bash") for rc in rc_files(sh) if rc.exists() and MARK_BEGIN in rc.read_text()]
    say(f"hooks      {', '.join(hooks) or 'none (run foreshell install)'}")
    return 0


def _llm_try(cfg: Dict[str, Any]) -> bool:
    """Ask the configured model one question and show the answer."""
    from . import providers

    try:
        step(f"trying {providers.describe(cfg['llm'])}")
        out, took = providers.try_out(cfg["llm"])
        say(c("2", f"  'tar ' → {out!r} in {took * 1000:.0f} ms"))
        if out is None:
            say(c("33", "  It answered, but not with a command that continues 'tar '. It may not suit this."))
        return True
    except Exception as e:
        say(c("31", "✗ ") + (str(e) or repr(e)))
        return False


def cmd_llm(a: argparse.Namespace) -> int:
    from . import providers

    cfg = config.load()
    lc = cfg["llm"]
    if a.action == "status":
        say(providers.status(lc))
        say(json.dumps(lc, indent=2))
        return 0
    if a.action == "test":
        return 0 if _llm_try(cfg) else 1
    if a.action == "disable":
        lc["enabled"] = False
    elif a.action == "enable":
        lc["enabled"] = True
        if a.model:
            lc["model"] = a.model
        if not _llm_try(cfg):
            return 1
    else:
        try:
            if len(a.args) > 2:
                raise providers.ProviderError("too many words. Put the program in quotes.")
            cfg["llm"] = lc = providers.choose(lc, *(a.args or [None]), model=a.model, key_env=a.key_env)
        except providers.ProviderError as e:
            say(c("31", "✗ ") + str(e))
            return 1
        if providers.is_remote(lc):
            say(c("33", "! ") + f"{lc['url']} is not on this computer. It will receive the commands you run, "
                "folder names and git file names as you type.")
            if not a.allow_remote and not (sys.stdin.isatty() and input("Send them there? [y/N] ").strip().lower() in ("y", "yes")):
                say("Nothing changed. (Without a prompt: --allow-remote)")
                return 1
        if not _llm_try(cfg):
            say("Nothing changed.")
            return 1
    config.save(cfg)
    if daemon_pid():
        stop(quiet=True)
        start(quiet=True)
    step("AI model " + ("off" if a.action == "disable" else f"on: {providers.describe(lc)}"))
    return 0


def cmd_forget(a: argparse.Namespace) -> int:
    from .store import Store

    store = Store(config.DB)
    n = store.forget(a.pattern)
    store.mark(time.time())  # don't pick them up again from the shell's history file
    step(f"deleted {n} commands containing {a.pattern!r}")
    from .links import Links

    for x in Links(config.LINKS).items:
        if a.pattern in x.when or a.pattern in x.then:
            say(f"  still in your connection {x.id}:  {x.when}  →  {x.then}   (foreshell connections remove {x.id})")
    say(c("2", "  Your shell's own history file is separate and wasn't changed."))
    if daemon_pid():
        stop(quiet=True)
        start(quiet=True)
    return 0


def cmd_config(a: argparse.Namespace) -> int:
    cfg = config.load()
    if a.key is None:
        say(json.dumps(cfg, indent=2))
        return 0
    if a.value is None:
        node: Any = cfg
        for k in a.key.split("."):
            node = node[k]
        say(json.dumps(node))
        return 0
    try:
        val = json.loads(a.value)
    except ValueError:
        val = a.value
    config.set_path(cfg, a.key, val)
    config.save(cfg)
    if daemon_pid():
        stop(quiet=True)
        start(quiet=True)
    return 0


def cmd_init(a: argparse.Namespace) -> int:
    from importlib import resources

    sys.stdout.write(f"export FORESHELL_BIN={shlex.quote(str(write_wrapper()))}\n")
    sys.stdout.write(resources.files("foreshell").joinpath("shell", f"foreshell.{a.shell}").read_text())
    return 0


def main(argv: Optional[List[str]] = None) -> int:
    p = argparse.ArgumentParser(prog="foreshell", description="AI next-command prediction for zsh and bash.")
    p.add_argument("--version", action="version", version=__version__)
    sub = p.add_subparsers(dest="cmd")

    s = sub.add_parser("install", help="hook into your shell, learn from your history, start the daemon")
    s.add_argument("--shell", choices=["zsh", "bash", "all"])
    s.add_argument("-y", "--yes", action="store_true")
    s.add_argument("--no-import", action="store_true")
    s.add_argument("--reimport", action="store_true")
    s.add_argument("--no-train", action="store_true")
    s.set_defaults(fn=cmd_install)

    s = sub.add_parser("uninstall", help="remove shell hooks (and with --purge, all data)")
    s.add_argument("--purge", action="store_true")
    s.set_defaults(fn=cmd_uninstall)

    for name, fn, h in (("start", lambda a: 0 if start(a.quiet) else 1, "start the daemon"),
                        ("stop", lambda a: stop(a.quiet) or 0, "stop the daemon"),
                        ("restart", lambda a: (stop(True), 0 if start(a.quiet) else 1)[1], "restart the daemon")):
        s = sub.add_parser(name, help=h)
        s.add_argument("-q", "--quiet", action="store_true")
        s.set_defaults(fn=fn)

    s = sub.add_parser("daemon", help="run the daemon in the foreground")
    s.set_defaults(fn=lambda a: __import__("foreshell.daemon", fromlist=["serve"]).serve())

    s = sub.add_parser("check", help="check your shell, the AI model and the rest, with what to do about each")
    s.add_argument("--shell", choices=["zsh", "bash"])
    s.set_defaults(fn=cmd_check)

    s = sub.add_parser("status", help="show daemon, data and hook status")
    s.set_defaults(fn=cmd_status)

    s = sub.add_parser("import", help="(re)import ~/.zsh_history / ~/.bash_history")
    s.add_argument("--file")
    s.set_defaults(fn=cmd_import, quiet=False)

    s = sub.add_parser("train", help="retrain the ranker; --llm also LoRA-post-trains the local LLM on you")
    s.add_argument("--llm", action="store_true")
    s.add_argument("--epochs", type=int, default=2)
    s.add_argument("--iters", type=int)
    s.set_defaults(fn=cmd_train, quiet=False)

    s = sub.add_parser("eval", help="measure accuracy on your own recent history")
    s.add_argument("--holdout", type=float, default=0.2)
    s.add_argument("--llm", type=int, metavar="N", default=0, help="also evaluate the LLM on the newest N commands")
    s.set_defaults(fn=cmd_eval)

    s = sub.add_parser("predict", help="show what foreshell would suggest (and why)")
    s.add_argument("buffer", nargs="?", default="")
    s.add_argument("--after", nargs="*", help="pretend these commands just ran")
    s.add_argument("--cwd")
    s.add_argument("-k", type=int, default=5)
    s.set_defaults(fn=cmd_predict)

    s = sub.add_parser("stats", help="what foreshell has learned about you")
    s.add_argument("-n", type=int, default=10)
    s.add_argument("--days", type=int, default=30)
    s.add_argument("--json", action="store_true")
    s.set_defaults(fn=cmd_stats)

    s = sub.add_parser("ui", help="stats and connections in your browser (this computer only)")
    s.add_argument("--port", type=int, default=0)
    s.add_argument("--no-open", action="store_true")
    s.set_defaults(fn=cmd_ui)

    s = sub.add_parser("settings", help="see and change settings")
    s.add_argument("name", nargs="?")
    s.add_argument("value", nargs="?")
    s.set_defaults(fn=cmd_settings)

    s = sub.add_parser("connections", aliases=["conn"], help="see, add and change 'after X, suggest Y'")
    s.add_argument("action", nargs="?", default="list", choices=["list", "add", "set", "hide", "remove"])
    s.add_argument("args", nargs="*")
    s.add_argument("--score", type=int, help="0 (never suggest) to 100 (always first)")
    s.add_argument("--when")
    s.add_argument("--then")
    s.add_argument("-n", type=int, default=25)
    s.set_defaults(fn=cmd_connections)

    s = sub.add_parser("llm", help="choose the AI model: Apple's, Ollama, any server or program")
    s.add_argument("action", choices=["status", "use", "test", "enable", "disable"])
    s.add_argument("args", nargs="*")
    s.add_argument("--model")
    s.add_argument("--key-env", metavar="VAR", help="environment variable that holds the server's API key")
    s.add_argument("--allow-remote", action="store_true", help="allow a server that isn't on this computer")
    s.set_defaults(fn=cmd_llm)

    s = sub.add_parser("forget", help="delete every recorded command containing PATTERN")
    s.add_argument("pattern")
    s.set_defaults(fn=cmd_forget)

    s = sub.add_parser("config", help="get/set settings, e.g. foreshell config min_confidence_next 0.3")
    s.add_argument("key", nargs="?")
    s.add_argument("value", nargs="?")
    s.set_defaults(fn=cmd_config)

    s = sub.add_parser("init", help="print the shell plugin (for eval-style setups)")
    s.add_argument("shell", choices=["zsh", "bash"])
    s.set_defaults(fn=cmd_init)

    signal.signal(signal.SIGPIPE, signal.SIG_DFL)  # `foreshell stats | head` shouldn't traceback
    a = p.parse_args(argv)
    if not getattr(a, "fn", None):
        p.print_help()
        return 0
    return int(a.fn(a) or 0)


if __name__ == "__main__":
    sys.exit(main())
