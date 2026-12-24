import http.client
import json
import threading

import pytest

from foreshell import config, providers, stats, ui
from foreshell.daemon import Engine
from foreshell.store import Event, Store

DAY = 86400.0
NOW = 1_800_000_000.0


def test_stats():
    evs = [Event(NOW - i * DAY, "s", "/w", "git status", 0, 2000) for i in range(3)]
    evs += [Event(NOW, "s", "/w", "make test", 1), Event(NOW, "s", "/w", "make test", 2), Event(NOW, "s", "/w", "make test", 130)]
    evs.sort(key=lambda e: e.ts)
    d = stats.compute(evs, [(NOW, 10, 1, 1, 1, 9, "history"), (NOW, 10, 1, 0, 0, 0, None)], now=NOW)
    assert d["commands"] == 6 and d["unique"] == 2 and d["today"] == 4 and d["streak"] == 3 and d["week"] == 6
    assert d["failing"] == [["make test", 2, 3]]  # Ctrl-C isn't a failure
    assert d["slow"] == [["git status", 6]] and sum(d["by_hour"]) == 6 and len(d["per_day"]) == 30
    h = d["help"]
    assert (h["saved_pct"], h["accepted_pct"], h["offered_right_pct"], h["by_source"]) == (45.0, 50.0, 50.0, [("history", 1)])
    empty = stats.compute([], [], now=NOW)
    assert empty["commands"] == 0 and empty["help"]["saved_pct"] == 0.0


@pytest.fixture
def web():
    Store(config.DB).add_many([Event(i, "s", "/w", c) for i, c in enumerate(["mkdir aa", "cd aa", "mkdir bb", "cd bb"])])
    e = Engine(config.load(), llm=False)
    app = ui.App(e.query, lambda: None, lambda cmds: e.query({"after": cmds})["after"])
    srv, url = ui.make_server(app)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    port, token = srv.server_address[1], url.split("#")[1]

    def call(path, body=None, method="POST", **headers):
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        c.request(method, path, None if body is None else json.dumps(body), {"X-Foreshell-Token": token, **headers})
        r = c.getresponse()
        raw = r.read()
        return r.status, (json.loads(raw) if r.getheader("Content-Type") == "application/json" else raw.decode()), r

    yield call
    srv.shutdown()
    srv.server_close()


def option(web, when, then):
    for g in web("/api/state", {})[1]["groups"]:
        if g["when"] == when:
            return next((o for o in g["options"] if o["then"] == then), None), g


def test_ui_edits_connections(web):
    o, g = option(web, "mkdir {a}", "cd {a}")
    assert o["kind"] == "learned" and o["offered"] and o["score"] > 50   # the starter lifts it for a beginner
    st, x, _ = web("/api/save", {"when": "mkdir {a}", "then": "ls {a}", "score": 95})
    assert st == 200
    o, g = option(web, "mkdir {a}", "ls {a}")
    assert o == {**o, "kind": "yours", "id": x["id"], "score": 95, "offered": True} and g["options"][0] == o
    assert not option(web, "mkdir {a}", "cd {a}")[0]["offered"]
    web("/api/save", {"id": x["id"], "when": "mkdir {a}", "then": "ls {a}", "score": 1})
    assert option(web, "mkdir {a}", "cd {a}")[0]["offered"]
    assert web("/api/save", {"id": x["id"], "when": "mkdir {a}", "then": "cd {b}", "score": 1})[0] == 400
    assert web("/api/preview", {"when": "cp {a} {b}", "then": "ls {b}", "example": "cp x y"})[1] == {"suggestion": "ls y"}
    assert web("/api/delete", {"id": x["id"]})[0] == 200 and web("/api/delete", {"id": 99})[0] == 400


def test_ui_settings(web, monkeypatch):
    assert web("/api/setting", {"name": "cutoff", "value": 20})[0] == 200 and config.load()["min_confidence_next"] == 0.2
    assert web("/api/setting", {"name": "list", "value": "always"})[0] == 200
    for bad in ({"name": "list", "value": "x"}, {"name": "options", "value": 99}, {"name": "options", "value": None}, {"name": "nope", "value": 1}, {"name": []}):
        assert web("/api/setting", bad)[0] == 400
    assert web("/api/ai", {"what": "off"})[0] == 200 and config.load()["llm"]["enabled"] is False
    monkeypatch.setattr(providers, "try_out", lambda lc: ("tar x", 0.1))
    d = web("/api/ai", {"what": "server", "url": "https://example.com/v1", "model": "m"})[1]
    assert "not on this computer" in d["ask"] and config.load()["llm"]["enabled"] is False   # nothing changes until it's confirmed
    assert web("/api/ai", {"what": "server", "url": "https://example.com/v1", "model": "m", "remote_ok": True})[1] == {}
    assert config.load()["llm"]["url"] == "https://example.com/v1"
    assert web("/api/ai", {"what": "command", "url": "touch /tmp/x"})[0] == 400   # a web page must not start programs


def test_ui_is_locked_down(web):
    st, page, r = web("/", method="GET")
    assert st == 200 and "__NONCE__" not in page and "mkdir aa" not in page
    assert "default-src 'none'" in r.getheader("Content-Security-Policy")
    assert web("/api/state", {}, **{"X-Foreshell-Token": "wrong"})[0] == 403
    assert web("/api/state", {}, Host="evil.example")[0] == 403
    assert web("/", method="GET", Host="evil.example")[0] == 404
    assert web("/api/links", {})[0] == 404
    assert web("/api/save", [1])[0] == 400
