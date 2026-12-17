#!/usr/bin/env bash
# Keeps Spotlight from indexing build output, otherwise every built Lowk.app shows up as an extra app.
# Current macOS ignores a `.metadata_never_index` file inside an ordinary folder, but never indexes a
# folder whose name ends in `.noindex`. So the target dir is moved to `<dir>.noindex` once and `<dir>`
# becomes a symlink to it: every path (`target/release/...`) keeps working, Spotlight skips the real one.
# Run before the build, never during one. Usage: tools/mark-no-index.sh <cargo-target-dir>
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
