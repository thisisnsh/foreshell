#!/bin/sh
# Try foreshell in any shell, in a sandbox: your real shell, history and settings
# aren't touched, and everything is deleted when you type `exit`.
#
#   ./try.sh zsh            zsh, no other plugins
#   ./try.sh zsh --omz      zsh with your oh-my-zsh, zsh-autosuggestions included
#   ./try.sh bash           macOS's own bash 3.2
#   ./try.sh bash-5.3       any version in .shells/ (or a path to a bash)
#   add --no-ai to compare without the AI model
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
FS=$ROOT/.venv/bin/foreshell
usage() { sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; ls "$ROOT/.shells" 2>/dev/null | sed 's/^/  available: /'; exit "${1:-0}"; }
[ $# -gt 0 ] || usage
WHICH=$1; shift
AI='"auto"'; OMZ=0
for a in "$@"; do case "$a" in --no-ai) AI=false ;; --omz) OMZ=1 ;; *) usage 1 ;; esac; done
case "$WHICH" in
  zsh) KIND=zsh; BIN=$(command -v zsh) ;;
  bash) KIND=bash; BIN=/bin/bash ;;
  bash-*) KIND=bash; BIN=$ROOT/.shells/$WHICH/bash ;;
  */bash) KIND=bash; BIN=$WHICH ;;
  *) usage 1 ;;
esac
[ -x "$BIN" ] || { echo "no such shell: $BIN" >&2; usage 1; }
[ -x "$FS" ] || { echo "first: python3 -m venv .venv && .venv/bin/pip install -e ." >&2; exit 1; }

BOX=$(mktemp -d /tmp/foreshell-try.XXXXXX)   # mode 0700; short, because socket paths must be
export FORESHELL_HOME="$BOX/home" FORESHELL_BIN="$FS"
trap '"$FS" stop -q >/dev/null 2>&1 || true; rm -rf "$BOX"' EXIT
trap 'exit 1' HUP TERM
mkdir -m 700 "$BOX/home" "$BOX/project"
"$ROOT/.venv/bin/python" - "$HOME/.foreshell" "$BOX/home" <<'PY'
import shutil, sqlite3, sys
from pathlib import Path
src, dst = map(Path, sys.argv[1:])
if (src / "history.db").exists():
    a, b = sqlite3.connect(f"file:{src / 'history.db'}?mode=ro", uri=True), sqlite3.connect(dst / "history.db")
    a.backup(b); a.close(); b.close()
for n in ("weights.json", "connections.json"):
    if (src / n).exists():
        shutil.copy(src / n, dst)
PY
echo "{\"llm\": {\"enabled\": $AI}}" > "$BOX/home/config.json"
( cd "$BOX/project" && git init -q && echo hello > README.md )
"$FS" start -q
echo
echo "  foreshell in $("$BIN" --version | head -1 | cut -c1-40)"
echo
echo "  try   mkdir photos"
echo "        git add README.md"
echo "        ffmpeg -i in.mov   and pause"
echo
if [ "$KIND" = zsh ]; then printf '  →   accept\n  ↓   more options\n  esc close options\n'
elif [ "$BIN" = /bin/bash ]; then printf '  Ctrl-]   accept\n'
else printf '  →         accept\n  → again   more options\n'; fi
echo "  exit   leaves and deletes this sandbox"; echo
cd "$BOX/project"
P=$ROOT/foreshell/shell/foreshell.$KIND
if [ "$KIND" = zsh ]; then
  { [ $OMZ = 0 ] || printf '%s\n' "export ZSH=\"$HOME/.oh-my-zsh\"" 'ZSH_THEME="" DISABLE_AUTO_UPDATE=true' \
      'plugins=(git zsh-autosuggestions zsh-syntax-highlighting)' 'source $ZSH/oh-my-zsh.sh'
    printf '%s\n' "HISTFILE='$BOX/hist'" "PROMPT='%1~ $ '" "source '$P'"; } > "$BOX/.zshrc"
  ZDOTDIR=$BOX "$BIN" -i || true
else
  printf '%s\n' "HISTFILE='$BOX/hist'" "PS1='\\W \$ '" "source '$P'" > "$BOX/bashrc"
  BASH_SILENCE_DEPRECATION_WARNING=1 "$BIN" --rcfile "$BOX/bashrc" -i || true
fi
