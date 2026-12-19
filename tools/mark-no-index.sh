#!/usr/bin/env bash
set -euo pipefail
dir="${1:?usage: tools/mark-no-index.sh <cargo-target-dir>}"
dir="${dir%/}"
case "$dir" in *.noindex) mkdir -p "$dir"; exit 0 ;; esac
if [ -L "$dir" ]; then
  case "$(readlink "$dir")" in *.noindex) exit 0 ;; esac
  echo "mark-no-index: $dir is a symlink to a folder Spotlight indexes; point it at a *.noindex folder" >&2
  exit 0
fi
real="$dir.noindex"
if [ -e "$real" ] && [ -e "$dir" ]; then
  echo "mark-no-index: both $dir and $real exist; leaving them alone" >&2
  exit 0
fi
if [ -d "$dir" ]; then mv "$dir" "$real"; else mkdir -p "$real"; fi
ln -s "$(basename "$real")" "$dir"
