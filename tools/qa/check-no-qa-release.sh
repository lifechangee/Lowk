#!/usr/bin/env bash
set -u
cd "$(dirname "$0")/../.."
FAIL=0
bad() { echo "QA GUARD: $1"; FAIL=1; }

grep -nE '^default *=.*qa' crates/*/Cargo.toml Cargo.toml && bad "qa must not be a default feature"
grep -q 'kb.flags.0 & LLKHF_INJECTED' crates/lowk-input/src/platform/win.rs || bad "keyboard injected-input filter missing"
for f in justfile .github/workflows/*.yml; do
  [ -f "$f" ] || continue
  grep -nE '(build|bundle|release)[^#]*--features[^#]*\bqa\b|--release[^#]*--features[^#]*\bqa\b|--features[^#]*\bqa\b[^#]*--release' "$f" && bad "$f enables the qa feature in a build/release command"
done
grep -q 'all(feature = "qa", not(debug_assertions))' crates/lowk-app/src/lib.rs || bad "compile_error! guard missing in crates/lowk-app/src/lib.rs"
if command -v cargo >/dev/null 2>&1 && [ "${QA_GUARD_COMPILE:-1}" = "1" ]; then
  if cargo check -q -p lowk-app --release --features qa >/dev/null 2>&1; then bad "release build with --features qa compiled (it must not)"; fi
fi
[ $FAIL -eq 0 ] && echo "qa guard: ok"
exit $FAIL
