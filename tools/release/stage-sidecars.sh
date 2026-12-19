#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
tools/build-worker.sh
workers/lowk-embed-worker/build.sh
triple="$(rustc -vV | sed -n 's/^host: //p')"
ext=""; case "$triple" in *windows*) ext=".exe";; esac
cp "workers/lowk-embed-worker/target/release/lowk-embed-worker$ext" "crates/lowk-app/binaries/lowk-embed-worker-$triple$ext"
cat > crates/lowk-app/tauri.release.conf.json <<JSON
{ "bundle": { "externalBin": ["binaries/lowk-stt-worker", "binaries/lowk-embed-worker"] } }
JSON
ls -l crates/lowk-app/binaries
