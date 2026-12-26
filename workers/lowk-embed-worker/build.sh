#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
TAG="${LLAMA_CPP_TAG:-v0.7.0}"
SRC=".build/llama.cpp"
if [ ! -d "$SRC/.git" ] || [ "$(cat .build/tag 2>/dev/null)" != "$TAG" ]; then
  rm -rf .build
  mkdir -p .build
  git clone --depth 1 --branch "$TAG" https://github.com/ggml-org/llama.cpp "$SRC"
  echo "$TAG" > .build/tag
fi
flags=(-DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DLLAMA_CURL=OFF -DLLAMA_OPENSSL=OFF
       -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_TOOLS=ON -DLLAMA_BUILD_SERVER=ON
       -DLLAMA_BUILD_UI=OFF -DLLAMA_USE_PREBUILT_UI=OFF)
case "$(uname -m)" in
  x86_64|AMD64|amd64|i686) read -r -a isa <<< "$(../../tools/worker-isa-flags.sh)"; flags+=("${isa[@]}");;
esac
case "$(uname -s)" in
  Darwin) flags+=(-DGGML_METAL=ON -DGGML_METAL_EMBED_LIBRARY=ON) ;;
  *) [ "${LOWK_EMBED_VULKAN:-0}" = 1 ] && flags+=(-DGGML_VULKAN=ON) ;;
esac
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) flags+=(-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded -DGGML_OPENMP=OFF) ;;
esac
cmake -S "$SRC" -B .build/out "${flags[@]}"
cmake --build .build/out --config Release --target llama-server -j "${CARGO_BUILD_JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}"
mkdir -p target/release
ext=""; case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) ext=".exe";; esac
bin="$(find .build/out -name "llama-server$ext" -type f | head -1)"
cp "$bin" "target/release/lowk-embed-worker$ext"
ls -l "target/release/lowk-embed-worker$ext"
