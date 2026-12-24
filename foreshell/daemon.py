"""Background daemon: keeps the model hot and answers shells over a Unix socket.

Wire protocol (one request per line, fields separated by \\x1f, newlines inside
fields encoded as \\x1e):

    R <sid> <exit> <duration_ms> <cwd> <cmd>   record an executed command (no reply)
    P <sid> <reqid> <cwd> <buffer>             predict; reply "S <reqid> <suggestion> <list mode> <option>..."
                                               (a 2nd "S" may follow when the LLM
                                               finds something better)
    p ...                                      same, but reply once and close (bash/nc)
    w ...                                      like p, but may wait for the LLM when there is
                                               nothing else to offer (bash: → was pressed)
    T <sid> <tmux socket> <pane>               where this shell's screen can be read
    A <sid> <typed_len> <accepted text>        the user accepted (part of) a suggestion
    Q <json>                                   debug query (CLI), JSON reply
    PING                                       reply PONG
"""
from __future__ import annotations

import fcntl
import json
import math
import os
import re
import shutil
import signal
import socket
import socketserver
import subprocess
import sys
import threading
import time
import traceback
from collections import deque
from dataclasses import dataclass, field
from typing import Any, Deque, Dict, List, Optional, Tuple

from . import config, msggen, providers, shellparse, starters
from .links import Link, Links, fill, match
from .model import FEATURES, Cand, Context, Model
from .store import Event, Store, is_sensitive, is_usable, new_in_files

US, RS = "\x1f", "\x1e"
CTX_LEN = 8


def log(*a: Any) -> None:
    print(time.strftime("%Y-%m-%d %H:%M:%S"), *a, file=sys.stderr, flush=True)


def enc(s: str) -> str:
    return s.replace("\n", RS).replace(US, " ")


@dataclass
class Session:
    history: Deque[Event] = field(default_factory=lambda: deque(maxlen=64))
    points: Dict[str, Tuple[str, List[Cand], bool]] = field(default_factory=dict)
    last_rid: str = ""
    # What was on screen for the current line, to measure whether it helped.
    shown_next: Optional[str] = None
    sources: Dict[str, str] = field(default_factory=dict)
    accepts: List[Tuple[int, str]] = field(default_factory=list)
    tmux: Optional[Tuple[str, str]] = None

    def reset_line(self) -> None:
        self.points, self.shown_next, self.sources, self.accepts = {}, None, {}, []


@dataclass
class Decision:
    """What to offer: ranked candidates after the user's connections had their say."""
    cands: List[Cand]
    conf: float
    link: Optional[Link] = None  # set when a connection won
    show: bool = False
    typing: bool = True  # False on an empty prompt

    @property
    def top(self) -> Optional[str]:
        return self.cands[0].cmd if self.show and self.cands else None

    def options(self, n: int) -> List[str]:
        return [c.cmd for c in self.cands[:n]]


SOURCES = {"rule": "pattern", "llm": "ai", "connection": "connection", "starter": "starter"}


class Reply:
    """Stands in for a connection when the caller waits for the LLM's answer."""

    def __init__(self) -> None:
        self.alive, self.fields, self.done = True, None, threading.Event()

    def send(self, *fields: str) -> None:
        self.fields = fields
        self.done.set()


class Conn:
    def __init__(self, wfile):
        self.wfile = wfile
        self.lock = threading.Lock()
        self.alive = True

    def send(self, *fields: str) -> None:
        if not self.alive:
            return
        data = (US.join(enc(f) for f in fields) + "\n").encode()
        with self.lock:
            try:
                self.wfile.write(data)
                self.wfile.flush()
            except OSError:
                self.alive = False


class Engine:
    def __init__(self, cfg: Dict[str, Any], llm: bool = True):
        self.cfg = cfg
        self.lock = threading.RLock()
        self.store = Store(config.DB)
        self.model = Model(weights=Model.load_weights(config.WEIGHTS))
        self.sessions: Dict[str, Session] = {}
        self.links = Links(config.LINKS)
        self.dirty = 0
        t0 = time.time()
        purged = self.store.purge_sensitive()
        if purged:
            log(f"removed {purged} stored commands that look like they contain a secret")
        events = self.store.all()
        for ev in events:
            st = self.session(ev.session or "?")
            self.model.observe(ev, list(st.history)[-CTX_LEN:])
            st.history.append(ev)
        self.timeline: Deque[Event] = deque(events, maxlen=500)  # every tab, in order
        log(f"loaded {len(events)} events in {time.time() - t0:.2f}s; {len(self.model.count)} unique commands")
        self.llm: Optional[LLMWorker] = None
        if cfg["llm"]["enabled"] and llm:
            self.llm = LLMWorker(self)
            self.llm.start()

    def session(self, sid: str) -> Session:
        st = self.sessions.get(sid)
        if st is None:
            st = self.sessions[sid] = Session()
        return st

    # ------------------------------------------------------------------ record
    def record(self, sid: str, exit_code: str, dur: str, cwd: str, cmd: str) -> None:
        cmd = cmd.rstrip("\n")
        with self.lock:
            st = self.session(sid)
            points, shown, sources, accepts = st.points, st.shown_next, st.sources, st.accepts
            st.reset_line()
            if not is_usable(cmd):
                return  # secrets / private (leading space) / multi-line: never stored
            ev = Event(time.time(), sid, cwd or None, cmd, _int(exit_code), _int(dur), "live")
            for mode, cands, has_prev in points.values():
                self.model.learn(cands, cmd, mode, has_prev=has_prev)
            self.model.observe(ev, list(st.history)[-CTX_LEN:])
            st.history.append(ev)
            self.timeline.append(ev)
            self.dirty += 1
        if (ev.duration_ms or 0) > 50_000:
            self.store.drop_from_file(cmd, ev.ts - ev.duration_ms / 1000)
        self.store.add(ev)
        kept = [(n, text) for n, text in accepts if cmd.startswith(text)]
        filled = set().union(*(range(n, len(text)) for n, text in kept)) if kept else set()
        self.store.add_usage(
            ev.ts, len(cmd), bool(shown), shown == cmd, bool(kept), max(0, len(filled) - len(kept)),
            next((sources[s] for s in reversed(list(sources)) if s.startswith(kept[-1][1])), None) if kept else None,
        )
        if self.dirty >= 20:
            self.save()

    def save(self) -> None:
        with self.lock:
            self.dirty = 0
            try:
                self.model.save_weights(config.WEIGHTS)
            except OSError as e:
                log("could not save weights:", e)

    # -------------------------------------------------------------- other tabs
    def follow_history_files(self) -> None:
        """Pick up what's run in tabs and shells where foreshell isn't loaded."""
        new = new_in_files(self.store, time.time())
        if not new:
            return
        self.store.add_many(new)
        with self.lock:
            for ev in new:
                st = self.session(ev.session)
                self.model.observe(ev, list(st.history)[-CTX_LEN:])
                st.history.append(ev)
                self.timeline.append(ev)
        log(f"picked up {len(new)} commands from other shells")

    def before(self, st: Session, cwd: str) -> List[Event]:
        """The commands leading up to this prompt. A new tab continues from the other tabs:
        the last thing done in this folder today, or anywhere in the last half hour."""
        if st.history:
            return list(st.history)[-CTX_LEN:]
        now, last = time.time(), None
        for ev in reversed(self.timeline):
            if now - ev.ts > 12 * 3600:
                break
            if cwd and ev.cwd == cwd:
                last = ev
                break
            if last is None and now - ev.ts < 1800:
                last = ev
        return [e for e in self.timeline if last and e.session == last.session and e.ts <= last.ts][-CTX_LEN:]

    def for_llm(self, sid: str) -> List[Event]:
        """What the AI gets to see: this tab from the start, topped up from the other tabs."""
        how = self.cfg["llm"]["context"]
        if how == "none":
            return []
        with self.lock:
            own = list(self.session(sid).history)
            if how == "recent":
                return own[-10:]
            rest = [e for e in self.timeline if e.session != sid]
        out, room = [], 8000  # characters: Apple's model holds about 4,000 tokens
        for e in reversed(rest[-max(0, 50 - len(own)):] + own if len(own) < 50 else own):
            room -= len(e.cmd) + 12
            if room < 0:
                break
            out.append(e)
        return out[::-1]

    # ----------------------------------------------------------------- predict
    def decide(self, ctx: Context, cands: List[Cand]) -> Decision:
        """Give every option its final score (0-100) and put the highest first.

        * learned: foreshell's confidence in its best idea, and proportionally less for the rest
        * starters: their score, fading with experience
        * the user's connections: exactly the score they set; 0 removes the option
        """
        mode, buf = "prefix" if ctx.buffer else "next", ctx.buffer
        # The confidence was calibrated on thousands of commands. Someone's first few dozen
        # say little yet, however clear they look.
        conf = min(self.model.confidence(cands, mode, bool(ctx.history)), (self.model.n + 1) / (self.model.n + 6))
        for c in cands:
            c.final = 100 * conf * math.exp(max(-50.0, c.score - cands[0].score))
        by_cmd = {c.cmd: c for c in cands}
        zeros = [0.0] * len(FEATURES)

        def option(cmd: str, source: str) -> Optional[Cand]:
            if not cmd.startswith(buf) or cmd == buf:
                return None
            if cmd not in by_cmd:
                by_cmd[cmd] = Cand(cmd, zeros, source=source)
            return by_cmd[cmd]

        prev = next((e.cmd for e in reversed(ctx.history) if is_usable(e.cmd)), None)
        lower = self.model.msg_lower[0] >= self.model.msg_lower[1]

        def message() -> Optional[str]:
            return self.model.msg_fn(ctx.cwd if ctx.use_git else None, prev, lower)

        if self.cfg["suggestions"]["starters"]:
            seen = sum(self.model.rules.get(shellparse.head(prev), {}).values()) if prev else 0
            for cmd, link in starters.after(prev, message):
                c = option(cmd, "starter")
                if c and link.score * starters.strength(seen) > c.final:
                    c.final, c.source = link.score * starters.strength(seen), "starter"
            for n, cmd in enumerate(starters.complete(buf) if buf else []):
                if cmd not in by_cmd and (c := option(cmd, "starter")):
                    c.final = 1 - n / 10  # below anything known about this person

        self.links.refresh()
        best: Dict[str, Link] = {}
        for link in self.links.items if prev else []:
            env = match(link.when, prev)
            if env is None:
                continue
            cmd = fill(link.then, env, message)
            if cmd and is_usable(cmd) and (cmd not in best or best[cmd].score < link.score):
                best[cmd] = link
            if link.score == 0 or "{message}" in link.then:
                # The same command with another message counts as the same option.
                same = fill(link.then, env, lambda: "{message}")
                for c in by_cmd.values():
                    if same and match(same, c.cmd, strict=True) is not None:
                        c.final = min(c.final, link.score)
        for cmd, link in best.items():
            c = option(cmd, "connection")
            if c:
                c.final, c.source = float(link.score), "connection"
        ranked = sorted((c for c in by_cmd.values() if c.final > 0), key=lambda c: -c.final)
        if not ranked:
            return Decision([], 0.0, typing=bool(ctx.buffer))
        top = ranked[0]
        link = best.get(top.cmd)
        bar = self.cfg["min_confidence_prefix" if buf else "min_confidence_next"]
        if not buf and not link and top.bound:
            bar = min(bar, self.cfg["min_confidence_bound"])
        show = top.final / 100 >= bar and (bool(buf) or self.cfg["suggestions"]["next"])
        return Decision(ranked, top.final / 100, link, show, bool(buf))

    def _offered(self, st: Session, buffer: str, top: Optional[str], cands: List[Cand]) -> None:
        if not buffer:
            st.shown_next = top
        for c in reversed(cands[: self.cfg["suggestions"]["count"]]):
            src = "llm" if c.v[LLM] and not self.model.count.get(c.cmd) else c.source
            st.sources.pop(c.cmd, None)
            st.sources[c.cmd] = SOURCES.get(src, "history")

    def _reply(self, rid: str, d: Decision, top: Optional[str]) -> List[str]:
        sc = self.cfg["suggestions"]
        opts = d.options(sc["count"])
        if top and top not in opts:
            opts = [top] + opts[: sc["count"] - 1]
        always = sc["list"] == "always" and (d.typing or sc["next"])
        return ["S", rid, top or "", "list" if always else "", *opts]

    def predict(self, sid: str, rid: str, cwd: str, buffer: str) -> Tuple[Decision, Context]:
        with self.lock:
            st = self.session(sid)
            st.last_rid = rid
            ctx = Context(history=self.before(st, cwd), cwd=cwd or None, buffer=buffer, now=time.time())
            cands = self.model.rank(ctx)
            if cands and len(st.points) < 10 and buffer not in st.points:
                st.points[buffer] = ("prefix" if buffer else "next", cands[:20], bool(ctx.history))
            d = self.decide(ctx, cands) if not buffer.startswith(" ") else Decision([], 0.0)
            self._offered(st, buffer, d.top, d.cands)
            return d, ctx

    def handle_predict(self, conn: Conn, sid: str, rid: str, cwd: str, buffer: str, kind: str) -> None:
        d, ctx = self.predict(sid, rid, cwd, buffer)
        llm, top = self.llm, d.top
        if kind == "w" and not top:  # a key was pressed for this, so being unsure is fine
            top = d.cands[0].cmd if d.cands else None
            if not top and llm and not buffer.startswith(" "):
                reply = Reply()
                llm.submit(LLMJob(reply, sid, rid, ctx, None, asked=True))
                reply.done.wait(self.cfg["llm"]["wait_ms"] / 1000)
                conn.send(*(reply.fields or ("S", rid, "", "")))
                return
        conn.send(*self._reply(rid, d, top))
        if (llm and kind == "P" and d.conf < self.cfg["llm"]["threshold"] and not buffer.startswith(" ")
                and (buffer.strip() or (llm.wants_next and self.cfg["suggestions"]["next"]))):
            llm.submit(LLMJob(conn, sid, rid, ctx, top))

    def accepted(self, sid: str, typed: str, text: str) -> None:
        with self.lock:
            st = self.session(sid)
            if len(st.accepts) < 50:
                st.accepts.append((_int(typed) or 0, text))

    def query(self, q: Dict[str, Any]) -> Dict[str, Any]:
        """Debug/CLI/UI: ranked candidates with feature attributions."""
        if "after" in q:  # the final scores after each of these commands
            out = []
            with self.lock:
                for prev in q["after"]:
                    ctx = Context(history=[Event(0, "q", None, prev)], cwd=None, now=time.time(), use_git=False)
                    d = self.decide(ctx, self.model.rank(ctx))
                    out.append({"top": d.top, "finals": {c.cmd: round(c.final, 1) for c in d.cands[:60]}})
            return {"after": out}
        buffer = q.get("buffer", "")
        with self.lock:
            st = self.sessions.get(q.get("sid", ""))
            hist = list(st.history)[-CTX_LEN:] if st else []
            if not st and q.get("history"):
                hist = [Event(0, "q", None, c) for c in q["history"]]
            ctx = Context(history=hist, cwd=q.get("cwd"), buffer=buffer, now=time.time())
            d = self.decide(ctx, self.model.rank(ctx))
            mode = "prefix" if buffer else "next"
            return {
                "confidence": d.conf,
                "shown": d.show,
                "ai": bool(self.llm and self.llm.llm),
                "connection": d.link.id if d.link else None,
                "history": [e.cmd for e in hist],
                "candidates": [
                    {"cmd": c.cmd, "score": round(c.final), "source": SOURCES.get(c.source, "history"),
                     "why": [(f, round(x, 2)) for f, x in self.model.explain(c, mode)[:4]]}
                    for c in d.cands[: q.get("k", 5)]
                ],
            }


LLM = FEATURES.index("llm")


def _int(s: str) -> Optional[int]:
    try:
        return int(float(s))
    except (TypeError, ValueError):
        return None


# ---------------------------------------------------------------------------
# LLM stage 2: runs off the request path; replies only if it beats stage 1.
# ---------------------------------------------------------------------------
@dataclass
class LLMJob:
    conn: Conn
    sid: str
    rid: str
    ctx: Context
    stage1: Optional[str]
    asked: bool = False  # the user pressed a key for this: answer even if unsure


class LLMWorker(threading.Thread):
    def __init__(self, engine: Engine):
        super().__init__(daemon=True, name="llm")
        self.engine = engine
        self.cv = threading.Condition()
        self.jobs: Dict[str, LLMJob] = {}
        self.llm = None
        self.git_cache: Dict[str, Tuple[float, Optional[str]]] = {}
        self.lc = engine.cfg["llm"]
        self.last_error = ""
        # The MLX model reports how sure it is, so its empty-prompt ideas can be gated on that.
        self.wants_next = bool(self.lc["suggest_next"]) or self.lc["provider"] == "mlx"

    def submit(self, job: LLMJob) -> None:
        with self.cv:
            old = self.jobs.get(job.sid)
            if old and isinstance(old.conn, Reply):
                old.conn.done.set()
            self.jobs[job.sid] = job  # only the newest request per shell matters
            self.cv.notify()

    def _git(self, cwd: Optional[str]) -> Optional[str]:
        if not cwd:
            return None
        hit = self.git_cache.get(cwd)
        if hit and time.monotonic() - hit[0] < 3:
            return hit[1]
        s = msggen.git_summary(cwd)
        self.git_cache[cwd] = (time.monotonic(), s)
        return s

    def run(self) -> None:
        lc = self.lc
        try:
            t0 = time.time()
            self.llm = providers.load(lc)
            if lc["provider"] == "apple":
                try:  # the first answer is the slowest; have it happen before anyone waits
                    self.llm.predict([], None, None, "ls ", 8)
                except providers.ProviderError:
                    pass
            log(f"LLM ready: {providers.describe(lc)} ({time.time() - t0:.1f}s)")
        except Exception as e:  # not on this machine, server not running, no network, ...
            log("LLM off:", str(e) if isinstance(e, providers.ProviderError) else repr(e))
            self.engine.llm = None
            return
        while True:
            with self.cv:
                while not self.jobs:
                    self.cv.wait()
                if not any(j.asked for j in self.jobs.values()):
                    # Typing: wait for a pause, so a burst of keys is one question, not ten.
                    while self.cv.wait(lc["debounce_ms"] / 1000):
                        if any(j.asked for j in self.jobs.values()):
                            break
                sid = next((k for k, j in self.jobs.items() if j.asked), None) or next(iter(self.jobs))
                job = self.jobs.pop(sid)
            try:
                self._run(job, lc)
                self.last_error = ""
            except providers.ProviderError as e:
                if str(e) != self.last_error:  # a server that's down shouldn't fill the log
                    log("LLM:", e)
                self.last_error = str(e)
            except Exception:
                log("LLM job failed:\n" + traceback.format_exc())
            finally:
                if isinstance(job.conn, Reply):
                    job.conn.done.set()

    def _run(self, job: LLMJob, lc: Dict[str, Any]) -> None:
        eng = self.engine
        if eng.session(job.sid).last_rid != job.rid or not job.conn.alive:
            return  # user already typed something else
        if providers.is_destructive(job.ctx.buffer):
            return
        ctx = job.ctx
        t0 = time.time()
        # Models post-trained on this format get exactly the shape they were trained on.
        hist = list(ctx.history) if lc["provider"] == "mlx" else eng.for_llm(job.sid)
        git = self._git(ctx.cwd)
        if lc["screen"] and lc["provider"] != "mlx":
            cmd, lp = self.llm.predict(hist, ctx.cwd, git, ctx.buffer, lc["max_tokens"], screen(eng.session(job.sid).tmux))
        else:
            cmd, lp = self.llm.predict(hist, ctx.cwd, git, ctx.buffer, lc["max_tokens"])
        dt = time.time() - t0
        if not cmd or not is_usable(cmd) or providers.is_destructive(cmd):
            return
        with eng.lock:
            st = eng.session(job.sid)
            if st.last_rid != job.rid:
                return
            feats = {"llm": 1.0}
            if lp is not None:
                feats["llm_lp"] = lp / 5.0
            cands = eng.model.rank(ctx, extra={cmd: feats})
            mode = "prefix" if ctx.buffer else "next"
            if ctx.buffer in st.points or len(st.points) < 10:
                st.points[ctx.buffer] = (mode, cands[:20], bool(ctx.history))
            d = eng.decide(ctx, cands)
            top = d.top
            if not top and not ctx.buffer and any(c.cmd == cmd for c in d.cands):
                # Nothing else to offer on an empty prompt. Show the model's idea if it was
                # asked for, if guesses are switched on, or if the model itself is sure.
                sure = lp is not None and lp >= lc["min_logprob"] and d.cands[0].cmd == cmd
                if job.asked or lc["suggest_next"] or sure:
                    top = cmd
            eng._offered(st, ctx.buffer, top, d.cands)
            fields = eng._reply(job.rid, d, top)
        if top and (top != job.stage1 or cmd in fields[4:]):
            job.conn.send(*fields)
        log(f"llm {dt * 1000:.0f}ms buffer={len(ctx.buffer)}ch -> {'replaced' if top != job.stage1 else 'kept'}")


def screen(tmux: Optional[Tuple[str, str]], limit: int = 3000) -> str:
    """The end of what's on screen, minus lines that look like they hold a secret."""
    exe = shutil.which("tmux") or "/opt/homebrew/bin/tmux"
    if not tmux or not re.fullmatch(r"%\d+", tmux[1]):
        return ""
    try:
        r = subprocess.run([exe, "-S", tmux[0], "capture-pane", "-p", "-J", "-S", "-100", "-t", tmux[1]],
                           stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=1)
    except (OSError, subprocess.SubprocessError):
        return ""
    lines = [ln.rstrip() for ln in r.stdout.splitlines() if ln.strip() and not is_sensitive(ln)]
    return "\n".join(lines)[-limit:]


# ---------------------------------------------------------------------------
# Socket server
# ---------------------------------------------------------------------------
class Handler(socketserver.StreamRequestHandler):
    engine: Engine

    def setup(self) -> None:
        super().setup()
        self.server.clients.add(self.request)  # type: ignore[attr-defined]

    def finish(self) -> None:
        self.server.clients.discard(self.request)  # type: ignore[attr-defined]
        try:
            super().finish()
        except OSError:
            pass

    def handle(self) -> None:
        conn = Conn(self.wfile)
        eng = self.server.engine  # type: ignore[attr-defined]
        for raw in self.rfile:
            line = raw.decode("utf-8", "replace").rstrip("\r\n")
            if not line:
                continue
            f = [x.replace(RS, "\n") for x in line.split(US)]
            kind = f[0]
            try:
                if kind == "R" and len(f) >= 6:
                    eng.record(f[1], f[2], f[3], f[4], US.join(f[5:]))
                elif kind == "T" and len(f) >= 4:
                    eng.session(f[1]).tmux = (f[2], f[3])
                elif kind == "A" and len(f) >= 4:
                    eng.accepted(f[1], f[2], US.join(f[3:]))
                elif kind in ("P", "p", "w") and len(f) >= 5:
                    eng.handle_predict(conn, f[1], f[2], f[3], US.join(f[4:]), kind)
                    if kind != "P":
                        return
                elif kind == "Q":
                    conn.send(json.dumps(eng.query(json.loads(US.join(f[1:]) or "{}"))))
                    return
                elif kind == "PING":
                    conn.send("PONG", str(os.getpid()))
            except Exception:
                log("request failed:\n" + traceback.format_exc())
            if not conn.alive:
                return


class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, *a: Any, **kw: Any):
        self.clients: set = set()
        super().__init__(*a, **kw)

    def close_clients(self) -> None:
        """Hang up on connected shells so they notice at once and reconnect/respawn."""
        for s in list(self.clients):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def _socket_alive(path: str) -> bool:
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(0.5)
    try:
        s.connect(path)
        return True
    except OSError:
        return False
    finally:
        s.close()


def install_shell_scripts() -> None:
    """Copy the shell plugins to ~/.foreshell/shell (stable path for rc files)."""
    from importlib import resources

    config.SHELL_DIR.mkdir(parents=True, exist_ok=True)
    for name in ("foreshell.zsh", "foreshell.bash"):
        try:
            data = resources.files("foreshell").joinpath("shell", name).read_text()
        except (OSError, AttributeError):
            continue
        dst = config.SHELL_DIR / name
        if not dst.exists() or dst.read_text() != data:
            dst.write_text(data)


def serve() -> int:
    config.ensure_home()
    lock_f = open(config.HOME / "daemon.lock", "w")
    try:
        fcntl.flock(lock_f, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        log("another daemon is running")
        return 0
    sock = str(config.SOCK)
    if os.path.exists(sock):
        if _socket_alive(sock):
            log("socket already served")
            return 0
        os.unlink(sock)
    install_shell_scripts()
    engine = Engine(config.load())
    old = os.umask(0o077)
    try:
        srv = Server(sock, Handler)
    finally:
        os.umask(old)
    srv.engine = engine  # type: ignore[attr-defined]
    config.PIDFILE.write_text(str(os.getpid()))

    def shutdown(*_: Any) -> None:
        log("shutting down")
        engine.save()
        threading.Thread(target=srv.shutdown, daemon=True).start()

    signal.signal(signal.SIGTERM, shutdown)
    signal.signal(signal.SIGINT, shutdown)
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    log(f"foreshell daemon pid={os.getpid()} listening on {sock}")

    def follow() -> None:
        while True:
            try:
                engine.follow_history_files()
            except Exception:
                log("reading the history files failed:\n" + traceback.format_exc())
            time.sleep(60)

    if engine.cfg["suggestions"]["all_tabs"]:
        threading.Thread(target=follow, daemon=True).start()
    try:
        srv.serve_forever(poll_interval=0.5)
    finally:
        engine.save()
        srv.server_close()
        srv.close_clients()
        if engine.llm and engine.llm.llm:
            engine.llm.llm.close()
        for p in (sock, str(config.PIDFILE)):
            try:
                os.unlink(p)
            except OSError:
                pass
    return 0
