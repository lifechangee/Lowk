#!/usr/bin/env bash
set -euo pipefail
[ "$#" -gt 0 ] || { echo "usage: check-worker-runtime.sh <exe>..." >&2; exit 2; }
bad=0
for exe in "$@"; do
  [ -f "$exe" ] || { echo "check-worker-runtime: missing $exe" >&2; exit 2; }
  if dlls="$(grep -aoiE '(msvcp|vcruntime|vcomp|concrt)[0-9_]*\.dll' "$exe" | sort -u)" && [ -n "$dlls" ]; then
    echo "check-worker-runtime: $exe needs" $dlls >&2; bad=1
  else
    echo "check-worker-runtime: ok $exe"
  fi
done
exit $bad
