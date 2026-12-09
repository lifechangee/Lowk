#!/usr/bin/env bash
# Keeps Spotlight from indexing build output: an empty .metadata_never_index in a folder stops
# indexing of everything under it (otherwise every built Lowk.app shows up as an extra app).
# Usage: tools/mark-no-index.sh <cargo-target-dir>
set -euo pipefail
dir="${1:?usage: tools/mark-no-index.sh <cargo-target-dir>}"
mkdir -p "$dir"
touch "$dir/.metadata_never_index"
