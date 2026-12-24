"""Everything foreshell might offer after each kind of command, with the final scores.

One group per kind of command. Its options come from the user, from what was learned and
from the starters; each has the score that really decides, and the highest is offered.
"""
from __future__ import annotations

import re
from typing import Any, Callable, Dict, List, Optional, Sequence

from . import links, shellparse, starters
from .links import Link

_MESSAGE = "MESSAGE"

Final = Callable[[List[str]], Optional[List[Dict[str, Any]]]]


def example(when: str) -> str:
    """A command that WHEN matches: 'cp {a} {b}' -> 'cp one two'"""
    words = iter("one two three four five six seven eight nine ten".split())
    names: Dict[str, str] = {}

    def rep(m: "re.Match[str]") -> str:
        if not m.group(2):
            return "{" + m.group(1) + "}"
        return names.setdefault(m.group(2), next(words, "more"))

    return " ".join("x" if w == links.ANY else w for w in links._VAR.sub(rep, when).split(" "))


def build(learned: Sequence[Dict[str, Any]], mine: Sequence[Link], use_starters: bool, final: Final,
          limit: int = 150) -> List[Dict[str, Any]]:
    rows = [{"when": x.when, "then": x.then, "kind": "yours", "id": x.id, "score": x.score, "example": example(x.when)} for x in mine]
    have = {(r["when"], r["then"]) for r in rows}
    rows += [dict(r, kind="learned") for r in learned if (r["when"], r["then"]) not in have]
    if use_starters:
        have = {(r["when"], r["then"]) for r in rows}
        rows += [{"when": x.when, "then": x.then, "kind": "starter", "score": x.score, "example": example(x.when)}
                 for x in starters.CONNECTIONS if (x.when, x.then) not in have]
    # Two templates that match each other's example describe the same kind of command.
    groups: List[Dict[str, Any]] = []
    by_head: Dict[str, List[Dict[str, Any]]] = {}
    for r in rows:
        near = by_head.setdefault(shellparse.head(r["example"]), [])
        g = next((g for g in near if g["when"] == r["when"] or (
            links.match(g["when"], r["example"]) is not None and links.match(r["when"], g["example"]) is not None)), None)
        if g is None:
            g = {"when": r["when"], "example": r["example"], "options": []}
            near.append(g)
            groups.append(g)
        g["options"].append(r)
    groups = [g for g in groups if any(o["kind"] != "starter" for o in g["options"])][:limit] + \
             [g for g in groups if all(o["kind"] == "starter" for o in g["options"])]
    scores = final([g["example"] for g in groups]) or [{"finals": {}, "top": None}] * len(groups)
    out = []
    for g, s in zip(groups, scores):
        seen, options = set(), []
        for o in g["options"]:
            cmd = links.suggest(o["when"], o["then"], g["example"], lambda: _MESSAGE)
            if cmd is None or cmd in seen:
                continue
            seen.add(cmd)
            # {message} stands for whatever was written this time.
            start, _, end = cmd.partition(_MESSAGE)
            same = {c: x for c, x in s["finals"].items() if c == cmd or (_MESSAGE in cmd and c.startswith(start) and c.endswith(end))}
            score = o["score"] if o["kind"] == "yours" else max(same.values(), default=0)
            options.append({"when": o["when"], "then": o["then"], "kind": o["kind"], "id": o.get("id"), "count": o.get("count", 0),
                            "score": round(score), "offered": s["top"] in same if same else cmd == s["top"]})
        options.sort(key=lambda o: (not o["offered"], -o["score"], -o["count"]))
        if options:
            out.append({"when": g["when"], "options": options})
    return out
