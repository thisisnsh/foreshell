"""Language models foreshell can ask when its own ranking is unsure.

Every provider has ``predict(history, cwd, git, buffer, max_tokens)`` returning
``(full command line or None, mean log-prob or None)``:

* ``apple``    Apple's on-device model, through the public FoundationModels framework (macOS 26+)
* ``server``   anything that speaks Chat Completions: Ollama, LM Studio, llama.cpp, vLLM, ...
* ``command``  any program that reads a prompt on stdin and prints a command line
* ``mlx``      a small code model run in-process (``llm.py``), which can be post-trained
"""
from __future__ import annotations

import hashlib
import http.client
import json
import os
import re
import select
import signal
import subprocess
import sys
import tempfile
import time
from importlib import resources
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple
from urllib.parse import urlsplit

from . import config
from .llm import build_context
from .store import Event

MLX_MODEL = "mlx-community/Qwen2.5-Coder-0.5B-4bit"
OLLAMA_URL = "http://localhost:11434/v1"
SYSTEM = (
    "You predict the next shell command. You are given a terminal session. Reply with exactly one "
    "complete command line and nothing else: no explanation, no markdown, no $ sign. "
    "Prefer the short, common form of a command, with few options."
)


class ProviderError(RuntimeError):
    """The model can't be used; the message says what to do about it."""


def ask_text(history: Sequence[Event], cwd: Optional[str], git: Optional[str], buffer: str, screen: str = "") -> str:
    text = build_context(history, cwd, git)
    if screen:
        text += f"\nThe end of the terminal screen:\n{screen}\n"
    if buffer:
        return text + f"\nThe user has typed: {buffer}\nReply with the full command, starting with exactly: {buffer}"
    return text + "\nWhat command does the user run next?"


def clean(text: str, buffer: str) -> Optional[str]:
    """The command line in a model's reply, if it continues what was typed."""
    text = re.sub(r"<think>.*?</think>", "", text or "", flags=re.S)
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith(("```", "#")):
            continue
        line = re.sub(r"^\$ ", "", line)
        if len(line) > 1 and line[0] == line[-1] == "`":
            line = line[1:-1].strip()
        if line.startswith(buffer) and line.rstrip() != buffer.rstrip():
            return line
        return None
    return None


def is_local(url: str) -> bool:
    return (urlsplit(url).hostname or "") in ("localhost", "127.0.0.1", "::1")


class Server:
    """A Chat Completions endpoint."""

    def __init__(self, url: str, model: Optional[str], key_env: Optional[str] = None, timeout: float = 8):
        parts = urlsplit(url if "://" in url else "http://" + url)
        if parts.scheme not in ("http", "https") or not parts.hostname:
            raise ProviderError(f"{url} is not an http(s) address.")
        self.parts, self.key_env, self.timeout = parts, key_env, timeout
        self.base = parts.path.rstrip("/")
        self.model = model or self._first_model()

    def _connect(self) -> http.client.HTTPConnection:
        cls = http.client.HTTPSConnection if self.parts.scheme == "https" else http.client.HTTPConnection
        return cls(self.parts.hostname, self.parts.port, timeout=self.timeout)

    def _call(self, method: str, path: str, body: Any = None) -> Any:
        headers = {"Content-Type": "application/json"}
        if self.key_env:
            key = os.environ.get(self.key_env)
            if not key:
                raise ProviderError(f"${self.key_env} is not set where the daemon was started.")
            headers["Authorization"] = f"Bearer {key}"
        conn = self._connect()
        try:
            conn.request(method, self.base + path, None if body is None else json.dumps(body), headers)
            r = conn.getresponse()
            raw = r.read(1_000_000)
            if r.status != 200:
                raise ProviderError(f"the model server answered {r.status}: {raw[:200].decode('utf-8', 'replace')}")
            return json.loads(raw)
        except (OSError, http.client.HTTPException) as e:
            raise ProviderError(f"can't reach the model server: {e}") from None
        except ValueError:
            raise ProviderError("the model server didn't answer with JSON.") from None
        finally:
            conn.close()

    def models(self) -> List[str]:
        data = self._call("GET", "/models")
        return [m["id"] for m in data.get("data") or [] if "id" in m]

    def _first_model(self) -> str:
        names = self.models()
        if not names:
            raise ProviderError("the model server has no models yet (for Ollama: ollama pull <model>).")
        return names[0]

    def predict(self, history: Sequence[Event], cwd: Optional[str], git: Optional[str], buffer: str,
                max_tokens: int = 48, screen: str = "") -> Tuple[Optional[str], Optional[float]]:
        data = self._call("POST", "/chat/completions", {
            "model": self.model, "stream": False, "temperature": 0, "max_tokens": max_tokens,
            "messages": [{"role": "system", "content": SYSTEM},
                         {"role": "user", "content": ask_text(history, cwd, git, buffer, screen)}],
        })
        try:
            return clean(data["choices"][0]["message"]["content"], buffer), None
        except (KeyError, IndexError, TypeError):
            raise ProviderError("the model server's answer had no message in it.") from None

    def close(self) -> None:
        pass


class Apple:
    """Apple's on-device model, through the public FoundationModels framework (macOS 26+).

    The framework is Swift-only, so a small helper (``apple/helper.swift``) is compiled on this
    Mac once and then kept running while the daemon runs. We don't use the ``fm`` tool that ships
    with macOS 27: its terms restrict programmatic use.
    """

    model = "apple"

    def __init__(self, timeout: float = 8):
        self.timeout, self.proc = timeout, None
        state = self.state()
        if state != "ready":
            raise ProviderError(APPLE_STATES[state])
        self.exe = self.build()

    # -- can it run here? --------------------------------------------------
    @classmethod
    def state(cls) -> str:
        """A key of APPLE_STATES. Builds the helper if needed, since only it can ask macOS."""
        if sys.platform != "darwin":
            return "not_mac"
        if _out(["/usr/sbin/sysctl", "-n", "hw.optional.arm64"]) != "1":
            return "intel"
        # sw_vers, because Python can report a compatibility version instead of the real one
        if int((_out(["/usr/bin/sw_vers", "-productVersion"]) or "0").split(".")[0]) < 26:
            return "old_macos"
        try:
            return _out([str(cls.build()), "--check"]) or "unknown"
        except ProviderError as e:
            return str(e)

    @staticmethod
    def build() -> Path:
        src = resources.files("foreshell").joinpath("apple", "helper.swift").read_bytes()
        exe = config.HOME / "bin" / f"foreshell-apple-{hashlib.sha256(src).hexdigest()[:12]}"
        if exe.exists():
            return exe
        # Ask xcode-select first: running swiftc without the tools pops up an install dialog.
        if not _out(["/usr/bin/xcode-select", "-p"]):
            raise ProviderError("no_tools")
        exe.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=exe.parent) as tmp:
            code, out = Path(tmp, "helper.swift"), Path(tmp, "helper")
            code.write_bytes(src)
            try:
                r = subprocess.run(
                    ["/usr/bin/swiftc", "-O", "-parse-as-library", "-suppress-warnings", "-target",
                     "arm64-apple-macos26.0", str(code), "-o", str(out)],
                    stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=180)
            except (OSError, subprocess.SubprocessError):
                raise ProviderError("build_failed") from None
            if r.returncode != 0:
                raise ProviderError("build_failed")
            out.replace(exe)
        for old in exe.parent.glob("foreshell-apple-*"):
            if old != exe:
                old.unlink()
        return exe

    # -- ask it --------------------------------------------------------------
    def predict(self, history: Sequence[Event], cwd: Optional[str], git: Optional[str], buffer: str,
                max_tokens: int = 48, screen: str = "") -> Tuple[Optional[str], Optional[float]]:
        if self.proc is None or self.proc.poll() is not None:
            self.proc = subprocess.Popen([str(self.exe)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                         stderr=subprocess.DEVNULL, start_new_session=True)
        q = {"system": SYSTEM, "prompt": ask_text(history, cwd, git, buffer, screen), "max_tokens": max_tokens}
        try:
            self.proc.stdin.write(json.dumps(q).encode() + b"\n")
            self.proc.stdin.flush()
            if not select.select([self.proc.stdout], [], [], self.timeout)[0]:
                raise ProviderError(f"Apple's model took longer than {self.timeout}s.")
            r = json.loads(self.proc.stdout.readline())
        except (OSError, ValueError):
            self.close()
            raise ProviderError("Apple's model helper stopped unexpectedly.") from None
        except ProviderError:
            self.close()  # a late answer must not be taken for the next question's
            raise
        return clean(r.get("text") or "", buffer), None  # an error is usually Apple declining to answer

    def close(self) -> None:
        if self.proc is not None:
            self.proc.kill()
            self.proc.communicate()
            self.proc = None


APPLE_STATES = {
    "ready": "Apple's on-device model is ready.",
    "off": "Apple Intelligence is turned off.",
    "downloading": "macOS is still downloading Apple's model.",
    "unsupported": "this Mac doesn't support Apple Intelligence.",
    "old_macos": "Apple's model needs macOS 26 or later.",
    "intel": "Apple's model needs a Mac with Apple silicon.",
    "not_mac": "Apple's model only runs on a Mac.",
    "no_tools": "Apple's Command Line Tools are needed to connect to Apple's model.",
    "build_failed": "foreshell couldn't build its helper for Apple's model.",
    "unknown": "macOS says Apple's model isn't available, without a reason.",
}


def _out(cmd: List[str]) -> str:
    try:
        r = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=15)
        return r.stdout.strip() if r.returncode == 0 else ""
    except (OSError, subprocess.SubprocessError):
        return ""


# An AI guess should never be one keypress away from losing something. foreshell still
# completes these from your own history, just not from a model's imagination.
_DESTRUCTIVE = re.compile(
    r"(^|[|;&(]\s*|\b(sudo|doas|xargs|exec|env|nohup|time)\s+([^|;&]*\s)?)"
    r"(\S*/)?(rm|rmdir|unlink|shred|srm|dd|mkfs\S*|fdisk|parted|wipefs|kill|killall|pkill|shutdown|reboot|halt|truncate)\b"
    r"|\bfind\b.*\s-(delete|exec)\b"
    r"|\bgit\s+(-\S+\s+(\S+\s+)?)?(push\b.*\s(-f|--force\S*|--delete|--mirror)\b|reset\b.*--hard|clean\b"
    r"|branch\b.*\s-D\b|stash\s+(drop|clear)|checkout\s+(--|\.)|restore\b|filter-)"
    r"|\b(chmod|chown)\b.*\s-\w*R"
    r"|\bdiskutil\b.*\b(erase|partition|zero|secureErase)"
    r"|\b(docker|podman)\b.*\s(prune|rm|rmi|kill|down\b.*\s-v)\b"
    r"|\b(kubectl|helm|terraform|tofu|aws|gcloud|az|gh|vagrant)\b.*\s(delete|destroy|uninstall|terminate\S*|rm|rb)\b"
    r"|(?i:\b(drop|truncate)\s+(table|database|schema)\b|\bdelete\s+from\b|\bflush(all|db)\b)"
    r"|(?<![0-9&>])>\s*(?!/dev/null|&|>)\S"
    r"|\b(curl|wget)\b.*\|\s*(sudo\s+)?(\S*/)?(ba|z|da|k)?sh\b"
    r"|:\(\)\s*\{"
)


def is_destructive(cmd: str) -> bool:
    return bool(_DESTRUCTIVE.search(cmd))


class Command:
    """A program of the user's choice, run through the shell like an alias would be."""

    def __init__(self, command: Optional[str], timeout: float = 8):
        if not command:
            raise ProviderError("no command set (foreshell llm use command 'my-model --flag').")
        self.command, self.timeout, self.model = command, timeout, command

    def predict(self, history, cwd, git, buffer, max_tokens=48, screen="") -> Tuple[Optional[str], Optional[float]]:
        p = subprocess.Popen(["/bin/sh", "-c", self.command], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, text=True, start_new_session=True)
        try:
            out, err = p.communicate(SYSTEM + "\n\n" + ask_text(history, cwd, git, buffer, screen) + "\n", timeout=self.timeout)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            p.communicate()
            raise ProviderError(f"the model command took longer than {self.timeout}s.") from None
        if p.returncode != 0:
            raise ProviderError(f"the model command failed ({p.returncode}): {err.strip()[:200]}")
        return clean(out, buffer), None

    def close(self) -> None:
        pass


def load(lc: Dict[str, Any]) -> Any:
    kind = lc["provider"]
    if kind == "apple":
        return Apple(lc["timeout"])
    if kind == "server":
        return Server(lc["url"] or OLLAMA_URL, lc["model"], lc["key_env"], lc["timeout"])
    if kind == "command":
        return Command(lc["command"], lc["timeout"])
    if kind == "mlx":
        from . import llm

        if not llm.available():
            raise ProviderError("mlx-lm isn't installed (Apple silicon only): pipx inject foreshell mlx-lm")
        return llm.LLM(lc["model"] or MLX_MODEL, lc.get("adapter"))
    raise ProviderError(f"unknown provider {kind!r} (apple, server, command or mlx).")


def choose(lc: Dict[str, Any], what: Optional[str], arg: Optional[str] = None, model: Optional[str] = None,
           key_env: Optional[str] = None) -> Dict[str, Any]:
    """The AI settings after picking a provider. Doesn't check that it works: see ``try_out``."""
    new = dict(lc, enabled=True, url=None, command=None, key_env=key_env or None, model=model or None)
    if what == "ollama":
        return dict(new, provider="server", url=OLLAMA_URL, model=model or arg or None)
    if what == "server" and arg:
        return dict(new, provider="server", url=arg)
    if what == "command" and arg:
        return dict(new, provider="command", command=arg)
    if what in ("apple", "mlx") and not arg:
        return dict(new, provider=what)
    raise ProviderError("choose apple, ollama [MODEL], server URL, command 'PROGRAM' or mlx.")


def is_remote(lc: Dict[str, Any]) -> bool:
    return lc["provider"] == "server" and not is_local(lc["url"] or OLLAMA_URL)


def try_out(lc: Dict[str, Any]) -> Tuple[Optional[str], float]:
    """Ask it one easy question. Returns (answer or None, seconds); raises if it can't be used."""
    m = load(lc)
    try:
        t0 = time.time()
        out, _ = m.predict([Event(0, "t", None, "mkdir backup")], None, None, "tar ", lc["max_tokens"])
        return out, time.time() - t0
    finally:
        m.close()


def status(lc: Dict[str, Any]) -> str:
    """'on: ...' or 'off: ...' with the reason."""
    if not lc["enabled"]:
        return "off (turned off)"
    state = Apple.state() if lc["provider"] == "apple" else "ready"
    return f"off: {APPLE_STATES[state]}" if state != "ready" else f"on: {describe(lc)}"


def describe(lc: Dict[str, Any]) -> str:
    kind = lc["provider"]
    if kind == "apple":
        return "Apple on-device model"
    if kind == "server":
        return f"{lc['model'] or 'first model'} at {lc['url'] or OLLAMA_URL}"
    if kind == "command":
        return f"command: {lc['command']}"
    return f"{lc['model'] or MLX_MODEL} (MLX)" + (" + trained on you" if lc.get("adapter") else "")
