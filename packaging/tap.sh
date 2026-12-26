#!/bin/sh
# Copy the formulas to a checkout of thisisnsh/homebrew-tap:  packaging/tap.sh DIR
set -eu
mkdir -p "$1/Formula"
for F in "$(dirname "$0")"/../Formula/*.rb; do
  sed -e 's#thisisnsh/foreshell/foreshell#thisisnsh/tap/foreshell#' -e '1s#Written by .*#Written by the release workflow of github.com/thisisnsh/foreshell. Do not edit.#' "$F" > "$1/Formula/${F##*/}"
done
