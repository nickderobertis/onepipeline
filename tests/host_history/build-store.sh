#!/usr/bin/env bash
# Build the board-launch prototypes into OUT/onepipeline and OUT/onetaskgraph: the engine from this
# branch with `onepipeline.patch`, the store's own command from its released crate, both over the
# pinned onetaskgraph crates with `onetaskgraph.patch` and the pinned onevcs with `onevcs.patch`.
# With no `ORCHESTRATOR_SPIKE_*` variable set, both are today's code.
#   tests/host_history/build-store.sh OUT        what OUT/b and OUT/engine hold is built as it is
set -euo pipefail
out=$(realpath -m "$1")
here=$(cd "$(dirname "$0")" && pwd)
repository=$(cd "$here/../.." && pwd)
mkdir -p "$out/b"
pinned() { sed -n "/^name = \"$1\"\$/{n;s/version = \"\\(.*\\)\"/\\1/p}" "$repository/Cargo.lock"; }
unpack() { [ -d "$out/b/$1" ] || cp -r "$(find "${CARGO_HOME:-$HOME/.cargo}/registry/src" -maxdepth 2 -name "$1-$2" | head -1)" "$out/b/$1"; }
if [ ! -d "$out/b/onetaskgraph" ]; then
    for crate in onetaskgraph onetaskgraph-core onetaskgraph-plugin-api onetaskgraph-github-projects; do unpack "$crate" "$(pinned onetaskgraph-core)"; done
    patch -s -p1 -d "$out/b" <"$here/onetaskgraph.patch"
fi
if [ ! -d "$out/b/onevcs" ]; then
    unpack onevcs "$(pinned onevcs)"
    patch -s -p1 -d "$out/b/onevcs" <"$here/onevcs.patch"
fi
if [ ! -d "$out/engine" ]; then
    mkdir "$out/engine"
    git -C "$repository" archive HEAD | tar x -C "$out/engine"
    patch -s -p1 -d "$out/engine" <"$here/onepipeline.patch"
fi
patched=()
for crate in onetaskgraph-core onetaskgraph-plugin-api onetaskgraph-github-projects; do patched+=(--config "patch.crates-io.$crate.path=\"$out/b/$crate\""); done
export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_DEBUG=0
(cd "$out/b/onetaskgraph" && cargo build --release --quiet --bin onetaskgraph --target-dir "$out/target" "${patched[@]}")
# One program's build at a time on disk: the compiler cache keeps what both share.
cp "$out/target/release/onetaskgraph" "$out/onetaskgraph"
rm -r "${out:?}/target"
(cd "$out/engine" && cargo build --release --quiet --bin onepipeline --target-dir "$out/target" --config "patch.crates-io.onevcs.path=\"$out/b/onevcs\"" "${patched[@]}")
cp "$out/target/release/onepipeline" "$out/onepipeline"
rm -r "${out:?}/target"
