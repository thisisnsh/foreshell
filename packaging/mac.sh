#!/bin/sh
# The Mac part of testing and releasing, run on a Mac of your own. GitHub is short of Macs, and cancels
# jobs that wait 15 minutes for one: https://github.com/actions/runner-images/issues/15291
#   packaging/mac.sh            run the tests that ci.yml would run on a Mac
#   packaging/mac.sh release    also build the Mac programs, and put them in a draft release for the tag
set -eu
cd "$(dirname "$0")/.."
die() { echo "$*" >&2; exit 1; }
[ "$(uname -sm)" = "Darwin arm64" ] || die "this needs a Mac with Apple silicon"
case "${1:-}" in ''|release) ;; *) die "usage: packaging/mac.sh [release]" ;; esac

if [ "${1:-}" = release ]; then # before the tests, which take a while
  TAG=v$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
  COMMIT=$(git rev-parse HEAD)
  [ -z "$(git status --porcelain)" ] || die "commit or stash your changes first, the programs must match the tag"
  git fetch -q origin main
  git merge-base --is-ancestor "$COMMIT" origin/main || die "push main first"
  [ -z "$(git ls-remote origin "refs/tags/$TAG")" ] || die "$TAG is already a tag, set the next version in Cargo.toml"
fi

cargo test --locked
cargo build --release --locked
[ -x .venv/bin/python ] || python3 -m venv .venv
.venv/bin/python -c 'import pyte' 2>/dev/null || .venv/bin/pip install -q pyte

# These mostly wait for a shell, and each has its own data and daemon, so they run at the same time
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
e2e() {
  NAME=$*; LOG=$TMP/$(echo "$*" | tr -c 'a-z0-9\n' _); F=tests/$1; shift
  if .venv/bin/python "$F" "$@" > "$LOG" 2>&1; then echo "passed: $NAME"; else echo "FAILED: $NAME"; cat "$LOG"; return 1; fi
}
PIDS=''; FAILED=0
for T in e2e_handlers.py e2e_update.py e2e_menu.py "e2e_shell.py zsh" "e2e_shell.py bash --shell /bin/bash"; do
  # shellcheck disable=SC2086 # split into arguments on purpose
  e2e $T & PIDS="$PIDS $!"
done
for P in $PIDS; do wait "$P" || FAILED=1; done
[ $FAILED = 0 ] || die "some tests failed"
[ "${1:-}" = release ] || exit 0

for T in aarch64-apple-darwin x86_64-apple-darwin; do
  rustup target add "$T"
  packaging/build.sh "$T" "$TMP/dist"
done
[ "$(git rev-parse HEAD)" = "$COMMIT" ] && [ -z "$(git status --porcelain)" ] || die "the code changed during the build, run this again"
if gh release view "$TAG" >/dev/null 2>&1; then # from an earlier run
  gh release edit "$TAG" --draft --target "$COMMIT"
else
  gh release create "$TAG" --draft --target "$COMMIT" --title "$TAG" --generate-notes
fi
gh release upload "$TAG" "$TMP"/dist/*-apple-darwin.tar.gz* --clobber
echo
echo "The Mac programs are in the draft of $TAG. To release it:"
echo "  git tag $TAG $COMMIT && git push origin $TAG"
