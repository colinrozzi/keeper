#!/bin/sh
# Build keeper: its root actor, then the keeper binary that embeds it.
#
# Needs nix. Runs in the flake's dev shell. With tools/local-deps.sh on, ntwk's and Theater's crates
# and ntwk's packages come from the checkouts beside this one.
# Output: target/release/keeper
set -eu
cd "$(dirname "$0")"
local=$(tools/local-deps.sh args)
# always a fresh shell: one you're in may have another ntwk's packages
# shellcheck disable=SC2086
[ "${1:-}" = --in-shell ] || exec nix develop "$PWD" $local -c ./build.sh --in-shell
if [ -z "$local${NTWK_LOCAL_WASMS:-}" ] && [ -n "$NTWK_MISMATCH" ]; then
    echo "build.sh: $NTWK_MISMATCH" >&2; exit 1
fi

# pack_types!(file = ...) doesn't tell cargo about its .pact file: touch so an edited one is read
touch actor/src/lib.rs
(cd actor && cargo build -q --release --target wasm32-unknown-unknown)
cargo build -q --release
echo "built target/release/keeper"
