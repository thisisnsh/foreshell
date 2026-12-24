from __future__ import annotations

import copy
import json
import os
from pathlib import Path
from typing import Any, Dict

HOME = Path(os.environ.get("FORESHELL_HOME", str(Path.home() / ".foreshell"))).expanduser()
DB = HOME / "history.db"
SOCK = HOME / "foreshell.sock"
PIDFILE = HOME / "daemon.pid"
LOG = HOME / "daemon.log"
WEIGHTS = HOME / "weights.json"
CONFIG = HOME / "config.json"
SHELL_DIR = HOME / "shell"
LINKS = HOME / "connections.json"
LLM_DIR = HOME / "llm"
ADAPTER_DIR = LLM_DIR / "adapter"
LLM_DATA_DIR = LLM_DIR / "data"

DEFAULTS: Dict[str, Any] = {
    "suggestions": {
        "count": 5,          # options to choose from
        "list": "key",       # show them: "key" (when asked) or "always"
        "next": True,        # suggest before anything is typed
        "starters": True,    # built-in connections and commands, fading as we learn
        "all_tabs": True,    # also pick up commands from shells without foreshell
    },
    # Ghost text on an empty prompt is only shown when the ranker is this sure.
    "min_confidence_next": 0.3,
    # Suggestions that reuse an argument (`mkdir x` -> `cd x`) are right far more often
    # than their confidence says, so they get a lower bar.
    "min_confidence_bound": 0.1,
    # While typing, suggestions are shown above this (softmax) confidence.
    "min_confidence_prefix": 0.0,
    "llm": {
        # "auto": on when the provider works on this machine. Or true / false.
        "enabled": "auto",
        # apple    Apple's on-device model (macOS 26+, nothing to download)
        # server   any Chat Completions server: Ollama, LM Studio, llama.cpp, ...  (llm.url)
        # command  any program: prompt on stdin, command line on stdout            (llm.command)
        # mlx      a small code model run in-process, can be post-trained on you   (llm.adapter)
        "provider": "apple",
        "model": None,
        "url": None,
        "key_env": None,  # NAME of the environment variable holding an API key, never the key
        "command": None,
        "adapter": None,  # path to a LoRA adapter produced by `foreshell train --llm`
        # Also let the model guess on an empty prompt. Off: general models are rarely right there.
        "suggest_next": False,
        "debounce_ms": 120,  # wait for a pause in typing before asking
        "timeout": 8,
        "wait_ms": 3000,  # bash only: how long → may wait for the model
        "max_tokens": 48,
        # Ask the LLM only when the fast ranker is less sure than this.
        "threshold": 0.6,
        # On an empty prompt, show an LLM-only idea when its mean token log-prob is above this.
        "min_logprob": -0.5,
        # session: everything run in this tab, topped up from the others | recent: the last 10 | none
        "context": "session",
        "screen": False,  # also what's on screen, where the terminal can tell us (tmux)
    },
}


def ensure_home() -> None:
    HOME.mkdir(mode=0o700, parents=True, exist_ok=True)
    try:
        os.chmod(HOME, 0o700)
    except OSError:
        pass


def _merge(base: Dict[str, Any], over: Dict[str, Any]) -> Dict[str, Any]:
    out = copy.deepcopy(base)  # callers change the result; DEFAULTS must not change with it
    for k, v in over.items():
        if isinstance(v, dict) and isinstance(out.get(k), dict):
            out[k] = _merge(out[k], v)
        else:
            out[k] = v
    return out


def load() -> Dict[str, Any]:
    try:
        return _merge(DEFAULTS, json.loads(CONFIG.read_text()))
    except (OSError, ValueError):
        return _merge(DEFAULTS, {})


def _diff(cfg: Dict[str, Any], base: Dict[str, Any]) -> Dict[str, Any]:
    out: Dict[str, Any] = {}
    for k, v in cfg.items():
        if isinstance(v, dict) and isinstance(base.get(k), dict):
            d = _diff(v, base[k])
            if d:
                out[k] = d
        elif k not in base or base[k] != v:
            out[k] = v
    return out


def save(cfg: Dict[str, Any]) -> None:
    """Persist only what differs from the defaults, so new defaults still reach users."""
    ensure_home()
    CONFIG.write_text(json.dumps(_diff(cfg, DEFAULTS), indent=2) + "\n")


def set_path(cfg: Dict[str, Any], dotted: str, value: Any) -> None:
    keys = dotted.split(".")
    d = cfg
    for k in keys[:-1]:
        d = d.setdefault(k, {})
    d[keys[-1]] = value
