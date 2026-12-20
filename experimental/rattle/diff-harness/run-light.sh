#!/usr/bin/env bash
# Differential check of xrpl-light-rattle against crates/xrpl-shamap, xrpl-light-core and xrpl-crypto.
#   1. here (any host with cargo):   writes out/light-cases.txt and out/light-expected.txt from the
#      reference, and runs the rustc build of the kernel on every case in the same process
#   2. on x86-64 Linux with Rattle:  bazel build //xrpl-light-rattle/cli:light_cli, then
#        ./bazel-bin/xrpl-light-rattle/cli/light_cli < diff-harness/out/light-cases.txt > diff-harness/out/light-actual.txt
#   3. here:                          ./compare-light.py out/light-cases.txt out/light-expected.txt out/light-actual.txt
set -euo pipefail
cd "$(dirname "$0")"
cargo build --offline --bin light_cases
mkdir -p out
./target/debug/light_cases ../../../tools/xrpl-pitwall/fixtures out
