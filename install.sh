#!/bin/sh
# foreshell installer, for macOS and Linux
#
#   curl -fsSL https://foreshell.dev/install.sh | sh     the latest release
#   ./install.sh                                         from a checkout: builds it with Rust,
#                                                        which may not be a stable version
#
# Puts the program in ~/.foreshell/bin, links it into ~/.local/bin, then runs
# `foreshell install`, which adds a block to your shell's startup file and starts
# the background process. Undo with `foreshell uninstall`.
#
#   FORESHELL_VERSION=0.2.0   install that release instead of the latest, also to go back to it:
#                             curl -fsSL https://foreshell.dev/install.sh | FORESHELL_VERSION=0.2.0 sh
#   FORESHELL_URL=...         get the archive from another address (a folder of them)
set -eu

if [ -t 1 ]; then DIM=$(printf '\033[2m') OFF=$(printf '\033[0m'); else DIM='' OFF=''; fi
say() { printf '  %s%s%s\n' "$DIM" "$*" "$OFF"; }
die() { printf '\n  \033[31m✗\033[0m  %s\n\n' "$*" >&2; exit 1; }

fetch() { # URL FILE
  if command -v curl >/dev/null 2>&1; then curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null 2>&1; then wget -qO "$2" "$1"
  else die "this needs curl or wget"; fi
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

target() {
  case "$(uname -s)" in
    Darwin)
      # A terminal running under Rosetta says x86_64 on Apple silicon too.
      if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then echo aarch64-apple-darwin
      else echo x86_64-apple-darwin; fi ;;
    Linux)
      case "$(uname -m)" in
        x86_64|amd64) echo x86_64-unknown-linux-musl ;;
        aarch64|arm64) echo aarch64-unknown-linux-musl ;;
      esac ;;
  esac
}

download() { # sets NEW, the folder with the program
  T=$(target)
  [ -n "$T" ] || die "there is no ready-made foreshell for $(uname -s) on $(uname -m). Build it from a checkout with Rust"
  REL=https://github.com/thisisnsh/foreshell/releases
  if [ -n "${FORESHELL_URL:-}" ]; then URL=$FORESHELL_URL
  elif [ -n "${FORESHELL_VERSION:-}" ]; then URL=$REL/download/v${FORESHELL_VERSION#v}
  else URL=$REL/latest/download; fi
  F=foreshell-$T.tar.gz
  say "Downloading ${FORESHELL_VERSION:-the latest release}..."
  fetch "$URL/$F" "$TMP/$F" || die "couldn't download $URL/$F. The versions there are: $REL"
  fetch "$URL/$F.sha256" "$TMP/$F.sha256" || die "couldn't download $URL/$F.sha256"
  [ "$(sha256 "$TMP/$F")" = "$(cut -d' ' -f1 "$TMP/$F.sha256")" ] || die "the download is damaged, please try again"
  mkdir "$TMP/new"
  tar -xzf "$TMP/$F" -C "$TMP/new" --strip-components 1
  NEW=$TMP/new
}

build() { # CHECKOUT
  command -v cargo >/dev/null 2>&1 || die "building needs Rust, from https://rustup.rs. Without it: curl -fsSL https://foreshell.dev/install.sh | sh"
  say "Building what's in this folder, which may not be a stable version..."
  cargo build --release --locked --quiet --manifest-path "$1/Cargo.toml" --target-dir "$1/target" || die "building failed, the reason is above"
  NEW=$1/target/release
}

main() {
  UPDATE=no
  case "${1:-}" in
    --update) UPDATE=yes ;;
    "") ;;
    --mlx|--llm) die "the trainable model needed Python and was removed. Other models: foreshell settings ai" ;;
    *) sed -n '2,14p' "$0" 2>/dev/null || true; exit 0 ;;
  esac
  TMP=$(mktemp -d "${TMPDIR:-/tmp}/foreshell-install.XXXXXX")
  trap 'rm -rf "$TMP"' EXIT
  trap 'exit 1' INT HUP TERM
  # Piped into sh there is no file, whatever folder this happens to run in.
  HERE=""
  case "$0" in *install.sh) [ ! -f "$0" ] || HERE=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd) ;; esac
  if [ -n "$HERE" ] && [ -z "${FORESHELL_URL:-}${FORESHELL_VERSION:-}" ] && grep -q '^name = "foreshell"' "$HERE/Cargo.toml" 2>/dev/null
  then build "$HERE"; else download; fi

  if [ "$UPDATE" = yes ]; then
    actual=$("$NEW/foreshell" --version) || die "the downloaded program could not run"
    [ -z "${FORESHELL_VERSION:-}" ] || [ "$actual" = "foreshell $FORESHELL_VERSION" ] || die "unexpected version: $actual"
  fi
  HOMEDIR=${FORESHELL_HOME:-$HOME/.foreshell}
  BIN=$HOMEDIR/bin
  (umask 077 && mkdir -p "$BIN")
  for f in foreshell-apple foreshell; do
    [ -f "$NEW/$f" ] || continue
    # Move it into place in one step: a running program can't be written over.
    tmpfile=$(mktemp "$BIN/.$f.XXXXXX")
    cp "$NEW/$f" "$tmpfile"
    chmod 755 "$tmpfile"
    mv -f "$tmpfile" "$BIN/$f"
  done
  "$BIN/foreshell" --version >/dev/null || die "the program doesn't run on this machine"

  if [ "$UPDATE" = yes ]; then return 0; fi

  # Up to 0.1, foreshell was a Python program.
  LINK=$HOME/.local/bin/foreshell
  OLD=$(readlink "$LINK" 2>/dev/null || true)
  mkdir -p "$HOME/.local/bin"
  if [ -L "$LINK" ] || [ ! -e "$LINK" ]; then ln -sf "$BIN/foreshell" "$LINK"
  else say "left your own $LINK alone"; fi
  # The running one still uses these files, so stop it first.
  "$BIN/foreshell" stop --quiet || true
  if [ -f "$HOMEDIR/venv/pyvenv.cfg" ]; then rm -rf "$HOMEDIR/venv"; fi

  "$BIN/foreshell" install --yes
  case "$OLD" in
    *pipx*) say "The old Python version isn't needed anymore:  pipx uninstall foreshell" ;;
    */uv/*) say "The old Python version isn't needed anymore:  uv tool uninstall foreshell" ;;
  esac
}

main "$@"
