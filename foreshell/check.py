"""``foreshell check``: what works on this machine, and what to run for what doesn't.

Also the last step of ``foreshell install``. Every problem comes with its next step.
"""
from __future__ import annotations

import os
import re
import shutil
import subprocess
import time
from dataclasses import dataclass, field
from typing import Callable, List, Optional, Tuple

from . import config, providers


@dataclass
class Row:
    name: str
    level: str  # ok | off (optional, works without) | bad
    text: str
    steps: List[Tuple[str, str]] = field(default_factory=list)


def me() -> str:
    """How to call foreshell in this terminal, even when it isn't on PATH."""
    return "foreshell" if shutil.which("foreshell") else str(config.HOME / "bin" / "foreshell")


def shell_version(shell: str) -> Tuple[int, ...]:
    sh = os.environ.get("SHELL", "")
    exe = sh if os.path.basename(sh) == shell else shutil.which(shell) or shell
    try:
        out = subprocess.run([exe, "--version"], capture_output=True, text=True, timeout=5).stdout
    except (OSError, subprocess.SubprocessError):
        return ()
    m = re.search(r"(\d+)\.(\d+)", out)
    return (int(m.group(1)), int(m.group(2))) if m else ()


Step = Tuple[str, str]  # what to do, the command to run


def check_shell(shell: Optional[str], actual: str) -> Row:
    from .cli import MARK_BEGIN, rc_files

    if shell is None:
        return Row("shell", "bad", f"foreshell works in zsh and bash, not {actual or 'this shell'}",
                   [("to use it in zsh", f"{me()} install --shell zsh")])
    v = shell_version(shell)
    if not v:
        return Row(shell, "bad", "not installed here")
    name = ".".join(map(str, v))
    if shell == "zsh" and v < (5, 3):
        return Row(shell, "bad", f"version {name} is too old, foreshell needs 5.3")
    if shell == "bash" and not shutil.which("nc"):
        return Row(shell, "bad", "the nc command is missing", [("install it, for example", "sudo apt install netcat-openbsd")])
    hooked = [rc for rc in rc_files(shell) if rc.exists() and MARK_BEGIN in rc.read_text()]
    if not hooked:
        return Row(shell, "bad", "not set up yet", [("run", f"{me()} install --shell {shell}")])
    replaces = shell == "zsh" and not os.environ.get("FORESHELL_KEEP_AUTOSUGGEST") and \
        any("zsh-autosuggestions" in rc.read_text() for rc in hooked)
    return Row(shell, "ok", "ready, replaces zsh-autosuggestions" if replaces else "ready")


def lesson(shell: str, c: Callable[[str, str], str]) -> List[str]:
    """How to use it, shown rather than explained."""
    if shell == "zsh":
        return [f"$ git st{c('2', 'atus')}", "", f"{c('1', '→')}   accept", f"{c('1', '↓')}   more options", f"{c('1', 'esc')} close options"]
    if shell_version("bash") < (4, 0):
        return [c("2", "↳ git status   Ctrl-]"), "$", "", f"{c('1', 'Ctrl-]')}   accept"]
    return [c("2", "↳ git status   →"), "$", "", f"{c('1', '→')}         accept", f"{c('1', '→ again')}   more options"]


def alternatives() -> List[Step]:
    """Other models this machine could run, the easiest first."""
    use = f"{me()} llm use ollama"
    if shutil.which("ollama"):
        try:
            names = providers.Server(providers.OLLAMA_URL, "-", timeout=2).models()
        except providers.ProviderError:
            return [("start Ollama, then run", use)]
        if names:
            return [("use your Ollama instead", f"{use} {names[0]}")]
        return [("use your Ollama instead", f"ollama pull qwen2.5-coder:1.5b && {use}")]
    return [("use Ollama instead", "https://ollama.com"), ("then run", f"ollama pull qwen2.5-coder:1.5b && {use}")]


APPLE = {  # state: (what's wrong, what to do)
    "off": ("Apple Intelligence is off", [("turn it on in System Settings > Apple Intelligence & Siri", "")]),
    "downloading": ("macOS is still downloading it", [("leave this Mac on Wi-Fi and power for a while", "")]),
    "no_tools": ("needs Apple's Command Line Tools", [("run", "xcode-select --install")]),
    "build_failed": ("needs newer Command Line Tools", [("update them in System Settings > General > Software Update", "")]),
    "unknown": ("macOS says it isn't available", [("restarting the Mac often helps", "")]),
    "old_macos": ("Apple's model needs macOS 26", None),
    "unsupported": ("this Mac can't run Apple's model", None),
    "intel": ("Apple's model needs Apple silicon", None),
    "not_mac": ("Apple's model only runs on a Mac", None),
}


def check_ai() -> Row:
    from .cli import daemon_pid, request, start, stop

    lc = config.load()["llm"]
    if not lc["enabled"]:
        return Row("AI", "off", "off, the rest works without it", [("turn it on", f"{me()} llm enable")])
    if lc["provider"] == "apple":
        state = providers.Apple.state()
        if state != "ready":
            why, steps = APPLE[state]
            return Row("AI", "off", f"off, {why}", alternatives() if steps is None else steps + [("then run", f"{me()} check")])
    try:
        providers.try_out(lc)
    except Exception as e:
        return Row("AI", "off", f"off, {(str(e) or repr(e)).rstrip('.')}", [("try again", f"{me()} llm test")])
    # It works now. If the daemon gave up on it earlier, have it try again.
    asks = 'Q\x1f{"k": 0}'
    if daemon_pid() and '"ai": false' in (request(asks) or ""):
        time.sleep(1)  # it may only just have started
        if '"ai": false' in (request(asks) or ""):
            stop(quiet=True)
            start(quiet=True)
    if lc["provider"] == "apple":
        return Row("AI", "ok", "Apple's model, on this Mac")
    return Row("AI", "ok", providers.describe(lc) + (", not on this computer" if providers.is_remote(lc) else ""))


def run(shell: Optional[str], actual: str) -> List[Row]:
    from .cli import daemon_pid, start
    from .store import Store

    rows = [check_shell(shell, actual)]
    if daemon_pid() or start(quiet=True):
        n = Store(config.DB).count()
        rows.append(Row("history", "ok", f"learned from {n:,} commands" if n else "starting fresh, learns as you go"))
    else:
        rows.append(Row("daemon", "bad", "didn't start", [("see why", f"cat {config.LOG}")]))
    return rows + [check_ai()]
