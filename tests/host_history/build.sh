#!/usr/bin/env bash
# Build the prototype binary: this branch over a copy of the pinned onevcs with `onevcs.patch`
# applied, into OUT/onepipeline. `ONEPIPELINE_SPIKE` unset, it is today's code.
#   tests/host_history/build.sh OUT
set -euo pipefail
out=$(realpath -m "$1")
here=$(cd "$(dirname "$0")" && pwd)
version=$(sed -n '/^name = "onevcs"$/{n;s/version = "\(.*\)"/\1/p}' "$here/../../Cargo.lock")
source=$(find "${CARGO_HOME:-$HOME/.cargo}/registry/src" -maxdepth 2 -name "onevcs-$version" | head -1)
mkdir -p "$out"
rm -rf "$out/onevcs"
cp -r "$source" "$out/onevcs"
patch -s -p1 -d "$out/onevcs" <"$here/onevcs.patch"
cp "$here/../../Cargo.lock" "$out/lock"
cd "$here/../.."
trap 'cp "$out/lock" Cargo.lock' EXIT
CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --release --quiet --bin onepipeline \
    --target-dir "$out/target" --config "patch.crates-io.onevcs.path=\"$out/onevcs\""
ln -f "$out/target/release/onepipeline" "$out/onepipeline"
