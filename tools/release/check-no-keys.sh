#!/usr/bin/env bash
set -u
cd "$(dirname "$0")/../.."
bad=0
git rev-parse --git-dir >/dev/null || { echo "KEY GUARD: not checked: not a git checkout" >&2; exit 2; }
if git ls-files | grep -Ei '\.key$|\.key\.|(^|/)\.tauri/|id_(rsa|ed25519)$|\.pem$|\.p12$'; then
  echo "KEY GUARD: key-like file is tracked (above)" >&2; bad=1
fi
if git grep -nIE 'BEGIN [A-Z ]*PRIVATE KEY|minisign encrypted secret key|^dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIGVuY3J5cHRlZCBzZWNyZXQ' -- . ':!tools/release/check-no-keys.sh' ':!docs/release.md'; then
  echo "KEY GUARD: private key material found in tracked files (above)" >&2; bad=1
fi
[ $bad = 0 ] && echo "no private keys tracked"
exit $bad
