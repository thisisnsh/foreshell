"""Optional local language model (MLX on Apple silicon).

The model sees the session as a shell transcript and simply continues it, which
is what a code-pretrained base model is good at.  `foreshell train --llm`
post-trains it (LoRA) on the user's own history in this exact format.

Token healing: BPE tokenizers glue a word to its leading space (" status"), so a
prompt ending in "git st" or "$ " sits on a token boundary the model never saw
in training.  We cut the prompt before the last partial word and constrain the
first generated tokens to spell it out, so the model completes from a natural
boundary.
"""
from __future__ import annotations

import math
import os
import re
import threading
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Tuple

from .store import Event

HEADER = "# zsh session on macOS. Each line starting with $ is a command the user ran."


def _short(path: Optional[str]) -> Optional[str]:
    if not path:
        return None
    home = str(Path.home())
    return "~" + path[len(home):] if path.startswith(home) else path


def build_context(history: Sequence[Event], cwd: Optional[str], git: Optional[str]) -> str:
    """Transcript up to (not including) the line being predicted; ends with a newline."""
    lines = [HEADER]
    for e in history:
        mark = f"  # exit {e.exit}" if e.exit not in (0, None) else ""
        lines.append(f"$ {e.cmd}{mark}")
    ctx = []
    if cwd:
        ctx.append(f"cwd {_short(cwd)}")
    if git:
        ctx.append(f"git {git}")
    if ctx:
        lines.append("# " + "; ".join(ctx))
    return "\n".join(lines) + "\n"


def split_buffer(buffer: str) -> Tuple[str, str]:
    """'git st' -> ('$ git', ' st');  '' -> ('$', ' ').  The 2nd part is generated (healed)."""
    full = "$ " + buffer
    i = max(full.rfind(" "), full.rfind("\t"))
    return full[:i], full[i:]


def training_pair(history: Sequence[Event], cwd: Optional[str], cmd: str) -> Dict[str, str]:
    return {"prompt": build_context(history, cwd, None) + "$", "completion": " " + cmd + "\n"}


def build_prompt(history: Sequence[Event], cwd: Optional[str], git: Optional[str], buffer: str) -> str:
    """Human-readable full prompt (used for smoke tests)."""
    return build_context(history, cwd, git) + "$ " + buffer


_TRAILING = re.compile(r"\s+#\s*exit \d+\s*$")


def available() -> bool:
    try:
        import mlx_lm  # noqa: F401
        return True
    except Exception:
        return False


class LLM:
    def __init__(self, model_id: str, adapter: Optional[str] = None):
        os.environ.setdefault("TOKENIZERS_PARALLELISM", "false")
        from mlx_lm import load

        if adapter and not Path(adapter, "adapters.safetensors").exists():
            adapter = None
        self.model, self.tokenizer = load(model_id, adapter_path=adapter)
        self.model_id, self.adapter = model_id, adapter
        self.close = lambda: None
        self.lock = threading.Lock()
        self._by_first: Optional[Dict[str, List[Tuple[int, str]]]] = None

    # ---------------------------------------------------------- token healing
    def _index(self, vocab_size: int) -> Dict[str, List[Tuple[int, str]]]:
        if self._by_first is None:
            hf = getattr(self.tokenizer, "_tokenizer", self.tokenizer)
            n = min(vocab_size, len(hf))
            strs = hf.batch_decode([[i] for i in range(n)])
            idx: Dict[str, List[Tuple[int, str]]] = {}
            for i, s in enumerate(strs):
                if s and "�" not in s:
                    idx.setdefault(s[0], []).append((i, s))
            self._by_first = idx
        return self._by_first

    def _healer(self, prompt_len: int, frag: str):
        import mlx.core as mx
        import numpy as np

        def proc(tokens, logits):
            gen = tokens[prompt_len:].tolist() if tokens.size > prompt_len else []
            done = self.tokenizer.decode(gen) if gen else ""
            if len(done) >= len(frag):
                return logits
            rem = frag[len(done):]
            V = logits.shape[-1]
            allowed = [i for i, s in self._index(V).get(rem[0], ()) if s.startswith(rem) or rem.startswith(s)]
            if not allowed:
                return logits
            mask = np.full((V,), -1e9, dtype=np.float32)
            mask[allowed] = 0.0
            return logits + mx.array(mask)

        return proc

    # -------------------------------------------------------------- generate
    def complete(self, context: str, buffer: str, max_tokens: int = 48) -> Tuple[Optional[str], float]:
        """Greedy continuation of the current command line. Returns (full command, mean logprob)."""
        from mlx_lm import stream_generate

        head, frag = split_buffer(buffer)
        ids = self.tokenizer.encode(context + head)
        text, lps, out_ids = "", [], []
        with self.lock:
            for r in stream_generate(self.model, self.tokenizer, ids, max_tokens=max_tokens,
                                     logits_processors=[self._healer(len(ids), frag)]):
                try:
                    lps.append(float(r.logprobs[r.token].item()))
                except Exception:
                    pass
                # decode ourselves: the streaming detokenizer drops the first token's leading space
                out_ids.append(r.token)
                text = self.tokenizer.decode(out_ids)
                if "\n" in text:
                    text = text.split("\n", 1)[0]
                    break
        mean_lp = sum(lps) / len(lps) if lps else -10.0
        mean_lp = -10.0 if math.isnan(mean_lp) else max(mean_lp, -10.0)
        if not text.startswith(frag):
            return None, mean_lp
        cmd = _TRAILING.sub("", buffer + text[len(frag):]).rstrip()
        return cmd, mean_lp

    def predict(self, history: Sequence[Event], cwd: Optional[str], git: Optional[str], buffer: str,
                max_tokens: int = 48) -> Tuple[Optional[str], float]:
        cmd, lp = self.complete(build_context(history, cwd, git), buffer, max_tokens)
        if not cmd or not cmd.strip() or cmd == buffer or cmd.lstrip().startswith(("#", "$")):
            return None, lp  # comment lines / prompt echoes are not commands
        return cmd, lp
