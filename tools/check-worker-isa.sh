#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
bad=0
missing=0
for root in workers/lowk-stt-worker/target workers/lowk-embed-worker/.build; do
  seen=0
  while IFS= read -r c; do
    grep -q '^GGML_NATIVE:BOOL=' "$c" || continue
    seen=1
    state=ok
    for must_off in GGML_NATIVE GGML_AVX512 GGML_AVX512_VBMI GGML_AVX512_VNNI GGML_AVX512_BF16; do
      if grep -q "^$must_off:BOOL=ON" "$c"; then echo "check-worker-isa: $must_off=ON in $c" >&2; state=bad; bad=1; fi
    done
    [ "$state" = bad ] || echo "check-worker-isa: ok $c"
  done < <(find "$root" -name CMakeCache.txt 2>/dev/null)
  [ "$seen" = 1 ] || { echo "check-worker-isa: not checked: no ggml CMakeCache.txt under $root (build the workers first)" >&2; missing=1; }
done
[ "$bad" = 0 ] || exit 1
[ "$missing" = 0 ] || exit 2
