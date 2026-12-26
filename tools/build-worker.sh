#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
triple="$(rustc -vV | sed -n 's/^host: //p')"
ext=""; case "$triple" in *windows*) ext=".exe";; esac
case "$(uname -s)" in
  Darwin) feat="${LOWK_WORKER_FEATURES-metal}";;
  *) feat="${LOWK_WORKER_FEATURES-}";;
esac
case "$(uname -m)" in
  x86_64|AMD64|amd64|i686)
    export TRANSCRIBE_CMAKE_ARGS="${TRANSCRIBE_CMAKE_ARGS:-} $(tools/worker-isa-flags.sh)";;
esac
case "$triple" in
  *windows-msvc)
    export RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+crt-static"
    export TRANSCRIBE_CMAKE_ARGS="${TRANSCRIBE_CMAKE_ARGS:-} -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded";;
esac
built="workers/lowk-stt-worker/target/release/lowk-stt-worker$ext"
args=(--release --manifest-path workers/lowk-stt-worker/Cargo.toml --target-dir workers/lowk-stt-worker/target --no-default-features)
[ -n "$feat" ] && args+=(--features "$feat")
rm -f "$built"
cargo build "${args[@]}"
mkdir -p crates/lowk-app/binaries
cp "$built" "crates/lowk-app/binaries/lowk-stt-worker-$triple$ext"
ls -l "crates/lowk-app/binaries/lowk-stt-worker-$triple$ext"
