"""Numbers for people: what you do in the shell, and whether foreshell helps."""
from __future__ import annotations

import time
from collections import Counter, defaultdict
from datetime import date, datetime, timedelta
from typing import Any, Dict, List, Sequence, Tuple

from . import shellparse
from .store import Event, is_usable

INTERRUPTED = (130, 146, 148)  # Ctrl-C / Ctrl-Z isn't a failure


def _pct(a: float, b: float) -> float:
    return round(100.0 * a / b, 1) if b else 0.0


def compute(events: Sequence[Event], usage: Sequence[Tuple], now: float = 0.0, days: int = 30, top: int = 10) -> Dict[str, Any]:
    now = now or time.time()
    today = datetime.fromtimestamp(now).date()
    evs = [e for e in events if is_usable(e.cmd) and e.ts <= now + 60]
    count: Counter = Counter()
    tools: Counter = Counter()
    per_day: Counter = Counter()
    hours = [0] * 24
    runs: Counter = Counter()
    fails: Counter = Counter()
    spent: Dict[str, float] = defaultdict(float)
    dirs: Counter = Counter()
    for e in evs:
        t = datetime.fromtimestamp(e.ts)
        count[e.cmd] += 1
        tools[shellparse.head(e.cmd) or e.cmd] += 1
        per_day[t.date()] += 1
        hours[t.hour] += 1
        if e.source == "live":
            if e.exit is not None:
                runs[e.cmd] += 1
                fails[e.cmd] += e.exit not in (0, *INTERRUPTED)
            if e.cwd:
                dirs[e.cwd] += 1
        if e.duration_ms:
            spent[e.cmd] += e.duration_ms / 1000
    span = [today - timedelta(days=i) for i in range(days - 1, -1, -1)]
    streak, d = 0, today if per_day[today] else today - timedelta(days=1)
    while per_day[d]:
        streak, d = streak + 1, d - timedelta(days=1)
    week = sum(per_day[today - timedelta(days=i)] for i in range(7))
    alias = [(c, k) for c, k in count.items() if len(c) >= 15 and k >= 5]
    alias.sort(key=lambda x: -x[1] * len(x[0]))

    u = list(usage)
    typed = sum(r[1] for r in u)
    saved = sum(r[5] for r in u)
    shown = sum(r[2] for r in u)
    right = sum(r[3] for r in u)
    accepted = sum(r[4] for r in u)
    by_source: Counter = Counter(r[6] for r in u if r[4] and r[6])
    saved_day: Counter = Counter()
    for r in u:
        saved_day[datetime.fromtimestamp(r[0]).date()] += r[5]
    return {
        "commands": len(evs),
        "unique": len(count),
        "since": datetime.fromtimestamp(evs[0].ts).date().isoformat() if evs else None,
        "today": per_day[today],
        "week": week,
        "week_before": sum(per_day[today - timedelta(days=i)] for i in range(7, 14)),
        "streak": streak,
        "per_day": [[x.isoformat(), per_day[x]] for x in span],
        "by_hour": hours,
        "top_commands": count.most_common(top),
        "top_tools": tools.most_common(top),
        "failing": sorted(([c, fails[c], runs[c]] for c in fails if fails[c] >= 2),
                          key=lambda r: (-r[1], r[0]))[:top],
        "slow": [[c, round(s)] for c, s in sorted(spent.items(), key=lambda x: -x[1])[:top] if s >= 1],
        "dirs": dirs.most_common(top),
        "alias_ideas": [[c, k, k * len(c)] for c, k in alias[:top]],
        "help": {
            "since": datetime.fromtimestamp(u[0][0]).date().isoformat() if u else None,
            "commands": len(u),
            "chars_total": typed,
            "chars_saved": saved,
            "saved_pct": _pct(saved, typed),
            "accepted": accepted,
            "accepted_pct": _pct(accepted, len(u)),
            "offered": shown,
            "offered_right_pct": _pct(right, shown),
            "by_source": by_source.most_common(),
            "saved_per_day": [[x.isoformat(), saved_day[x]] for x in span],
        },
    }


def transitions(events: Sequence[Event]) -> List[Tuple[str, str, int]]:
    last: Dict[str, str] = {}
    pairs: Counter = Counter()
    for e in events:
        if not is_usable(e.cmd):
            continue
        prev = last.get(e.session)
        if prev:
            pairs[(prev, e.cmd)] += 1
        last[e.session] = e.cmd
    return [(a, b, k) for (a, b), k in pairs.items()]
