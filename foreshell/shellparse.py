"""Tiny shell lexer that keeps character spans.

We need spans (not just shlex tokens) so that learned templates can splice
arguments from the previous command into the next one while preserving the
user's own quoting, e.g. ``mkdir "my dir"`` -> ``cd "my dir"``.
"""
from __future__ import annotations

import re
from dataclasses import dataclass
from typing import List, Optional

_OP_CHARS = "|&;<>()"
_OPS = ("&&", "||", ";;", "|&", ">>", "<<", "&>", "|", "&", ";", ">", "<", "(", ")")

# Tools whose first positional argument is a sub-command worth keeping in the
# command "head" (``git commit`` vs ``git push`` behave very differently).
SUBCOMMAND_TOOLS = frozenset(
    """git docker docker-compose podman kubectl helm npm pnpm yarn bun deno cargo
    rustup brew go pip pip3 uv uvx poetry pipx conda mamba gh glab terraform
    tofu make just systemctl launchctl xcrun swift gcloud aws az firebase
    wrangler flutter dart pod fastlane heroku vercel netlify supabase mix rails
    bundle rake dotnet mvn gradle ./gradlew nx turbo apt apt-get dnf yum pacman
    port nix ollama tmux jj hg svn ansible vagrant minikube kind k9s cmake
    xcodebuild security defaults diskutil""".split()
)

_ENV_ASSIGN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
_PREFIX_WORDS = frozenset({"sudo", "time", "nohup", "command", "builtin", "exec", "noglob", "env"})


@dataclass
class Tok:
    value: str  # unquoted value
    start: int  # span in the raw string
    end: int
    quote: str = ""  # first quote character used inside the token ('' if none)
    op: bool = False

    def raw(self, s: str) -> str:
        return s[self.start : self.end]


def lex(s: str) -> List[Tok]:
    toks: List[Tok] = []
    i, n = 0, len(s)
    while i < n:
        c = s[i]
        if c.isspace():
            i += 1
            continue
        if c == "#" and (i == 0 or s[i - 1].isspace()):
            break  # comment
        if c in _OP_CHARS:
            op = next((o for o in _OPS if s.startswith(o, i)), c)
            toks.append(Tok(op, i, i + len(op), "", True))
            i += len(op)
            continue
        start, buf, quote = i, [], ""
        while i < n:
            c = s[i]
            if c.isspace() or c in _OP_CHARS:
                break
            if c == "'":
                j = s.find("'", i + 1)
                j = n if j < 0 else j
                buf.append(s[i + 1 : j])
                quote = quote or "'"
                i = j + 1
            elif c == '"':
                i += 1
                while i < n and s[i] != '"':
                    if s[i] == "\\" and i + 1 < n and s[i + 1] in '"\\$`':
                        buf.append(s[i + 1])
                        i += 2
                    else:
                        buf.append(s[i])
                        i += 1
                i += 1
                quote = quote or '"'
            elif c == "\\" and i + 1 < n:
                buf.append(s[i + 1])
                i += 2
            else:
                buf.append(c)
                i += 1
        toks.append(Tok("".join(buf), start, min(i, n), quote))
    return toks


def words(s: str) -> List[Tok]:
    """All non-operator tokens of the command line."""
    return [t for t in lex(s) if not t.op]


def first_simple_command(s: str) -> List[Tok]:
    out: List[Tok] = []
    for t in lex(s):
        if t.op:
            if out:
                break
            continue
        out.append(t)
    return out


def head(s: str) -> str:
    """The command 'verb': program plus sub-command for multi-level tools."""
    ws = [t.value for t in first_simple_command(s)]
    i = 0
    while i < len(ws) and (_ENV_ASSIGN.match(ws[i]) or ws[i] in _PREFIX_WORDS):
        i += 1
    if i >= len(ws):
        return ""
    prog = ws[i]
    if prog in SUBCOMMAND_TOOLS:
        j = i + 1
        while j < len(ws):
            w = ws[j]
            if w.startswith("-"):
                # `git -C path status`: skip the option's value too
                if w in ("-C", "-c", "--git-dir", "--work-tree", "-f", "--file", "-n", "--namespace", "--context"):
                    j += 1
                j += 1
                continue
            return f"{prog} {w}"
        return prog
    return prog


# ---------------------------------------------------------------------------
# Templates: abstract the next command relative to the previous one.
#
# Slots are written as \x00name\x00 inside the template string:
#   \x00last\x00  -> previous command's last argument (raw, keeps quoting)
#   \x00p3\x00    -> previous command's 3rd word
#   \x00msg"\x00  -> a free-text message (commit message) quoted with "
# ---------------------------------------------------------------------------
SLOT = "\x00"
_SLOT_RE = re.compile("\x00([^\x00]*)\x00")
_MSG_FLAGS = frozenset({"-m", "--message", "-am", "-sm", "-asm"})


def _is_msg_token(toks: List[Tok], idx: int) -> bool:
    if idx == 0:
        return False
    prev = toks[idx - 1]
    return (not prev.op) and prev.value in _MSG_FLAGS


def message_tokens(s: str) -> List[Tok]:
    toks = lex(s)
    return [t for i, t in enumerate(toks) if not t.op and _is_msg_token(toks, i)]


def abstract(next_cmd: str, prev_cmd: str) -> str:
    """Turn ``next_cmd`` into a template whose arguments may point into ``prev_cmd``."""
    pw = words(prev_cmd)
    pvals = [t.value for t in pw]
    toks = lex(next_cmd)
    out: List[str] = []
    last = 0
    first_word_seen = False
    for idx, t in enumerate(toks):
        if t.op:
            continue
        if not first_word_seen:
            first_word_seen = True
            continue  # never abstract the program name
        slot: Optional[str] = None
        if _is_msg_token(toks, idx):
            q = next_cmd[t.start] if next_cmd[t.start] in "\"'" else ""
            slot = "msg" + q
        elif len(t.value) > 1 and not t.value.startswith("-") and len(pvals) > 1:
            if t.value == pvals[-1]:
                slot = "last"
            elif t.value in pvals[1:]:
                slot = "p%d" % pvals.index(t.value, 1)
        if slot:
            out.append(next_cmd[last : t.start].replace(SLOT, ""))
            out.append(SLOT + slot + SLOT)
            last = t.end
    out.append(next_cmd[last:].replace(SLOT, ""))
    return "".join(out)


def template_slots(tmpl: str) -> List[str]:
    return _SLOT_RE.findall(tmpl)


def quote_msg(msg: str, q: str) -> str:
    if q == "'":
        return "'" + msg.replace("'", "'\\''") + "'"
    if q == '"' or " " in msg:
        return '"' + re.sub(r'(["\\$`])', r"\\\1", msg) + '"'
    return msg


def instantiate(tmpl: str, prev_cmd: str, msg_fn=None) -> Optional[str]:
    """Fill a template from the previous command. Returns None if impossible."""
    if SLOT not in tmpl:
        return tmpl
    pw = words(prev_cmd)
    failed = False

    def rep(m: "re.Match[str]") -> str:
        nonlocal failed
        name = m.group(1)
        if name == "last":
            if len(pw) > 1:
                return pw[-1].raw(prev_cmd)
        elif name.startswith("p") and name[1:].isdigit():
            i = int(name[1:])
            if i < len(pw):
                return pw[i].raw(prev_cmd)
        elif name.startswith("msg") and msg_fn is not None:
            msg = msg_fn()
            if msg:
                return quote_msg(msg, name[3:])
        failed = True
        return ""

    out = _SLOT_RE.sub(rep, tmpl)
    return None if failed else out
