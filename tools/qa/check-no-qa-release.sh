#!/usr/bin/env bash
set -u
cd "$(dirname "$0")/../.."
FAIL=0
bad() { echo "QA GUARD: $1"; FAIL=1; }

grep -nE '^default *=.*qa' crates/*/Cargo.toml Cargo.toml && bad "qa must not be a default feature"
grep -q 'kb.flags.0 & LLKHF_INJECTED' crates/lowk-input/src/platform/win.rs || bad "keyboard injected-input filter missing"
for f in justfile .github/workflows/*.yml; do
  [ -f "$f" ] || { bad "$f is missing, not scanned"; continue; }
  grep -nE '(build|bundle|release)[^#]*--features[^#]*\bqa\b|--release[^#]*--features[^#]*\bqa\b|--features[^#]*\bqa\b[^#]*--release' "$f" && bad "$f enables the qa feature in a build/release command"
done
recorder="$(awk '/^pub (struct Film|fn film)/ { n++; if (prev != "#[cfg(feature = \"qa\")]") print FILENAME ": " $0 } { prev = $0 } END { if (n != 2) print "film recorder not found, check not proven" }' crates/lowk-capture/src/mac.rs)"
[ -z "$recorder" ] || bad "the film screen recorder must exist only under the qa feature: $recorder"
grep -q 'all(feature = "qa", not(debug_assertions))' crates/lowk-app/src/lib.rs || bad "compile_error! guard missing in crates/lowk-app/src/lib.rs"
compile=unchecked
if [ "${QA_GUARD_COMPILE:-1}" = "1" ]; then
  if ! command -v cargo >/dev/null 2>&1; then
    [ -z "${CI:-}" ] || bad "cargo not found, release build with --features qa not checked"
  elif out="$(cargo check -q -p lowk-app --release --features qa 2>&1)"; then
    bad "release build with --features qa compiled (it must not)"
  elif grep -q 'feature is for debug QA builds only' <<<"$out"; then
    compile=refused
  else
    printf '%s\n' "$out" | tail -20
    bad "release build with --features qa failed for another reason, the guard is not proven"
  fi
fi
if [ $FAIL -eq 0 ]; then
  if [ $compile = refused ]; then echo "qa guard: ok"; else echo "qa guard: source checks passed; release build with --features qa: not checked"; fi
fi
exit $FAIL
