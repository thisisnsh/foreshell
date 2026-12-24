"""Connections and commands foreshell knows on day one.

They run at full strength for someone new and fade as foreshell sees what this person
really does after each kind of command (``strength``). Nothing destructive belongs here.

High scores are for steps that clearly follow, mostly because they reuse something
(``mkdir x`` -> ``cd x``). Vague ones (``cd x`` -> ``ls``) stay under the default cutoff of 30:
they're there when someone asks for more options, but aren't offered on their own.
"""
from __future__ import annotations

import shutil
from functools import lru_cache
from typing import Dict, Iterator, List, Optional, Tuple

from . import shellparse as sp
from .links import Link, suggest

_CONNECTIONS = """
90 | mkdir {dir} | cd {dir}
90 | git clone https://{host}/{user}/{repo}.git | cd {repo}
90 | git clone https://{host}/{user}/{repo} | cd {repo}
90 | git clone {login}:{user}/{repo}.git | cd {repo}
90 | git clone {url} {dir} | cd {dir}
85 | git init | git add .
90 | git add ... | git commit -m "{message}"
20 | git add ... | git status
40 | git commit ... | git push
20 | git commit ... | git status
85 | git checkout -b {branch} | git push -u origin {branch}
85 | git switch -c {branch} | git push -u origin {branch}
20 | git checkout {branch} | git pull
20 | git switch {branch} | git pull
35 | git fetch ... | git pull
20 | git status | git add .
20 | git status | git diff
20 | git diff ... | git add .
25 | git stash | git pull
40 | git merge ... | git push
15 | git push ... | gh pr create
80 | gh repo clone {user}/{repo} | cd {repo}
70 | gh pr create ... | gh pr view --web
80 | npm init ... | npm install
80 | npm install | npm run dev
20 | npm install {pkg...} | npm run dev
25 | npm run build | npm start
15 | npm test | git add .
80 | pnpm install | pnpm dev
80 | yarn install | yarn dev
80 | yarn | yarn dev
80 | bun install | bun run dev
80 | npx create-next-app@latest {app} | cd {app}
80 | npx create-next-app {app} | cd {app}
90 | python -m venv {env} | source {env}/bin/activate
90 | python3 -m venv {env} | source {env}/bin/activate
90 | uv venv | source .venv/bin/activate
80 | uv init {app} | cd {app}
80 | source {env}/bin/activate | pip install -r requirements.txt
80 | cargo new {app} | cd {app}
80 | cargo build | cargo run
25 | cargo check | cargo test
70 | go mod init ... | go mod tidy
25 | go build ... | go test ./...
25 | make | make test
80 | cmake -B {dir} ... | cmake --build {dir}
80 | ./configure ... | make
90 | docker build -t {tag} ... | docker run --rm -it {tag}
80 | docker compose up -d ... | docker compose logs -f
75 | docker compose up -d ... | docker compose ps
70 | docker pull {image} | docker run --rm -it {image}
25 | docker ps ... | docker logs -f
70 | kubectl apply ... | kubectl get pods
25 | kubectl get pods | kubectl logs -f
80 | terraform init | terraform plan
80 | terraform plan | terraform apply
80 | brew update | brew upgrade
60 | brew search {name} | brew install {name}
80 | sudo apt update | sudo apt upgrade
80 | sudo apt-get update | sudo apt-get upgrade
80 | tar -xzf {name}.tar.gz | cd {name}
80 | tar -xf {name}.tar.gz | cd {name}
70 | unzip {name}.zip | cd {name}
40 | touch {file} | code {file}
70 | chmod +x {file} | ./{file}
80 | ssh-keygen ... | cat ~/.ssh/id_ed25519.pub
60 | ollama pull {model} | ollama run {model}
15 | cd ... | ls
10 | ls | cd ..
"""

# What to complete before there is any history, the most common first.
_COMMANDS = """
git status|git add .|git commit -m ""|git push|git pull|git diff|git log --oneline|git checkout -b |git clone |git branch
git stash|git stash pop|git fetch|git merge |git switch |git init|git show|git remote -v|git diff --cached|git commit --amend
ls -la|ls|cd ..|cd ~|pwd|clear|mkdir -p |cat |less |tail -f |head |touch |cp -r |mv |open .|code .|history|which |man |du -sh *|df -h
grep -rn |find . -name |ps aux|top|htop|lsof -i :|chmod +x |curl -O |curl -fsSL |ssh |scp |rsync -av |tar -czf |tar -xzf |unzip |export |source ~/.zshrc
npm install|npm run dev|npm test|npm start|npm run build|npm init -y|npm outdated|npx |pnpm install|pnpm dev|yarn install|yarn dev|bun install|bun run dev|node |node -v
python3 -m venv .venv|source .venv/bin/activate|python3 |python -m |python3 -m http.server|pip install |pip install -r requirements.txt|pip list|pytest|uv sync|uv run |uv pip install 
docker ps|docker compose up -d|docker compose down|docker compose logs -f|docker compose ps|docker build -t |docker images|docker run --rm -it |docker exec -it |docker logs -f 
kubectl get pods|kubectl logs -f |kubectl describe pod |kubectl apply -f |kubectl config get-contexts|terraform init|terraform plan|terraform apply
brew install |brew update|brew upgrade|brew search |brew list|brew services list|sudo apt update|sudo apt install |systemctl status 
cargo build|cargo run|cargo test|cargo check|go build|go run .|go test ./...|go mod tidy|make|make test|make build
gh pr create|gh pr list|gh pr view --web|gh pr checkout |gh repo clone |gh auth login|vim |nano |tmux |tmux attach|ollama list|ollama run |jq .
"""

_BUILTIN = frozenset("cd ls pwd clear history export source which man echo cat".split())


def _parse() -> List[Link]:
    out = []
    for n, line in enumerate(_CONNECTIONS.strip().splitlines(), 1):
        score, when, then = (x.strip() for x in line.split(" | "))
        out.append(Link(-n, when, then, int(score)))
    return out


CONNECTIONS: List[Link] = _parse()
COMMANDS: List[str] = [c for line in _COMMANDS.strip("\n").splitlines() for c in line.split("|") if c]
_BY_PROGRAM: Dict[str, List[Link]] = {}
for _x in CONNECTIONS:
    _BY_PROGRAM.setdefault(_x.when.split()[0], []).append(_x)


@lru_cache(maxsize=512)
def installed(program: str) -> bool:
    return program in _BUILTIN or program.startswith((".", "~", "/")) or shutil.which(program) is not None


def _runnable(cmd: str) -> bool:
    words = sp.words(cmd)
    first = words[1].value if len(words) > 1 and words[0].value == "sudo" else words[0].value if words else ""
    return bool(first) and installed(first)


def strength(seen: int) -> float:
    """1 for someone new, 1/2 after 5 commands of this kind, 1/5 after 20."""
    return 5.0 / (5.0 + seen)


def after(prev: Optional[str], msg_fn=None) -> Iterator[Tuple[str, Link]]:
    words = sp.words(prev) if prev else []
    for link in _BY_PROGRAM.get(words[0].value, []) if words else []:
        cmd = suggest(link.when, link.then, prev, msg_fn)
        if cmd and _runnable(cmd):
            yield cmd, link


def complete(buffer: str, limit: int = 5) -> List[str]:
    out = []
    for c in COMMANDS:
        if c.startswith(buffer) and c.rstrip() != buffer.rstrip() and _runnable(c):
            out.append(c.rstrip())
            if len(out) == limit:
                break
    return out
