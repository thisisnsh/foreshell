"""``foreshell ui``: stats and connections in the browser, served from this machine only.

Bound to 127.0.0.1 and guarded by a random token plus a Host check, so neither
other users nor web pages you visit can read your history or edit connections.
"""
from __future__ import annotations

import hmac
import json
import secrets
import threading
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib import resources
from typing import Any, Callable, Dict, Optional

from . import board, config, links, providers, settings, stats
from .store import Store


class App:
    def __init__(self, query: Callable[[Dict[str, Any]], Optional[Dict[str, Any]]], reload: Callable[[], Any],
                 finals: board.Final):
        self.store = Store(config.DB)
        self.links = links.Links(config.LINKS)
        self.query, self.reload, self.finals = query, reload, finals
        self.lock = threading.Lock()

    def state(self, _: Dict[str, Any]) -> Dict[str, Any]:
        self.links.refresh()
        events, cfg = self.store.all(), config.load()
        rows = links.learned(stats.transitions(events))
        return {
            "stats": stats.compute(events, self.store.usage()),
            "groups": board.build(rows, self.links.items, cfg["suggestions"]["starters"], self.finals),
            "problem": self.links.error,
            "cutoff": round(cfg["min_confidence_next"] * 100),
            "settings": settings.as_json(cfg),
            "ai": providers.status(cfg["llm"]),
            "llm": {k: cfg["llm"][k] for k in ("enabled", "provider", "url", "model", "key_env")},
        }

    def save(self, q: Dict[str, Any]) -> Dict[str, Any]:
        return vars(self.links.put(q.get("when"), q.get("then"), q.get("score", links.DEFAULT_SCORE), q.get("id")))

    def delete(self, q: Dict[str, Any]) -> Dict[str, Any]:
        return vars(self.links.remove(q.get("id")))

    def preview(self, q: Dict[str, Any]) -> Dict[str, Any]:
        """What an unsaved connection would suggest after an example command."""
        when, then, _ = links.validate(q.get("when"), q.get("then"), 1)
        example = str(q.get("example") or "")[:400]
        return {"suggestion": links.suggest(when, then, example, lambda: "update readme") if example else None}

    def test(self, q: Dict[str, Any]) -> Dict[str, Any]:
        """What foreshell would really offer, everything considered."""
        r = self.query({"history": [str(q.get("after") or "")[:400]], "buffer": str(q.get("typed") or "")[:400], "k": 5})
        if r is None:
            raise links.LinkError("The foreshell daemon isn't running. Start it with: foreshell start")
        return r

    def setting(self, q: Dict[str, Any]) -> Dict[str, Any]:
        cfg = config.load()
        settings.put(cfg, q.get("name"), q.get("value"))
        config.save(cfg)
        self.reload()
        return {}

    def ai(self, q: Dict[str, Any]) -> Dict[str, Any]:
        """Switch the AI model, if the new one answers. Running a program of your own can
        only be set up on the command line: this page shouldn't be able to start programs."""
        cfg = config.load()
        what, url = q.get("what"), str(q.get("url") or "").strip()
        if what == "off":
            cfg["llm"]["enabled"] = False
        elif what not in ("apple", "ollama", "server"):
            raise links.LinkError("Choose Apple, Ollama, a server, or off.")
        else:
            try:
                lc = providers.choose(cfg["llm"], what, url if what == "server" else None,
                                      str(q.get("model") or "").strip(), str(q.get("key_env") or "").strip())
                if providers.is_remote(lc) and q.get("remote_ok") is not True:
                    return {"ask": f"{lc['url']} is not on this computer. It will receive the commands you run, "
                                   "folder names and git file names as you type."}
                providers.try_out(lc)
            except providers.ProviderError as e:
                raise links.LinkError(str(e)) from None
            cfg["llm"] = lc
        config.save(cfg)
        self.reload()
        return {}


def make_server(app: App, port: int = 0) -> "tuple[ThreadingHTTPServer, str]":
    token = secrets.token_urlsafe(24)
    page = resources.files("foreshell").joinpath("web", "index.html").read_text(encoding="utf-8")
    routes = {"/api/" + n: getattr(app, n) for n in ("state", "save", "delete", "preview", "test", "setting", "ai")}

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *a: Any) -> None:
            pass

        def _send(self, status: int, body: bytes, ctype: str, extra: Dict[str, str] = {}) -> None:
            self.send_response(status)
            for k, v in {"Content-Type": ctype, "Content-Length": str(len(body)), "Cache-Control": "no-store",
                         "X-Content-Type-Options": "nosniff", "Referrer-Policy": "no-referrer", **extra}.items():
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)

        def _json(self, status: int, obj: Any) -> None:
            self._send(status, json.dumps(obj).encode(), "application/json")

        def _host_ok(self) -> bool:  # DNS rebinding: a web page's own hostname pointing at us
            port = self.server.server_address[1]
            return self.headers.get("Host") in (f"127.0.0.1:{port}", f"localhost:{port}")

        def do_GET(self) -> None:
            if not self._host_ok() or self.path.split("?")[0] != "/":
                return self._send(404, b"not found", "text/plain")
            nonce = secrets.token_urlsafe(12)  # the page itself holds no data; the token is in the URL's #fragment
            csp = (f"default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; connect-src 'self'; "
                   "base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
            self._send(200, page.replace("__NONCE__", nonce).encode(), "text/html; charset=utf-8",
                       {"Content-Security-Policy": csp})

        def do_POST(self) -> None:
            if not self._host_ok() or not hmac.compare_digest(
                self.headers.get("X-Foreshell-Token", "").encode(), token.encode()
            ):
                return self._json(403, {"error": "Open the page again with: foreshell ui"})
            fn = routes.get(self.path)
            try:
                n = int(self.headers.get("Content-Length") or 0)
                if fn is None or not 0 <= n <= 100_000:
                    return self._json(404, {"error": "not found"})
                q = json.loads(self.rfile.read(n) or b"{}")
                if not isinstance(q, dict):
                    raise links.LinkError("Bad request.")
                with app.lock:
                    self._json(200, fn(q))
            except links.LinkError as e:
                self._json(400, {"error": str(e)})
            except ValueError:
                self._json(400, {"error": "Bad request."})

    srv = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    srv.daemon_threads = True
    return srv, f"http://127.0.0.1:{srv.server_address[1]}/#{token}"


def run(app: App, port: int, open_browser: bool, say: Callable[[str], None]) -> int:
    srv, url = make_server(app, port)
    say(f"foreshell ui: {url}")
    say("Only this computer can open it. Press Ctrl-C to stop.")
    if open_browser:
        webbrowser.open(url)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        say("")
    finally:
        srv.server_close()
    return 0
