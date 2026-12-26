"""Check live providers through the daemon with disposable metadata and fake CLIs."""
import json
import os
from pathlib import Path
import re
import socket
import sqlite3
import subprocess
import tempfile
import time

BIN = Path(__file__).resolve().parents[1] / "target/release/foreshell"
OLD = "10000000-0000-4000-8000-000000000001"
NEW = "20000000-0000-4000-8000-000000000002"
OTHER = "30000000-0000-4000-8000-000000000003"

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    cwd = root / "repo"
    cwd.mkdir()
    home = root / "fs"
    home.mkdir()
    env = dict(os.environ, FORESHELL_HOME=str(home), FORESHELL_TAB="left",
               CLAUDE_CONFIG_DIR=str(root), CODEX_HOME=str(root),
               PATH=str(root) + os.pathsep + os.environ["PATH"])
    folder = root / "projects" / re.sub("[^a-zA-Z0-9]", "-", str(cwd))
    folder.mkdir(parents=True)
    for i, ident in enumerate([OLD, NEW]):
        f = folder / (ident + ".jsonl")
        f.write_text("opaque\n")
        os.utime(f, (10 + i, 10 + i))
    db = sqlite3.connect(root / "state_5.sqlite")
    db.execute("create table threads(id, cwd, source, archived, updated_at)")
    for i, ident in enumerate([OLD, NEW, OTHER]):
        db.execute("insert into threads values(?,?,?,?,?)",
                   (ident, str(root if ident == OTHER else cwd), "cli", 0, i))
    db.commit()
    db.close()
    for tool in ["gh", "docker", "terraform", "kubectl", "aws", "brew", "tmux"]:
        script = root / tool
        script.write_text('#!/bin/sh\nif [ "$1" = "pr" ]; then sleep 0.15; fi\necho "$@" >> "$0.log"\necho demo\necho "bad;name"\n')
        script.chmod(0o700)
    (cwd / "source").touch()
    (cwd / "existing").touch()
    (cwd / "archive").mkdir()

    def fs(*args, data=""):
        return subprocess.check_output([BIN, *args], env=env, cwd=cwd, text=True, input=data)

    def query(buf, sid="left"):
        req = dict(sid=sid, cwd=str(cwd), buffer=buf)
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(4)
            sock.connect(str(home / "foreshell.sock"))
            sock.sendall(("Q\x1f" + json.dumps(req) + "\n").encode())
            result = json.loads(sock.makefile().readline())
            return [item["cmd"] for item in result["candidates"]]

    try:
        fs("start")
        for tool, prefix in [("claude", "claude --dangerously-skip-permissions --resume "),
                             ("codex", "codex resume ")]:
            assert query(prefix)[0] == prefix + NEW, query(prefix)
            fs("session-hook", tool, data=json.dumps(dict(session_id=OLD, cwd=str(cwd))))
            assert query(prefix)[0] == prefix + OLD
            assert query(prefix, "right")[0] == prefix + NEW
            assert query(prefix + "2") == [prefix + NEW]
            assert query(prefix + "9") == []
        assert query("codex fork --all ", "right")[0].endswith(OTHER)
        assert query("claude -r ")[0].endswith(OLD)
        output = fs("predict", "claude -r ")
        assert OLD in output and "claude · recent session" in output, output
        assert "codex fork --last" in query("codex fork ")
        assert query("codex resume --last ") == []
        assert set(query("mv source ")) == {"mv source archive/", "mv source existing"}, query("mv source ")
        assert not query("mv missing ")
        (cwd / "archive" / "source").touch()
        # Simulate a prompt after the filesystem change to expire cached paths.
        with socket.socket(socket.AF_UNIX) as sock:
            sock.connect(str(home / "foreshell.sock"))
            sock.sendall(f"R\x1fleft\x1f0\x1f1\x1f{cwd}\x1ftouch archive/source\nPING\n".encode())
            assert sock.recv(256).startswith(b"PONG")
        assert "mv source archive/" in query("mv source ")
        for buf in ["gh pr view ", "docker logs ", "kubectl logs ", "terraform workspace select "]:
            assert buf + "demo" not in query(buf)
        assert not list(root.glob("*.log"))
        for buf in ["aws --profile ", "brew info ", "tmux attach -t "]:
            assert query(buf) == [buf + "demo"], query(buf)
        # Reload without losing tab state, including across manual removal.
        fs("never", "codex resume " + OLD)
        assert query("codex resume ")[0] == "codex resume " + NEW
        fs("never", "mv ...")
        assert not query("mv source ")
        assert "mv ..." in fs("never", "list")
        fs("never", "remove", "2")
        assert "mv source archive/" in query("mv source ")
        fs("never", "remove", "1")
        assert query("codex resume ")[0] == "codex resume " + OLD
        fs("never", "aws ...")
        assert not query("aws --profile ")
        fs("stop")
        fs("start")
        assert not query("aws --profile ")
        fs("never", "remove", "1")
        assert query("aws --profile ") == ["aws --profile demo"]
        fs("stop")
        (home / "config.json").write_text(json.dumps({"live":dict(gh=True,docker=True,kubectl=True,terraform=True)}))
        fs("start")
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(4)
            sock.connect(str(home / "foreshell.sock"))
            sock.sendall(f"P\x1fleft\x1f1\x1f{cwd}\x1fgh pr view \n".encode())
            stream = sock.makefile()
            assert "demo" not in stream.readline()
            assert "gh pr view demo" in stream.readline()
            stream.close()
        for buf in ["gh pr view ", "docker logs ", "kubectl logs ", "terraform workspace select "]:
            query(buf)
        for buf in ["gh pr view ", "docker logs ", "kubectl logs ", "terraform workspace select "]:
            for _ in range(40):
                if buf + "demo" in query(buf):
                    break
                time.sleep(.1)
            assert buf + "demo" in query(buf) and buf + "bad;name" not in query(buf), (buf,query(buf))
        print("live handlers passed")
    finally:
        fs("stop")
