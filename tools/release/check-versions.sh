#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
ver="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p;}' Cargo.toml | head -1)"
[ -n "$ver" ] || { echo "no [workspace.package] version in Cargo.toml" >&2; exit 1; }
bad=0
fail() { echo "VERSION MISMATCH: $1" >&2; bad=1; }
pkg="$(sed -n 's/^  "version": "\(.*\)",/\1/p' ui/package.json | head -1)"
[ "$pkg" = "$ver" ] || fail "ui/package.json is '$pkg', workspace is '$ver'"
for f in workers/*/Cargo.toml; do
  v="$(sed -n '/^\[package\]/,/^\[/{s/^version = "\(.*\)"/\1/p;}' "$f" | head -1)"
  [ "$v" = "$ver" ] || fail "$f is '$v', workspace is '$ver'"
done
grep -q '"version"' crates/lowk-app/tauri.conf.json && fail "crates/lowk-app/tauri.conf.json must not set \"version\" (inherits from Cargo)"
for f in crates/*/Cargo.toml tools/xtask/Cargo.toml; do
  grep -q '^version.workspace = true' "$f" || fail "$f does not inherit version.workspace"
done
if [ $# -ge 1 ]; then
  [ "${1#v}" = "$ver" ] || fail "tag '$1' does not match version '$ver'"
  if sed -n '/^## \[Unreleased\]/,/^## \[[0-9]/p' CHANGELOG.md | grep -q '^ *[-*] '; then
    fail "CHANGELOG.md still has entries under [Unreleased]: move them into [$ver]"
  fi
fi
[ $bad = 0 ] && echo "versions OK: $ver"
exit $bad
