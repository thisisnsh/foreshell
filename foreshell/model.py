"""The fast predictor: learned transition statistics + an online ranker.

Two layers:

1. **Statistics** that update on every executed command:
   * exact transitions  P(next | prev) and P(next | prev2, prev)
   * *argument-binding rules*: transitions abstracted by the previous command's
     head with arguments bound to the previous command
     (``mkdir X`` -> ``cd X``, ``git checkout -b B`` -> ``git push -u origin B``,
     ``git add F`` -> ``git commit -m <msg>``), so a workflow seen once generalizes
     to new files/branches
   * per-directory frequency, recency, failure rate

2. **A linear ranker** over those features, trained online with a pairwise
   logistic loss: every time you run a command, the candidates we offered are
   re-weighted towards what you actually ran.  Separate weights for
   "predict the next command" (empty prompt) and "complete what I'm typing".
"""
from __future__ import annotations

import bisect
import json
import math
from collections import Counter, defaultdict, deque
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Deque, Dict, List, Optional, Sequence, Tuple

from . import msggen, shellparse
from .store import Event, is_usable

FEATURES = [
    "p_exact1",      # P(c | previous command)
    "n_exact1",      # evidence: log #times prev -> c was seen
    "trans_recency", # how recently prev -> c last happened (workflows drift)
    "p_exact2",      # P(c | two previous commands)
    "p_rule",        # P(template(c) | head(previous)), with argument binding
    "n_rule",        # evidence: log #times the rule fired
    "log_freq",      # how often c was run overall
    "p_cwd",         # share of commands in this directory that were c
    "recency",       # exp decay on time since c was last run
    "recent_rank",   # 1 / commands-since-last-run
    "in_session",    # c already ran in this shell session
    "is_prev",       # c == previous command
    "rerun_failed",  # c == previous command and previous command failed
    "fail_rate",     # fraction of runs of c that failed
    "synth_msg",     # c contains a synthesized commit message
    "llm",           # c was proposed by the language model
    "llm_lp",        # mean token log-prob of the LLM proposal
    "len_left",      # characters left to type (prefix mode)
]
NF = len(FEATURES)
IDX = {f: i for i, f in enumerate(FEATURES)}

_PRIOR_NEXT = {
    "p_exact1": 3.0, "n_exact1": 0.5, "trans_recency": 0.5, "p_exact2": 3.0, "p_rule": 2.5, "n_rule": 0.3, "log_freq": 0.4, "p_cwd": 2.0,
    "recency": 0.5, "recent_rank": 1.0, "in_session": 0.3, "is_prev": -0.5,
    "rerun_failed": 1.0, "fail_rate": -1.0, "synth_msg": 0.0, "llm": 0.8, "llm_lp": 0.5,
    "len_left": 0.0,
}
_PRIOR_PREFIX = dict(_PRIOR_NEXT, log_freq=0.8, recent_rank=0.5, len_left=-0.1)


# Confidence head: P(top suggestion is what the user runs) from ranking shape.
CONF_FEATURES = ["bias", "score", "gap", "prob", "p_exact1", "n_exact1", "p_rule", "recent_rank", "has_prev", "log_ncands"]
_CONF_PRIOR = [-2.0, 0.2, 0.8, 2.0, 1.0, 0.5, 0.5, 0.5, 0.3, -0.2]
# Features that imported history can't teach: zsh's hist_ignore_dups removes
# consecutive repeats from the history file, so "rerun the last command" looks
# impossible there. Live data learns these.
IMPORT_MASK = [0.0 if f in ("is_prev", "rerun_failed") else 1.0 for f in FEATURES]


def prior_weights() -> Dict[str, List[float]]:
    return {
        "next": [_PRIOR_NEXT[f] for f in FEATURES],
        "prefix": [_PRIOR_PREFIX[f] for f in FEATURES],
        "conf_next": list(_CONF_PRIOR),
        "conf_prefix": list(_CONF_PRIOR),
    }


@dataclass
class Context:
    history: Sequence[Event]  # this session's recent commands, oldest first
    cwd: Optional[str]
    buffer: str = ""
    now: float = 0.0
    use_git: bool = True  # allow shelling out to git for commit messages


@dataclass
class Cand:
    cmd: str
    v: List[float]
    score: float = 0.0
    prob: float = 0.0
    source: str = ""
    final: float = 0.0  # 0-100, after connections and starters: the number that decides
    bound: bool = False  # reuses an argument of the previous command


@dataclass
class _Sparse:
    feats: Dict[str, float] = field(default_factory=dict)
    source: str = ""
    bound: bool = False


class Model:
    def __init__(self, weights: Optional[Dict[str, List[float]]] = None):
        self.w = prior_weights()
        if weights:
            for mode, ref in self.w.items():
                if mode in weights and len(weights[mode]) == len(ref):
                    self.w[mode] = list(weights[mode])
        self.updates = 0
        self.n = 0
        self.count: Counter = Counter()
        self.fail: Counter = Counter()
        self.last_ts: Dict[str, float] = {}
        self.last_idx: Dict[str, int] = {}
        self.cwd_count: Dict[str, Counter] = defaultdict(Counter)
        self.cwd_total: Counter = Counter()
        self.exact1: Dict[str, Counter] = defaultdict(Counter)
        self.exact1_ts: Dict[Tuple[str, str], float] = {}
        self.exact2: Dict[Tuple[str, str], Counter] = defaultdict(Counter)
        self.rules: Dict[str, Counter] = defaultdict(Counter)
        self.sorted_cmds: List[str] = []
        self.recent: Deque[str] = deque(maxlen=200)
        self._top_cache: List[str] = []
        self._top_dirty = 0
        self.msg_lower = [1, 0]  # votes: [lowercase, Capitalized]
        self.msg_fn: Callable[[Optional[str], Optional[str], bool], Optional[str]] = msggen.commit_message

    # ------------------------------------------------------------------ learn
    def observe(self, ev: Event, prev: Sequence[Event]) -> None:
        cmd = ev.cmd
        if not is_usable(cmd):
            return
        self.n += 1
        if cmd not in self.count:
            bisect.insort(self.sorted_cmds, cmd)
        self.count[cmd] += 1
        if ev.exit not in (0, None):
            self.fail[cmd] += 1
        self.last_ts[cmd] = ev.ts
        self.last_idx[cmd] = self.n
        self.recent.append(cmd)
        if ev.cwd:
            self.cwd_count[ev.cwd][cmd] += 1
            self.cwd_total[ev.cwd] += 1
        p = [e for e in prev if is_usable(e.cmd)]
        if p:
            p1 = p[-1].cmd
            self.exact1[p1][cmd] += 1
            self.exact1_ts[(p1, cmd)] = ev.ts
            self.rules[shellparse.head(p1)][shellparse.abstract(cmd, p1)] += 1
            if len(p) >= 2:
                self.exact2[(p[-2].cmd, p1)][cmd] += 1
        for t in shellparse.message_tokens(cmd):
            if t.value[:1].isalpha():
                self.msg_lower[0 if t.value[0].islower() else 1] += 1
        self._top_dirty += 1

    def learn(self, cands: List[Cand], actual: str, mode: str, lr: float = 0.05, k: int = 5,
              mask: Optional[List[float]] = None, has_prev: bool = True) -> bool:
        """Pairwise logistic update: push `actual` above the candidates that beat it.

        Also trains the confidence head on whether the top candidate was right.
        """
        if cands:
            self.learn_conf(cands, mode, cands[0].cmd == actual, has_prev)
        pos = next((c for c in cands if c.cmd == actual), None)
        if pos is None:
            return False
        w = self.w[mode]
        mk = mask or [1.0] * NF
        negs = [c for c in cands if c.cmd != actual][:k]
        for neg in negs:
            margin = sum(wi * (a - b) for wi, a, b in zip(w, pos.v, neg.v))
            g = 1.0 / (1.0 + math.exp(min(margin, 30.0)))
            for i in range(NF):
                w[i] += mk[i] * lr * (g * (pos.v[i] - neg.v[i]) - 1e-4 * w[i])
        self.updates += 1
        return True

    @staticmethod
    def _conf_x(cands: List[Cand], has_prev: bool) -> List[float]:
        top = cands[0]
        gap = top.score - cands[1].score if len(cands) > 1 else 3.0
        return [1.0, top.score / 5.0, min(gap, 5.0), top.prob, top.v[IDX["p_exact1"]], top.v[IDX["n_exact1"]],
                top.v[IDX["p_rule"]], top.v[IDX["recent_rank"]], 1.0 if has_prev else 0.0,
                math.log(len(cands)) / 4.0]

    def confidence(self, cands: List[Cand], mode: str, has_prev: bool) -> float:
        """Calibrated P(top candidate is exactly what the user will run)."""
        if not cands:
            return 0.0
        z = sum(a * b for a, b in zip(self.w["conf_" + mode], self._conf_x(cands, has_prev)))
        return 1.0 / (1.0 + math.exp(-max(-30.0, min(30.0, z))))

    def learn_conf(self, cands: List[Cand], mode: str, correct: bool, has_prev: bool, lr: float = 0.05) -> None:
        x = self._conf_x(cands, has_prev)
        w = self.w["conf_" + mode]
        p = self.confidence(cands, mode, has_prev)
        g = (1.0 if correct else 0.0) - p
        for i in range(len(w)):
            w[i] += lr * (g * x[i] - 1e-4 * w[i])

    # ---------------------------------------------------------------- predict
    def _top_global(self) -> List[str]:
        if self._top_dirty > 50 or not self._top_cache:
            self._top_cache = [c for c, _ in self.count.most_common(40)]
            self._top_dirty = 0
        return self._top_cache

    def _gather(self, ctx: Context) -> Dict[str, _Sparse]:
        cands: Dict[str, _Sparse] = {}

        def add(cmd: str, source: str) -> _Sparse:
            s = cands.get(cmd)
            if s is None:
                s = cands[cmd] = _Sparse(source=source)
            return s

        hist = [e for e in ctx.history if is_usable(e.cmd)]
        p1 = hist[-1].cmd if hist else None
        if p1:
            c1 = self.exact1.get(p1)
            if c1:
                tot = sum(c1.values())
                for cmd, k in c1.most_common(30):
                    f = add(cmd, "transition").feats
                    f["p_exact1"] = k / (tot + 1.0)
                    f["n_exact1"] = math.log1p(k) / 3.0
                    ts = self.exact1_ts.get((p1, cmd))
                    if ts is not None and ctx.now:
                        f["trans_recency"] = math.exp(-max(0.0, ctx.now - ts) / (7 * 86400.0))
            if len(hist) >= 2:
                c2 = self.exact2.get((hist[-2].cmd, p1))
                if c2:
                    tot = sum(c2.values())
                    for cmd, k in c2.most_common(20):
                        add(cmd, "transition2").feats["p_exact2"] = k / (tot + 1.0)
            rules = self.rules.get(shellparse.head(p1))
            if rules:
                tot = sum(rules.values())
                lower = self.msg_lower[0] >= self.msg_lower[1]
                msg_cache: List[Optional[str]] = []

                def msg() -> Optional[str]:
                    if not msg_cache:
                        msg_cache.append(self.msg_fn(ctx.cwd if ctx.use_git else None, p1, lower))
                    return msg_cache[0]

                for tmpl, k in rules.most_common(30):
                    cmd = shellparse.instantiate(tmpl, p1, msg)
                    if cmd and "\n" not in cmd:
                        s = add(cmd, "rule")
                        s.feats["p_rule"] = s.feats.get("p_rule", 0.0) + k / (tot + 1.0)
                        s.feats["n_rule"] = max(s.feats.get("n_rule", 0.0), math.log1p(k) / 3.0)
                        slots = shellparse.template_slots(tmpl)
                        s.bound = s.bound or any(not x.startswith("msg") for x in slots)
                        if "\x00msg" in tmpl:
                            s.feats["synth_msg"] = 1.0
        for cmd in list(self.recent)[-25:]:
            add(cmd, "recent")
        if ctx.cwd and ctx.cwd in self.cwd_count:
            for cmd, _ in self.cwd_count[ctx.cwd].most_common(25):
                add(cmd, "cwd")
        for cmd in self._top_global()[:25]:
            add(cmd, "frequent")

        buf = ctx.buffer
        if buf:
            cands = {c: s for c, s in cands.items() if c.startswith(buf) and c != buf}
            # Everything in history that starts with what you typed; keep the
            # most promising by a cheap pre-score before full featurization.
            lo = bisect.bisect_left(self.sorted_cmds, buf)
            matches: List[str] = []
            for i in range(lo, len(self.sorted_cmds)):
                c = self.sorted_cmds[i]
                if not c.startswith(buf):
                    break
                if c != buf:
                    matches.append(c)
            if len(matches) > 80:
                matches.sort(key=lambda c: math.log1p(self.count[c]) + 3.0 / (1 + self.n - self.last_idx[c]),
                             reverse=True)
                matches = matches[:80]
            for c in matches:
                add(c, "history")
        return cands

    def featurize(self, cmd: str, sp: _Sparse, ctx: Context, hist_cmds: List[str]) -> List[float]:
        v = [0.0] * NF
        for k, x in sp.feats.items():
            v[IDX[k]] = x
        k = self.count.get(cmd, 0)
        v[IDX["log_freq"]] = math.log1p(k) / 5.0
        if ctx.cwd:
            cw = self.cwd_count.get(ctx.cwd)
            if cw:
                v[IDX["p_cwd"]] = cw.get(cmd, 0) / (self.cwd_total[ctx.cwd] + 5.0)
        lt = self.last_ts.get(cmd)
        if lt is not None and ctx.now:
            v[IDX["recency"]] = math.exp(-max(0.0, ctx.now - lt) / 86400.0)
        li = self.last_idx.get(cmd)
        if li is not None:
            v[IDX["recent_rank"]] = 1.0 / max(1, self.n - li + 1)
        if cmd in hist_cmds[-20:]:
            v[IDX["in_session"]] = 1.0
        if hist_cmds and hist_cmds[-1] == cmd:
            v[IDX["is_prev"]] = 1.0
            last = ctx.history[-1]
            if last.exit not in (0, None):
                v[IDX["rerun_failed"]] = 1.0
        if k:
            v[IDX["fail_rate"]] = self.fail.get(cmd, 0) / k
        if ctx.buffer:
            v[IDX["len_left"]] = (len(cmd) - len(ctx.buffer)) / 20.0
        return v

    def score_all(self, cands: Dict[str, _Sparse], ctx: Context) -> List[Cand]:
        mode = "prefix" if ctx.buffer else "next"
        w = self.w[mode]
        hist_cmds = [e.cmd for e in ctx.history]
        out = []
        for cmd, sp in cands.items():
            v = self.featurize(cmd, sp, ctx, hist_cmds)
            out.append(Cand(cmd, v, sum(a * b for a, b in zip(w, v)), 0.0, sp.source, 0.0, sp.bound))
        out.sort(key=lambda c: c.score, reverse=True)
        if out:
            m = out[0].score
            z = sum(math.exp(c.score - m) for c in out)
            for c in out:
                c.prob = math.exp(c.score - m) / z
        return out

    def rank(self, ctx: Context, extra: Optional[Dict[str, Dict[str, float]]] = None) -> List[Cand]:
        """Rank candidates. ``extra`` injects outside proposals (e.g. the LLM's)."""
        if ctx.buffer and ("\n" in ctx.buffer or ctx.buffer[0] == " "):
            return []
        cands = self._gather(ctx)
        for cmd, feats in (extra or {}).items():
            if not cmd or cmd == ctx.buffer or not cmd.startswith(ctx.buffer) or "\n" in cmd:
                continue
            sp = cands.get(cmd) or _Sparse(source="llm")
            sp.feats.update(feats)
            cands[cmd] = sp
        return self.score_all(cands, ctx)

    # ------------------------------------------------------------ persistence
    def save_weights(self, path: Path) -> None:
        tmp = path.with_suffix(".tmp")
        tmp.write_text(json.dumps({"features": FEATURES, "weights": self.w, "updates": self.updates}, indent=1))
        tmp.replace(path)

    @staticmethod
    def load_weights(path: Path) -> Optional[Dict[str, List[float]]]:
        try:
            data = json.loads(path.read_text())
        except (OSError, ValueError):
            return None
        if data.get("features") != FEATURES:
            return None  # feature set changed: start from priors
        return data.get("weights")

    def explain(self, cand: Cand, mode: str) -> List[Tuple[str, float]]:
        w = self.w[mode]
        parts = [(f, w[i] * cand.v[i]) for i, f in enumerate(FEATURES) if cand.v[i]]
        return sorted(parts, key=lambda x: -abs(x[1]))
