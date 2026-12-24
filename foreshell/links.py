"""Connections: "after WHEN, suggest THEN", with template variables and a score.

    mkdir {dir}                        ->  cd {dir}
    git clone {host}/{user}/{repo}.git ->  cd {repo}
    git add ...                        ->  git commit -m "{message}"

Template syntax
    {name}      one argument, or part of one (``v{major}.{minor}``)
    {name...}   one or more arguments
    ...         anything or nothing, not captured (its own word, WHEN only)
    {message}   in THEN: a commit message written from the staged files
    {{x}}       a literal {x}

The score (0-100) competes with foreshell's own confidence, in percent: the
highest one wins the ghost text. 0 means "never suggest this here".

User connections live in ~/.foreshell/connections.json, which is safe to edit by
hand. Learned ones are derived from history; editing one saves a user copy.
"""
from __future__ import annotations

import json
import os
import re
import shlex
from collections import Counter
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Tuple

from . import shellparse as sp
from .store import is_sensitive, is_usable

DEFAULT_SCORE = 90
ANY = "..."
_VAR = re.compile(r"\{\{(.*?)\}\}|(?<!\$)\{([A-Za-z_][A-Za-z0-9_]*)(\.\.\.)?\}")


class LinkError(ValueError):
    """A connection the user wrote that can't work; the message says why."""


@dataclass
class Link:
    id: int
    when: str
    then: str
    score: int = DEFAULT_SCORE


# ---------------------------------------------------------------------------
# Matching
# ---------------------------------------------------------------------------
def variables(tmpl: str) -> List[str]:
    return [m.group(2) for m in _VAR.finditer(tmpl) if m.group(2)]


def _word_regex(value: str, seen: Dict[str, int], groups: List[str]) -> "re.Pattern[str]":
    out, last = [], 0
    for m in _VAR.finditer(value):
        out.append(re.escape(value[last:m.start()]))
        last = m.end()
        if not m.group(2):
            out.append(re.escape("{" + m.group(1) + "}"))
        elif m.group(2) in seen:
            out.append(f"(?P={m.group(2)})")
        else:
            seen[m.group(2)] = 1
            groups.append(m.group(2))
            out.append(f"(?P<{m.group(2)}>[^/]+?)")
    out.append(re.escape(value[last:]))
    return re.compile("".join(out) + r"\Z", re.S)


def _match_tokens(pat: List[sp.Tok], toks: List[sp.Tok], cmd: str) -> Optional[Dict[str, Tuple[str, str]]]:
    """Backtracking match. Values are (unquoted value, raw text or '' if part of a word)."""

    def walk(i: int, j: int, env: Dict[str, Tuple[str, str]]) -> Optional[Dict[str, Tuple[str, str]]]:
        if i == len(pat):
            return env if j == len(toks) else None
        p = pat[i]
        if p.value == ANY and not p.quote:
            for k in range(j, len(toks) + 1):
                r = walk(i + 1, k, env)
                if r is not None:
                    return r
            return None
        whole = _VAR.fullmatch(p.value)
        if whole and whole.group(2):
            name, many = whole.group(2), bool(whole.group(3))
            for k in range(j + 1, len(toks) + 1 if many else min(j + 1, len(toks)) + 1):
                part = toks[j:k]
                if any(t.op for t in part) or (not many and part[0].value.startswith("-")):
                    return None
                val = (" ".join(t.value for t in part), cmd[part[0].start:part[-1].end])
                if name in env and env[name][0] != val[0]:
                    continue
                r = walk(i + 1, k, {**env, name: val})
                if r is not None:
                    return r
            return None
        if j >= len(toks) or toks[j].op != p.op:
            return None
        if not _VAR.search(p.value):
            return walk(i + 1, j + 1, env) if p.value == toks[j].value else None
        groups: List[str] = []
        m = _word_regex(p.value, {}, groups).match(toks[j].value)
        if not m:
            return None
        new = dict(env)
        for g in groups:
            if g in new and new[g][0] != m.group(g):
                return None
            new[g] = (m.group(g), "")
        return walk(i + 1, j + 1, new)

    return walk(0, 0, {})


def match(when: str, cmd: str, strict: bool = False) -> Optional[Dict[str, Tuple[str, str]]]:
    """Bind WHEN's variables against a command, or None if it doesn't match."""
    pat, toks = sp.lex(when), sp.lex(cmd)
    if not pat or not toks:
        return None
    env = _match_tokens(pat, toks, cmd)
    if env is None and not strict:
        # `mkdir {a}` should also match `mkdir -p x`: ignore flags WHEN doesn't mention
        known = {t.value for t in pat}
        slim = [t for t in toks if t.op or not t.value.startswith("-") or t.value in known]
        if len(slim) != len(toks):
            env = _match_tokens(pat, slim, cmd)
    return env


def fill(then: str, env: Dict[str, Tuple[str, str]], msg_fn: Optional[Callable[[], Optional[str]]] = None) -> Optional[str]:
    """Substitute variables, quoting each value for the place it lands in."""
    out: List[str] = []
    last, quote, i = 0, "", 0
    spans = {m.start(): m for m in _VAR.finditer(then)}
    while i < len(then):
        m = spans.get(i)
        if m is None:
            ch = then[i]
            if ch == "\\" and quote != "'":
                i += 2
                continue
            if ch in "\"'" and (not quote or quote == ch):
                quote = "" if quote else ch
            i += 1
            continue
        out.append(then[last:i])
        i = last = m.end()
        if not m.group(2):
            out.append("{" + m.group(1) + "}")
            continue
        name = m.group(2)
        if name in env:
            value, raw = env[name]
        elif name == "message" and msg_fn is not None:
            value, raw = msg_fn() or "", ""
        else:
            return None
        if not value:
            return None
        if quote == '"':
            out.append(re.sub(r'(["\\$`])', r"\\\1", value))
        elif quote == "'":
            out.append(value.replace("'", "'\\''"))
        else:
            out.append(raw or shlex.quote(value))
    out.append(then[last:])
    return "".join(out)


def suggest(when: str, then: str, prev: str, msg_fn=None) -> Optional[str]:
    env = match(when, prev)
    return None if env is None else fill(then, env, msg_fn)


# ---------------------------------------------------------------------------
# Validation + storage
# ---------------------------------------------------------------------------
def validate(when: Any, then: Any, score: Any) -> Tuple[str, str, int]:
    if not isinstance(when, str) or not isinstance(then, str) or not when.strip() or not then.strip():
        raise LinkError("Both commands are needed.")
    when, then = when.strip(), then.strip()
    if "\n" in when or "\n" in then or max(len(when), len(then)) > 400:
        raise LinkError("Each command must be a single line under 400 characters.")
    if is_sensitive(when) or is_sensitive(then):
        raise LinkError("That looks like it contains a password or token, so it wasn't saved.")
    if isinstance(score, bool) or not isinstance(score, (int, float)) or not 0 <= score <= 100:
        raise LinkError("The score must be a number from 0 to 100.")
    first = sp.lex(when)
    if not first or first[0].value == ANY or _VAR.fullmatch(first[0].value):
        raise LinkError("The first command must start with a program name, like mkdir.")
    for m in _VAR.finditer(when):
        if m.group(3) and not any(t.value == m.group(0) for t in first):
            raise LinkError(f"{m.group(0)} must be a separate word.")
    missing = [v for v in variables(then) if v not in variables(when) and v != "message"]
    if missing:
        raise LinkError(f"{{{missing[0]}}} is used in the second command but not in the first.")
    if any(t.value == ANY for t in sp.lex(then)):
        raise LinkError("... only works in the first command. Name it, like {files...}, to reuse it.")
    return when, then, int(round(score))


class Links:
    """The user's connections. Re-reads the file when it changes on disk."""

    def __init__(self, path: Path):
        self.path = path
        self.items: List[Link] = []
        self.error: Optional[str] = None
        self._sig: Any = None
        self.refresh()

    def _stat(self) -> Any:
        try:
            st = os.stat(self.path)
            return st.st_mtime_ns, st.st_size, st.st_ino
        except OSError:
            return None

    def refresh(self) -> None:
        sig = self._stat()
        if sig == self._sig and sig is not None:
            return
        self._sig = sig
        if sig is None:
            self.items, self.error = [], None
            return
        try:
            rows = json.loads(self.path.read_text())
            items = []
            for n, r in enumerate(rows, 1):
                when, then, score = validate(r.get("when"), r.get("then"), r.get("score", DEFAULT_SCORE))
                items.append(Link(int(r.get("id", n)), when, then, score))
            if len({x.id for x in items}) != len(items):
                items = [Link(n, x.when, x.then, x.score) for n, x in enumerate(items, 1)]
            self.items, self.error = items, None
        except (OSError, ValueError, TypeError, AttributeError) as e:
            self.error = f"{self.path.name}: {e}"  # keep the last good set

    def _save(self) -> None:
        tmp = self.path.with_suffix(".tmp")
        tmp.write_text(json.dumps([asdict(x) for x in self.items], indent=2) + "\n")
        os.chmod(tmp, 0o600)
        tmp.replace(self.path)
        self._sig = self._stat()

    def _writable(self) -> None:
        self.refresh()
        if self.error:
            raise LinkError(f"Fix the file first, so nothing in it is lost. {self.error}")

    def get(self, link_id: int) -> Link:
        for x in self.items:
            if x.id == link_id:
                return x
        raise LinkError(f"There is no connection {link_id}.")

    def put(self, when: str, then: str, score: Any = DEFAULT_SCORE, link_id: Optional[int] = None) -> Link:
        """Add a connection, or update one. The same pair is never stored twice."""
        self._writable()
        when, then, score = validate(when, then, score)
        same = next((x for x in self.items if (x.when, x.then) == (when, then)), None)
        if link_id is not None:
            link = self.get(link_id)
            if same is not None and same is not link:
                raise LinkError("You already have that connection.")
            link.when, link.then, link.score = when, then, score
        elif same is not None:
            link = same
            link.score = score
        else:
            link = Link(max((x.id for x in self.items), default=0) + 1, when, then, score)
            self.items.append(link)
        self._save()
        return link

    def remove(self, link_id: int) -> Link:
        self._writable()
        link = self.get(link_id)
        self.items.remove(link)
        self._save()
        return link

    def after(self, prev: Optional[str], msg_fn=None) -> List[Tuple[str, Link]]:
        """Concrete suggestions for the command that just ran."""
        out = []
        for link in self.items if prev else []:
            cmd = suggest(link.when, link.then, prev, msg_fn)
            if cmd and is_usable(cmd):
                out.append((cmd, link))
        return out


# ---------------------------------------------------------------------------
# Learned connections, written in the same syntax
# ---------------------------------------------------------------------------
def _esc(s: str) -> str:
    return _VAR.sub(lambda m: "{" + m.group(0) + "}" if m.group(2) else m.group(0), s)


def generalize(prev: str, cmd: str) -> Tuple[str, str]:
    """('git checkout -b x', 'git push origin x') -> ('git checkout -b {a}', 'git push origin {a}')"""
    ptoks, ctoks = sp.lex(prev), sp.lex(cmd)
    if any(t.op for t in ptoks):
        when, names = _esc(prev), {}
    else:
        n_head = len(sp.head(prev).split())
        reused = {t.value for t in ctoks[1:] if not t.op and len(t.value) > 1 and not t.value.startswith("-")}
        names, parts, seen_head = {}, [], 0
        for t in ptoks:
            if t.value.startswith("-") or seen_head < n_head:
                parts.append(_esc(t.raw(prev)))
                seen_head += not t.value.startswith("-")
            elif t.value in reused:
                names.setdefault(t.value, "abcdefghijklmnopqrstuvwxyz"[min(len(names), 25)])
                parts.append("{" + names[t.value] + "}")
            elif parts[-1] != ANY:
                parts.append(ANY)
        when = " ".join(parts)
    out, last = [], 0
    msgs = {t.start for t in sp.message_tokens(cmd)}
    for i, t in enumerate(ctoks):
        if i == 0 or t.op:
            continue
        if t.start in msgs:
            q = t.quote or '"'
            rep = f"{q}{{message}}{q}"
        elif t.value in names:
            rep = "{" + names[t.value] + "}"
        else:
            continue
        out += [_esc(cmd[last:t.start]), rep]
        last = t.end
    out.append(_esc(cmd[last:]))
    return when, "".join(out)


def learned(transitions: Iterable[Tuple[str, str, int]], min_count: int = 2) -> List[Dict[str, Any]]:
    """Connections foreshell picked up itself. Score = how often THEN follows that kind of command."""
    pairs: Counter = Counter()
    totals: Counter = Counter()
    heads: Dict[Tuple[str, str], str] = {}
    examples: Dict[Tuple[str, str], str] = {}
    for prev, cmd, k in transitions:
        hd = sp.head(prev)
        if not hd or not sp.lex(cmd):
            continue
        key = generalize(prev, cmd)
        pairs[key] += k
        totals[hd] += k
        heads[key] = hd
        examples[key] = prev
    out = [
        {"when": w, "then": t, "count": k, "score": round(100 * k / totals[heads[(w, t)]]),
         "example": examples[(w, t)]}
        for (w, t), k in pairs.items() if k >= min_count
    ]
    out.sort(key=lambda r: (-r["count"] * r["score"], r["when"], r["then"]))
    return out
