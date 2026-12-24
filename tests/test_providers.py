import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from foreshell import config, providers
from foreshell.daemon import Conn, Engine
from foreshell.store import Event


@pytest.fixture
def server():
    """Speaks the same API as Ollama, LM Studio and llama.cpp."""
    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def reply(self, obj, status=200):
            b = json.dumps(obj).encode()
            self.send_response(status)
            self.send_header("Content-Length", str(len(b)))
            self.end_headers()
            self.wfile.write(b)

        def do_GET(self):
            self.reply({"data": [{"id": "tiny"}, {"id": "big"}]})

        def do_POST(self):
            q = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            srv.seen.append((self.path, dict(self.headers), q))
            if srv.status != 200:
                return self.reply({"error": "no"}, srv.status)
            self.reply({"choices": [{"message": {"content": srv.answer}}]})

    srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
    srv.seen, srv.answer, srv.status = [], "tar -czf backup.tgz backup", 200
    srv.url = f"http://127.0.0.1:{srv.server_address[1]}/v1"
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    yield srv
    srv.shutdown()
    srv.server_close()


@pytest.mark.parametrize("text,buffer,want", [
    ("git status", "git s", "git status"), ("```sh\n$ git status\n```", "git s", "git status"), ("`ls -la`", "", "ls -la"),
    ("<think>hm\nls</think>\nls -la", "ls", "ls -la"), ("Sure! Run git status", "git s", None), ("git s", "git s", None),
    ("", "", None), (None, "", None), ("# a comment\nls", "", "ls"),
])
def test_clean(text, buffer, want):
    assert providers.clean(text, buffer) == want


def test_server(server, monkeypatch):
    m = providers.Server(server.url, None)
    assert m.model == "tiny"
    assert m.predict([Event(0, "s", None, "mkdir backup")], None, None, "tar ") == ("tar -czf backup.tgz backup", None)
    path, headers, q = server.seen[-1]
    assert path == "/v1/chat/completions" and "Authorization" not in headers and "mkdir backup" in q["messages"][1]["content"]
    with pytest.raises(providers.ProviderError, match="MY_KEY"):
        providers.Server(server.url, "tiny", key_env="MY_KEY").predict([], None, None, "tar ")
    monkeypatch.setenv("MY_KEY", "k1")
    providers.Server(server.url, "tiny", key_env="MY_KEY").predict([], None, None, "tar ")
    assert server.seen[-1][1]["Authorization"] == "Bearer k1"
    server.status = 500
    with pytest.raises(providers.ProviderError, match="500"):
        m.predict([], None, None, "tar ")


def test_unreachable_server_is_explained():
    with pytest.raises(providers.ProviderError, match="can't reach"):
        providers.Server("http://127.0.0.1:9/v1", None)


def test_command():
    m = providers.Command("cat >/dev/null; echo '$ ls -la'")
    assert m.predict([], None, None, "ls")[0] == "ls -la"
    with pytest.raises(providers.ProviderError, match="failed"):
        providers.Command("exit 3").predict([], None, None, "")
    t = time.time()
    with pytest.raises(providers.ProviderError, match="longer"):
        providers.Command("sleep 20", timeout=0.3).predict([], None, None, "")
    assert time.time() - t < 3


def test_is_local():
    assert providers.is_local("http://localhost:11434/v1") and providers.is_local("http://127.0.0.1:1/v1")
    assert not providers.is_local("https://api.example.com/v1") and not providers.is_local("http://localhost.evil.com/")


class Wire:
    def __init__(self):
        self.lines = []

    def write(self, b):
        f = b.decode().rstrip("\n").split("\x1f")
        assert f[3] == "" and (not f[2] or f[2] in f[4:])  # list mode, then the options
        self.lines.append(f[:3])

    def flush(self):
        pass


def wait(cond, secs=5):
    end = time.time() + secs
    while not cond() and time.time() < end:
        time.sleep(0.01)
    assert cond()


def make(server, **over):
    cfg = config.load()
    cfg["llm"].update(provider="server", url=server.url, enabled=True, debounce_ms=30, **over)
    cfg["suggestions"]["starters"] = False  # leave the AI something to do
    e = Engine(cfg)
    wait(lambda: e.llm and e.llm.llm)
    return e


def test_zsh_gets_the_ai_answer_later_and_bursts_ask_once(server):
    e, w = make(server), Wire()
    for i, b in enumerate(["t", "ta", "tar", "tar "], 1):
        e.handle_predict(Conn(w), "s", str(i), "/w", b, "P")
    wait(lambda: ["S", "4", server.answer] in w.lines)
    assert w.lines[:4] == [["S", str(i), ""] for i in range(1, 5)] and len(server.seen) == 1


def test_empty_prompt_is_only_guessed_when_wanted(server):
    e, w = make(server), Wire()
    e.handle_predict(Conn(w), "s", "1", "/w", "", "P")
    time.sleep(0.2)
    assert not server.seen
    e, w = make(server, suggest_next=True), Wire()
    e.handle_predict(Conn(w), "s", "1", "/w", "", "P")
    wait(lambda: ["S", "1", server.answer] in w.lines)


def test_bash_key_press_waits_for_the_ai_but_the_prompt_never_does(server):
    e, w = make(server), Wire()
    e.handle_predict(Conn(w), "s", "1", "/w", "tar ", "p")
    assert w.lines == [["S", "1", ""]]
    e.handle_predict(Conn(w), "s", "2", "/w", "tar ", "w")
    assert w.lines[1:] == [["S", "2", server.answer]]
    server.status = 500
    e.handle_predict(Conn(w), "s", "3", "/w", "zip ", "w")  # a broken model answers empty, promptly
    assert w.lines[2:] == [["S", "3", ""]]


def test_ai_never_suggests_a_secret(server):
    server.answer = "mysql -phunter2"
    e, w = make(server), Wire()
    e.handle_predict(Conn(w), "s", "1", "/w", "mysql ", "w")
    assert w.lines == [["S", "1", ""]]
