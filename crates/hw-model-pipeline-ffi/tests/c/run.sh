#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
build=$(mktemp -d)
trap 'rm -rf -- "$build"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(realpath -m ../../target)}"
cargo build --locked --example accumulator
cc -std=c11 -Wall -Wextra -Werror -pedantic -Iinclude -Ic tests/c/loader.c \
    c/hw_model_pipeline_loader.c -ldl -o "$build/host"
cc -std=c11 -Wall -Wextra -Werror -pedantic -fPIC -shared tests/c/incompatible.c -o "$build/old.so"
"$build/host" "$CARGO_TARGET_DIR/debug/examples/libaccumulator.so" "$build/old.so"
