#!/bin/sh
# foreshell installer
#
#   ./install.sh          # from a checkout (any Mac / Linux, Python >= 3.9)
#   ./install.sh --mlx    # + a small model that can be trained on you (Apple silicon)
#
# To install from somewhere else, say where:  FORESHELL_SRC=<path or git+https://...>
#
# Installs the `foreshell` package (uv > pipx > private venv), then runs
# `foreshell install`, which hooks your shell rc file, learns from your shell
# history and starts the background daemon. Undo with `foreshell uninstall`.
set -eu

LLM=0
for arg in "$@"; do
  case "$arg" in
    --mlx|--llm) LLM=1 ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
  esac
done

say() { printf '  \033[2m%s\033[0m\n' "$*"; }
die() { printf '\n  \033[31m✗\033[0m  %s\n\n' "$*" >&2; exit 1; }
LOG=$(mktemp "${TMPDIR:-/tmp}/foreshell-install.XXXXXX")
trap 'rm -f "$LOG"' EXIT
# quiet CMD...: run it, and show what it said only if it fails
quiet() { "$@" >"$LOG" 2>&1 || { cat "$LOG" >&2; die "installing failed, the reason is above"; }; }

# Where to install from: $FORESHELL_SRC or the checkout this script is in. Never a bare
# package name: foreshell isn't on PyPI, so whoever registered it would get to run code.
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" 2>/dev/null && pwd || echo "")
if [ -n "${FORESHELL_SRC:-}" ]; then
  SRC=$FORESHELL_SRC
elif [ -n "$HERE" ] && [ -f "$HERE/pyproject.toml" ] && grep -q 'name = "foreshell"' "$HERE/pyproject.toml"; then
  SRC=$HERE
else
  die "run this from a foreshell checkout, or set FORESHELL_SRC to where it lives"
fi

if [ "$LLM" = 1 ]; then
  if [ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ]; then
    case "$SRC" in *://*) PKG="foreshell[llm] @ $SRC" ;; *) PKG="$SRC[llm]" ;; esac
  else
    say "--mlx needs Apple silicon, installing without it"
    PKG=$SRC
  fi
else
  PKG=$SRC
fi

# find_python MIN_MINOR: a python3 >= 3.MIN_MINOR (and <= 3.13 with --llm: MLX wheels)
find_python() {
  for py in python3.13 python3.12 python3.11 python3.10 python3 python3.14 python3.15 /usr/bin/python3; do
    if command -v "$py" >/dev/null 2>&1 &&
       "$py" -c "import sys; v = sys.version_info[:2]; sys.exit(0 if v >= (3, $1) and ($LLM == 0 or v < (3, 14)) else 1)" 2>/dev/null; then
      command -v "$py"; return 0
    fi
  done
  return 1
}

BIN=""
if command -v uv >/dev/null 2>&1; then
  say "Installing..."
  if [ "$LLM" = 1 ]; then UVPY='>=3.10,<3.14'; else UVPY='>=3.10'; fi
  quiet uv tool install --force --python "$UVPY" "$PKG"
  BIN=$(uv tool dir --bin 2>/dev/null)/foreshell
elif command -v pipx >/dev/null 2>&1 && PY=$(find_python 10); then
  say "Installing..."
  quiet pipx install --force --python "$PY" "$PKG"
  BIN=$(pipx environment --value PIPX_BIN_DIR 2>/dev/null || echo "$HOME/.local/bin")/foreshell
else
  PY=$(find_python 9) || die "need Python >= 3.9 (macOS: xcode-select --install, or brew install python@3.12)"
  VENV=${FORESHELL_HOME:-$HOME/.foreshell}/venv
  say "Installing..."
  quiet "$PY" -m venv "$VENV"
  "$VENV/bin/pip" install -q --upgrade pip >/dev/null 2>&1 || true
  quiet "$VENV/bin/pip" install -q "$PKG"
  BIN=$VENV/bin/foreshell
fi

[ -x "$BIN" ] || BIN=$(command -v foreshell || true)
[ -n "$BIN" ] && [ -x "$BIN" ] || die "installed, but could not find the foreshell executable"

"$BIN" install --yes
if [ "$LLM" = 1 ] && [ "$PKG" != "$SRC" ]; then
  "$BIN" llm use mlx
  say "Train it on your history:  foreshell train --llm"
fi
