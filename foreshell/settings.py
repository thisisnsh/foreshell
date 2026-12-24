"""The settings people see, in one list, for ``foreshell settings`` and the Settings tab."""
from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Dict, List, Optional, Tuple

from . import config
from .links import LinkError


@dataclass(frozen=True)
class Setting:
    name: str
    key: str
    label: str
    help: str
    kind: str  # switch | number | percent | choice
    low: int = 0
    high: int = 100
    choices: Tuple[Tuple[str, str], ...] = ()
    group: str = "Suggestions"


SETTINGS: List[Setting] = [
    Setting("options", "suggestions.count", "Options to choose from", "How many ↓ (or → again in bash) goes through", "number", 1, 9),
    Setting("list", "suggestions.list", "Show the options", "", "choice",
            choices=(("key", "When I press ↓"), ("always", "Always"))),
    Setting("next", "suggestions.next", "Suggest the next command", "Before you type anything", "switch"),
    Setting("cutoff", "min_confidence_next", "Only when at least this sure", "Applies before you type anything", "percent"),
    Setting("starters", "suggestions.starters", "Starter suggestions", "Common commands, until foreshell knows yours", "switch"),
    Setting("all-tabs", "suggestions.all_tabs", "Learn from every tab", "Also from tabs and shells without foreshell, through your history file", "switch"),
    Setting("ai-context", "llm.context", "What the AI sees", "More gives better suggestions", "choice",
            choices=(("session", "Everything you ran in this tab"), ("recent", "Your last 10 commands"), ("none", "Only what you're typing")), group="AI"),
    Setting("ai-screen", "llm.screen", "Also show it the screen", "Output and errors, only inside tmux", "switch", group="AI"),
    Setting("ai-next", "llm.suggest_next", "Let the AI guess the next command", "Before you type anything. Often wrong", "switch", group="AI"),
]
BY_NAME = {s.name: s for s in SETTINGS}


def get(cfg: Dict[str, Any], s: Setting) -> Any:
    node: Any = cfg
    for k in s.key.split("."):
        node = node[k]
    return round(node * 100) if s.kind == "percent" else node


def put(cfg: Dict[str, Any], name: Any, value: Any) -> Setting:
    """Validate and set. ``value`` may be text from the command line."""
    s = BY_NAME.get(name) if isinstance(name, str) else None
    if s is None:
        raise LinkError(f"There is no setting called {name}.")
    if s.kind == "switch":
        value = {"on": True, "yes": True, "true": True, "off": False, "no": False, "false": False}.get(str(value).lower())
        if value is None:
            raise LinkError(f"{s.name} is on or off.")
    elif s.kind == "choice":
        if value not in [v for v, _ in s.choices]:
            raise LinkError(f"{s.name} is one of: {', '.join(v for v, _ in s.choices)}.")
    else:
        try:
            value = int(str(value).rstrip("%"))
        except ValueError:
            value = -1
        if not s.low <= value <= s.high:
            raise LinkError(f"{s.name} is a number from {s.low} to {s.high}.")
        value = value / 100 if s.kind == "percent" else value
    config.set_path(cfg, s.key, value)
    return s


def show(s: Setting, value: Any) -> str:
    if s.kind == "switch":
        return "on" if value else "off"
    return f"{value}%" if s.kind == "percent" else str(value)


def as_json(cfg: Dict[str, Any]) -> List[Dict[str, Any]]:
    return [{"name": s.name, "label": s.label, "help": s.help, "kind": s.kind, "low": s.low, "high": s.high,
             "choices": s.choices, "group": s.group, "value": get(cfg, s)} for s in SETTINGS]
