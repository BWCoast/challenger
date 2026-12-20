#!/usr/bin/env bash
# Differential check of xrpl-codec-rattle against crates/xrpl-codec.
#   1. here (any host with cargo):   writes out/cases.txt and out/expected.txt from the reference
#   2. in the rattle-dev container:  bazel build //xrpl-codec-rattle/cli:codec_cli, then
#        ./bazel-bin/xrpl-codec-rattle/cli/codec_cli < diff-harness/out/cases.txt > diff-harness/out/actual.txt
#   3. here:                          ./compare.py out/cases.txt out/expected.txt out/actual.txt
set -euo pipefail
cd "$(dirname "$0")"
cargo build --offline --bin codec_cases
mkdir -p out
./target/debug/codec_cases ../../../tools/xrpl-pitwall/fixtures out
