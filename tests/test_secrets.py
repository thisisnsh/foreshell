import pytest

from foreshell import config
from foreshell.daemon import Engine
from foreshell.store import Event, Store, is_sensitive


@pytest.mark.parametrize("cmd", [
    "mysql -u root -phunter2", "mysqldump -phunter2 db", "curl -u bob:hunter2 https://x.io", "curl -sSu 'bob:hunter2' x.io",
    "curl --user bob:hunter2 x.io", "wget --http-password=hunter2 x.io", "sshpass -p hunter2 ssh h", "sshpass -phunter2 ssh h",
    "docker login -u me -p hunter2", "docker login ghcr.io -p=hunter2", "helm registry login -p hunter2 r.io", "redis-cli -a hunter2",
    "mongosh -u a -p hunter2", "ldapsearch -x -w hunter2", "http -a me:hunter2 x.io", "openssl enc -pass pass:hunter2",
    "zip -P hunter2 a.zip b", "7z a -phunter2 a.7z b", "export DB_PASS=hunter2", "MYSQL_PWD=hunter2 mysql",
    "aws configure set aws_secret_access_key wJalrXUtnFEMI1K7MDENG", "vault login s.abc123", "gh secret set KEY --body hunter2",
    "echo hunter2 | sudo -S ls", "tool --auth-token hunter2", "echo glpat-abcdefghij0123456789",
    "echo eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abc", "security add-generic-password -a me -s x -w hunter2",
    "npm config set //r.io/:_authToken abcdef0123456789",
])
def test_caught(cmd):
    assert is_sensitive(cmd)


@pytest.mark.parametrize("cmd", [
    "mkdir -p src/app", "docker run -p 8080:80 nginx", "docker run -u 1000:1000 nginx", "ssh -p 2222 host", "cp -p a b",
    "curl -s https://x.io/a", "curl -o out.txt http://localhost:3000", "git push -u origin main", "mysql -u root -p",
    "docker login", "docker login -u me --password-stdin", "gh auth login", "redis-cli ping", "zip -r a.zip b", "7z x a.7z",
    "grep -r password src/", "vim token.ts", "cat secrets/README.md", "python -m http.server", "npm run test:auth",
    "psql -U me -p 5432 db", "http GET x.io/a", "git log --author=me", "vault login -method=oidc", "ps aux | grep mysql",
    "sort -u names:old", "docker compose -p proj up",
])
def test_ordinary_commands_are_kept(cmd):
    assert not is_sensitive(cmd)


def test_already_stored_secrets_are_removed(home):
    s = Store(config.DB)
    s.add_many([Event(1.0, "s", "/w", c) for c in ("ls", "mysql -phunter2", "pwd")])
    del s
    e = Engine(config.load(), llm=False)
    assert [x.cmd for x in e.store.all()] == ["ls", "pwd"]
    assert "mysql -phunter2" not in e.model.count
    assert not [f.name for f in home.glob("history.db*") if b"hunter2" in f.read_bytes()]
