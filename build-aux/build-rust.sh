#!/bin/sh
#
# Build the Rust binary for the Meson build.
#
# Arguments: <Cargo.toml> <target-dir> <output-path>

set -eu

manifest="$1"
target_dir="$2"
output="$3"

cargo build \
  --release \
  --locked \
  --manifest-path "$manifest" \
  --target-dir "$target_dir"

cp "$target_dir/release/gearlever" "$output"
