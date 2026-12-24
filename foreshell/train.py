"""Training + evaluation by replaying history in time order.

Replay is *prequential*: each command is predicted using only what came before
it, then learned from.  That is exactly what happens live, so the numbers are
honest, and the same loop trains the ranker's weights.
"""
from __future__ import annotations

import json
import random
import subprocess
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Dict, List, Optional, Sequence

from .model import IMPORT_MASK, Context, Model
from .store import Event, is_usable


@dataclass
class Metrics:
    n_next: int = 0
    next_top1: int = 0
    next_top3: int = 0
    next_shown: int = 0
    next_shown_correct: int = 0
    n_prefix: Dict[int, int] = field(default_factory=dict)
    prefix_top1: Dict[int, int] = field(default_factory=dict)
    chars_total: int = 0
    saved_ours: int = 0
    saved_baseline: int = 0
    wrong_shown_ours: int = 0
    seconds: float = 0.0

    def as_dict(self) -> Dict[str, object]:
        pct = lambda a, b: round(100.0 * a / b, 1) if b else 0.0  # noqa: E731
        d: Dict[str, object] = {
            "events_evaluated": self.n_next,
            "next_command_top1_%": pct(self.next_top1, self.n_next),
            "next_command_top3_%": pct(self.next_top3, self.n_next),
            "next_command_shown_%": pct(self.next_shown, self.n_next),
            "next_command_precision_when_shown_%": pct(self.next_shown_correct, self.next_shown),
        }
        for L in sorted(self.n_prefix):
            d[f"completion_after_{L}_chars_top1_%"] = pct(self.prefix_top1.get(L, 0), self.n_prefix[L])
        if self.chars_total:
            d["keystrokes_saved_%"] = pct(self.saved_ours, self.chars_total)
            d["keystrokes_saved_zsh_autosuggestions_baseline_%"] = pct(self.saved_baseline, self.chars_total)
        d["seconds"] = round(self.seconds, 1)
        return d


def replay(
    events: Sequence[Event],
    model: Model,
    *,
    learn: bool = True,
    eval_from: int = 0,
    learn_prefixes: Sequence[int] = (1, 3),
    keystrokes: bool = False,
    min_conf_next: float = 0.25,
    min_conf_prefix: float = 0.0,
    min_conf_bound: float = 0.1,
    ctx_len: int = 8,
    progress: Optional[Callable[[int, int], None]] = None,
) -> Metrics:
    t0 = time.time()
    m = Metrics()
    sessions: Dict[str, List[Event]] = {}
    latest_by_prefix: Dict[str, str] = {}  # zsh-autosuggestions "history" strategy
    for i, ev in enumerate(events):
        hist = sessions.setdefault(ev.session or "?", [])
        if is_usable(ev.cmd):
            ctx = Context(history=hist[-ctx_len:], cwd=ev.cwd, buffer="", now=ev.ts, use_git=False)
            evaluating = i >= eval_from
            mask = IMPORT_MASK if ev.source == "import" else None
            has_prev = bool(ctx.history)
            if learn or evaluating:
                ranked = model.rank(ctx)
                conf = model.confidence(ranked, "next", has_prev)
                if learn:
                    model.learn(ranked, ev.cmd, "next", mask=mask, has_prev=has_prev)
                if evaluating:
                    m.n_next += 1
                    top = [c.cmd for c in ranked[:3]]
                    if top[:1] == [ev.cmd]:
                        m.next_top1 += 1
                    if ev.cmd in top:
                        m.next_top3 += 1
                    if ranked and conf >= (min(min_conf_next, min_conf_bound) if ranked[0].bound else min_conf_next):
                        m.next_shown += 1
                        m.next_shown_correct += ranked[0].cmd == ev.cmd
                for L in learn_prefixes:
                    if len(ev.cmd) <= L:
                        continue
                    ctx.buffer = ev.cmd[:L]
                    r = model.rank(ctx)
                    if learn:
                        model.learn(r, ev.cmd, "prefix", mask=mask, has_prev=has_prev)
                    if evaluating:
                        m.n_prefix[L] = m.n_prefix.get(L, 0) + 1
                        m.prefix_top1[L] = m.prefix_top1.get(L, 0) + (bool(r) and r[0].cmd == ev.cmd)
                if evaluating and keystrokes:
                    bar = min(min_conf_next, min_conf_bound) if ranked and ranked[0].bound else min_conf_next
                    _simulate_typing(model, ctx, ev.cmd, ranked, conf, latest_by_prefix, m, bar, min_conf_prefix)
            model.observe(ev, hist[-ctx_len:])
            for L in range(1, min(len(ev.cmd), 80) + 1):
                latest_by_prefix[ev.cmd[:L]] = ev.cmd
        hist.append(ev)
        if len(hist) > 64:
            del hist[:-32]
        if progress and i % 200 == 0:
            progress(i, len(events))
    m.seconds = time.time() - t0
    return m


def _simulate_typing(model, ctx, cmd, ranked_next, conf_next, latest_by_prefix, m, min_conf_next, min_conf_prefix):
    """Type `cmd` char by char; accept (1 keystroke) as soon as the ghost text is exactly right."""
    m.chars_total += len(cmd)
    # zsh-autosuggestions baseline: most recent history entry with this prefix
    for L in range(1, len(cmd)):
        if latest_by_prefix.get(cmd[:L]) == cmd:
            m.saved_baseline += len(cmd) - L - 1
            break
    for L in range(0, len(cmd)):
        if L == 0:
            top = ranked_next[0] if ranked_next and conf_next >= min_conf_next else None
        else:
            ctx.buffer = cmd[:L]
            r = model.rank(ctx)
            ok = r and (min_conf_prefix <= 0 or model.confidence(r, "prefix", bool(ctx.history)) >= min_conf_prefix)
            top = r[0] if ok else None
        if top is not None and top.cmd == cmd:
            m.saved_ours += max(0, len(cmd) - L - 1)
            return
        if top is not None and L == 0:
            m.wrong_shown_ours += 1


def train_ranker(events: Sequence[Event], weights_path: Path, epochs: int = 1, verbose: bool = True) -> Model:
    model = Model()
    for ep in range(epochs):
        fresh = Model(weights=model.w)  # statistics rebuilt each pass, weights carried over
        replay(events, fresh, learn=True, eval_from=len(events))
        model = fresh
        if verbose:
            print(f"  ranker pass {ep + 1}/{epochs}: {model.updates} pairwise updates", file=sys.stderr)
    model.save_weights(weights_path)
    return model


def evaluate(events: Sequence[Event], holdout: float = 0.2, keystrokes: bool = True, **kw) -> Dict[str, object]:
    """Learn online on the first part, report metrics on the last `holdout` fraction."""
    start = int(len(events) * (1 - holdout))
    model = Model()
    m = replay(events, model, learn=True, eval_from=start, keystrokes=keystrokes, **kw)
    return m.as_dict()


# ---------------------------------------------------------------------------
# LLM post-training data (LoRA on the user's own history)
# ---------------------------------------------------------------------------
def build_llm_dataset(events: Sequence[Event], out_dir: Path, ctx_len: int = 10, seed: int = 0) -> Dict[str, int]:
    from .llm import training_pair

    sessions: Dict[str, List[Event]] = {}
    rows = []
    for ev in events:
        hist = sessions.setdefault(ev.session or "?", [])
        if is_usable(ev.cmd) and hist:
            rows.append(training_pair(hist[-ctx_len:], ev.cwd, ev.cmd))
        if is_usable(ev.cmd):
            hist.append(ev)
    # chronological split: the newest commands are held out
    n = len(rows)
    n_test = max(1, n // 20)
    n_valid = max(1, n // 20)
    train, valid, test = rows[: n - n_valid - n_test], rows[n - n_valid - n_test : n - n_test], rows[n - n_test :]
    random.Random(seed).shuffle(train)
    out_dir.mkdir(parents=True, exist_ok=True)
    for name, part in (("train", train), ("valid", valid), ("test", test)):
        with open(out_dir / f"{name}.jsonl", "w") as f:
            for r in part:
                f.write(json.dumps(r) + "\n")
    return {"train": len(train), "valid": len(valid), "test": len(test)}


def run_lora(model_id: str, data_dir: Path, adapter_dir: Path, iters: int, batch_size: int = 8,
             num_layers: int = 8, lr: float = 2e-4) -> int:
    adapter_dir.mkdir(parents=True, exist_ok=True)
    cmd = [
        sys.executable, "-m", "mlx_lm", "lora",
        "--model", model_id, "--train", "--data", str(data_dir),
        "--adapter-path", str(adapter_dir), "--iters", str(iters),
        "--batch-size", str(batch_size), "--num-layers", str(num_layers),
        "--learning-rate", str(lr), "--mask-prompt", "--max-seq-length", "512",
        "--steps-per-report", "25", "--steps-per-eval", "100", "--val-batches", "10",
        "--save-every", "200", "--grad-checkpoint",
    ]
    print("$ " + " ".join(cmd), file=sys.stderr)
    return subprocess.call(cmd)
