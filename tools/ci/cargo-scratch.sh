#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# One foreground Cargo invocation. Keep failed builds available for diagnosis.
set -eu
case "${1-}" in
    check|test|run|clippy) operation=$1; shift ;;
    *) echo "usage: sh tools/ci/cargo-scratch.sh check|test|run|clippy [args...]" >&2; exit 2 ;;
esac
for arg do
    case "$arg" in
        --) break ;;
        --target-dir*|--config*|--manifest-path*|--no-run|--timings*|--out-dir*|--artifact-dir*)
            echo "Use a retained checkout target for $arg" >&2
            exit 2 ;;
    esac
done
root=$(pwd -P)
test -f "$root/Cargo.toml"
test ! -L "$root/.local"
mkdir -p "$root/.local"
work=$(mktemp -d "$root/.local/cargo.XXXXXXXX")
echo "Temporary Cargo output: $work" >&2
export CARGO_TARGET_DIR="$work/target" CARGO_BUILD_BUILD_DIR="$work/target"
cargo "$operation" --locked "$@"
test ! -L "$root/.local"
test ! -L "$work"
test ! -L "$work/target"
if test -d "$work/target"; then
    cargo clean --frozen --manifest-path "$root/Cargo.toml" --target-dir "$work/target"
fi
rmdir "$work"
