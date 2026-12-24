"""Local event log (SQLite) + shell history importers + secret filtering.

Nothing here ever leaves the machine.
"""
from __future__ import annotations

import os
import re
import sqlite3
import threading
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable, List, Optional, Tuple


@dataclass
class Event:
    ts: float
    session: str
    cwd: Optional[str]
    cmd: str
    exit: Optional[int] = 0
    duration_ms: Optional[int] = None
    source: str = "live"


_SECRET_PATTERNS = [
    r"(?i)\b[\w-]*(api[_-]?key|token|secret|passw(or)?d|passwd|private[_-]?key|access[_-]?key|credential)s?[\w-]*\s*[=:]\s*\S+",
    r"(?i)--(password|passwd|token|secret|api-key)[= ]\S+",
    r"(?i)\bbearer\s+[a-z0-9._~+/=-]{12,}",
    r"(?i)\bauthorization:\s*\S+",
    r"\b(sk|pk|rk)[-_][A-Za-z0-9_-]{16,}",
    r"\bgh[pousr]_[A-Za-z0-9]{20,}",
    r"\bgithub_pat_[A-Za-z0-9_]{20,}",
    r"\bxox[abprs]-[A-Za-z0-9-]{10,}",
    r"\bAKIA[0-9A-Z]{16}\b",
    r"\bAIza[0-9A-Za-z_-]{30,}",
    r"-----BEGIN [A-Z ]*PRIVATE KEY",
    r"://[^/\s:@]+:[^/\s@]+@",  # credentials embedded in a URL
    r"\b(ASIA|AROA)[0-9A-Z]{16}\b",
    r"\b(glpat|npm|hf|pypi|dop_v1|shpat|sq0atp)[-_][A-Za-z0-9_-]{16,}",
    r"\bSG\.[A-Za-z0-9_-]{16,}",
    r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.",  # JWT
    r"(?i)\b\w*(_pass|_pwd|passphrase)\s*=\s*\S+",
    r"(?i)--(pass|passphrase|proxy-password|http-password|auth-token|access-token|secret-key|client-secret)[= ]\S+",
    r"(?i)\b(password|passwd|secret|token|api[_-]?key|access[_-]?key|_authtoken)\s+(?=\S*\d)[^\s/.-][^\s/]{11,}",
    # short password flags, only for programs where the flag means that
    r"\b(mysql\w*|mariadb[\w-]*|mycli)\b[^|;&]*\s-p[^\s]+",
    r"\baws\s+configure\s+set\s+\S*(secret|token|access_key)\S*\s+\S+",
    r"\bsshpass\b[^|;&]*\s-p",
    r"\b(docker|podman|nerdctl|helm|oc|az|buildah|skopeo|crane)\b[^|;&]*\blogin\b[^|;&]*\s-p[= ]?\S+",
    r"\b(mongo|mongosh|mongodump|mongorestore)\b[^|;&]*\s-p[= ]?\S+",
    r"\bredis-cli\b[^|;&]*\s(-a|--pass)[= ]?\S+",
    r"\bldap\w+\b[^|;&]*\s-w[= ]?\S+",
    r"\b(curl|wget)\b[^|;&]*\s(-[a-zA-Z]*[uU]|--user|--proxy-user)[= ]?[\"']?[^\s:\"']+:[^\s\"']+",
    r"\b(http|https|xh)\b[^|;&]*\s(-a|--auth)[= ]?[\"']?[^\s:\"']+:[^\s\"']+",
    r"\bsmbclient\b[^|;&]*%\S+",
    r"\bopenssl\b[^|;&]*\bpass:\S+",
    r"\b(zip|unzip)\b[^|;&]*\s-P[= ]?\S+",
    r"\b7z\w*\b[^|;&]*\s-p\S+",
    r"\bsecurity\b[^|;&]*(-password\b|unlock-keychain)[^|;&]*\s-[pw][= ]?\S+",
    r"\bvault\s+login\s+(?!-)\S+",
    r"\bgh\s+secret\s+set\b[^|;&]*\s(-b|--body)[= ]?\S+",
    r"\becho\b[^|;&]*\|\s*sudo\s+-S",
]
_SECRET_RE = re.compile(
    "|".join(f"(?i:{p[4:]})" if p.startswith("(?i)") else f"(?:{p})" for p in _SECRET_PATTERNS)
)


def is_sensitive(cmd: str) -> bool:
    return bool(_SECRET_RE.search(cmd))


def is_usable(cmd: str) -> bool:
    """Commands we learn from / suggest: single line, not private, not secret."""
    if not cmd or not cmd.strip() or cmd[0] == " " or "\n" in cmd:
        return False
    if len(cmd) > 400:
        return False
    return not is_sensitive(cmd)


SCHEMA = """
CREATE TABLE IF NOT EXISTS events(
    id INTEGER PRIMARY KEY,
    ts REAL NOT NULL,
    session TEXT,
    cwd TEXT,
    cmd TEXT NOT NULL,
    exit INTEGER,
    duration_ms INTEGER,
    source TEXT NOT NULL DEFAULT 'live'
);
CREATE INDEX IF NOT EXISTS events_ts ON events(ts);
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value REAL);
-- One row per command run while foreshell was active: did it help? No command text.
CREATE TABLE IF NOT EXISTS usage(
    id INTEGER PRIMARY KEY,
    ts REAL NOT NULL,
    cmd_len INTEGER NOT NULL,
    shown INTEGER NOT NULL,     -- a next command was offered on the empty prompt
    was_right INTEGER NOT NULL, -- ... and it is what ran
    accepted INTEGER NOT NULL,  -- a suggestion was accepted with a key
    saved INTEGER NOT NULL,     -- characters that didn't have to be typed
    source TEXT                 -- what the accepted suggestion came from
);
"""


class Store:
    def __init__(self, path: Path):
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        self._lock = threading.Lock()
        self.db = sqlite3.connect(str(path), check_same_thread=False, isolation_level=None)
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.execute("PRAGMA secure_delete=ON")  # deleted means gone from the file
        self.db.executescript(SCHEMA)
        try:
            os.chmod(path, 0o600)
        except OSError:
            pass

    def add(self, ev: Event) -> None:
        with self._lock:
            self.db.execute(
                "INSERT INTO events(ts, session, cwd, cmd, exit, duration_ms, source) VALUES (?,?,?,?,?,?,?)",
                (ev.ts, ev.session, ev.cwd, ev.cmd, ev.exit, ev.duration_ms, ev.source),
            )

    def add_many(self, evs: Iterable[Event]) -> int:
        rows = [(e.ts, e.session, e.cwd, e.cmd, e.exit, e.duration_ms, e.source) for e in evs]
        with self._lock:
            self.db.execute("BEGIN")
            self.db.executemany(
                "INSERT INTO events(ts, session, cwd, cmd, exit, duration_ms, source) VALUES (?,?,?,?,?,?,?)", rows
            )
            self.db.execute("COMMIT")
        return len(rows)

    def all(self) -> List[Event]:
        with self._lock:
            cur = self.db.execute(
                "SELECT ts, session, cwd, cmd, exit, duration_ms, source FROM events ORDER BY ts, id"
            )
            return [Event(*row) for row in cur]

    def count(self, source: Optional[str] = None) -> int:
        with self._lock:
            if source:
                return self.db.execute("SELECT COUNT(*) FROM events WHERE source=?", (source,)).fetchone()[0]
            return self.db.execute("SELECT COUNT(*) FROM events").fetchone()[0]

    def first_live_ts(self) -> Optional[float]:
        with self._lock:
            return self.db.execute("SELECT MIN(ts) FROM events WHERE source='live'").fetchone()[0]

    def delete_source(self, source: str) -> None:
        with self._lock:
            self.db.execute("DELETE FROM events WHERE source=?", (source,))

    def forget(self, pattern: str) -> int:
        """Delete events whose command contains ``pattern``."""
        with self._lock:
            n = self.db.execute("DELETE FROM events WHERE instr(cmd, ?) > 0", (pattern,)).rowcount
        self._flush()
        return n

    def _flush(self) -> None:
        """Fold the write-ahead log into the database so deleted text doesn't linger there."""
        with self._lock:
            try:
                self.db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchall()
            except sqlite3.OperationalError:
                pass  # another process is reading; the next checkpoint does it

    def mark(self, value: Optional[float] = None) -> Optional[float]:
        """How far into the shell's history file we've read. Only newer entries are picked up,
        so what the user told us to forget doesn't come back."""
        with self._lock:
            if value is not None:
                self.db.execute("INSERT OR REPLACE INTO meta VALUES ('history_mark', ?)", (value,))
                return value
            row = self.db.execute("SELECT value FROM meta WHERE key='history_mark'").fetchone()
            if row:
                return row[0]
            return self.db.execute("SELECT MAX(ts) FROM events WHERE source='import'").fetchone()[0]

    def since(self, ts: float) -> List[Event]:
        with self._lock:
            return [Event(*r) for r in self.db.execute(
                "SELECT ts, session, cwd, cmd, exit, duration_ms, source FROM events WHERE ts >= ? ORDER BY ts, id", (ts,))]

    def drop_from_file(self, cmd: str, start: float) -> None:
        """A long command shows up in the history file before it finishes here: keep one copy."""
        with self._lock:
            self.db.execute("DELETE FROM events WHERE source='file' AND cmd=? AND ABS(ts - ?) < 10", (cmd, start))

    def purge_sensitive(self) -> int:
        """Remove commands an older, weaker secret filter let through."""
        with self._lock:
            ids = [(i,) for i, cmd in self.db.execute("SELECT id, cmd FROM events") if is_sensitive(cmd)]
            if ids:
                self.db.executemany("DELETE FROM events WHERE id=?", ids)
        if ids:
            self._flush()
        return len(ids)

    def add_usage(self, ts: float, cmd_len: int, shown: bool, right: bool, accepted: bool, saved: int,
                  source: Optional[str]) -> None:
        with self._lock:
            self.db.execute(
                "INSERT INTO usage(ts, cmd_len, shown, was_right, accepted, saved, source) VALUES (?,?,?,?,?,?,?)",
                (ts, cmd_len, int(shown), int(right), int(accepted), saved, source),
            )

    def usage(self) -> List[Tuple]:
        with self._lock:
            return self.db.execute(
                "SELECT ts, cmd_len, shown, was_right, accepted, saved, source FROM usage ORDER BY ts"
            ).fetchall()


# ---------------------------------------------------------------------------
# History importers
# ---------------------------------------------------------------------------
_ZSH_EXT = re.compile(r"^: (\d+):(\d+);(.*)$", re.S)


def _unmetafy(raw: bytes) -> bytes:
    """zsh stores bytes >= 0x80 'metafied': 0x83 followed by (byte ^ 0x20)."""
    if b"\x83" not in raw:
        return raw
    out = bytearray()
    it = iter(raw)
    for b in it:
        if b == 0x83:
            nb = next(it, None)
            if nb is None:
                break
            out.append(nb ^ 0x20)
        else:
            out.append(b)
    return bytes(out)


def read_zsh_history(path: Path) -> List[Tuple[Optional[float], int, str]]:
    """Returns (timestamp|None, duration_s, command) tuples in file order."""
    text = _unmetafy(path.read_bytes()).decode("utf-8", "replace")
    entries: List[Tuple[Optional[float], int, str]] = []
    cur: Optional[List] = None
    for line in text.split("\n"):
        if cur is not None and cur[2].endswith("\\"):
            cur[2] = cur[2][:-1] + "\n" + line  # multi-line command continuation
            continue
        if cur is not None:
            entries.append((cur[0], cur[1], cur[2]))
            cur = None
        if not line:
            continue
        m = _ZSH_EXT.match(line)
        if m:
            cur = [float(m.group(1)), int(m.group(2)), m.group(3)]
        else:
            cur = [None, 0, line]
    if cur is not None:
        entries.append((cur[0], cur[1], cur[2]))
    return entries


def read_bash_history(path: Path) -> List[Tuple[Optional[float], int, str]]:
    text = path.read_bytes().decode("utf-8", "replace")
    entries: List[Tuple[Optional[float], int, str]] = []
    ts: Optional[float] = None
    for line in text.split("\n"):
        if re.match(r"^#\d{9,}$", line):  # HISTTIMEFORMAT timestamps
            ts = float(line[1:])
            continue
        if line:
            entries.append((ts, 0, line))
            ts = None
    return entries


def history_to_events(
    entries: List[Tuple[Optional[float], int, str]],
    *,
    before: Optional[float] = None,
    session_gap: float = 20 * 60,
    fallback_end: Optional[float] = None,
    tag: str = "import",
) -> List[Event]:
    """Assign timestamps/sessions to raw history entries."""
    if not entries:
        return []
    end = fallback_end or 0.0
    n = len(entries)
    events: List[Event] = []
    last_ts: Optional[float] = None
    session_no = 0
    for i, (ts, dur, cmd) in enumerate(entries):
        if ts is None:
            ts = (last_ts + 1) if last_ts is not None else end - (n - i) * 60
        if before is not None and ts >= before:
            continue
        if last_ts is None or ts - last_ts > session_gap:
            session_no += 1
        last_ts = ts
        if not is_usable(cmd):
            continue
        events.append(Event(ts, f"{tag}-{session_no}", None, cmd, None, dur * 1000 if dur else None, tag))
    return events


def new_in_files(store: Store, now: float) -> List[Event]:
    """Commands in the shells' own history files that foreshell didn't see being run."""
    mark = store.mark()
    if mark is None:
        store.mark(now)
        return []
    known: dict = {}
    for e in store.since(mark - 7200):
        known.setdefault(e.cmd, []).append(e)
    found: List[Event] = []
    for kind, path in default_history_files():
        entries = read_zsh_history(path) if kind == "zsh" else read_bash_history(path)
        # Without timestamps there's no telling what's new. The last minute may still be running.
        fresh = [x for x in entries if x[0] is not None and mark < x[0] <= now - 60]
        for e in history_to_events(fresh, tag=f"file-{int(mark)}"):
            e.source = "file"
            if not any(e.ts - 10 <= k.ts <= e.ts + ((k.duration_ms or 0) / 1000 + 10 if k.duration_ms else 3600)
                       for k in known.get(e.cmd, [])):
                found.append(e)
    store.mark(max(mark, now - 60))
    found.sort(key=lambda e: e.ts)
    return found


def default_history_files() -> List[Tuple[str, Path]]:
    home = Path.home()
    out: List[Tuple[str, Path]] = []
    zh = Path(os.environ.get("HISTFILE", "")) if os.environ.get("HISTFILE") else None
    for kind, p in (("zsh", zh), ("zsh", home / ".zsh_history"), ("bash", home / ".bash_history")):
        if p and p.is_file() and all(p != q for _, q in out):
            if kind == "zsh" and p.name.endswith("bash_history"):
                kind = "bash"
            out.append((kind, p))
    return out
