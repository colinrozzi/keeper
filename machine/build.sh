#!/bin/sh
# Build keeper-machine's wasms: keeper, its fetcher, the command line's actor, the example, and the tests'
# actor. Then, unless it's asked for the wasms only, the binary that embeds the first three.
#
# It needs nix, and runs in the dev shell of the flake here.
# Output: machine/build/*.wasm and machine/target/release/keeper-machine
set -eu
cd "$(dirname "$0")"
if [ "${1:-}" != --in-shell ]; then
    local=$(../tools/local-deps.sh args machine)
    # shellcheck disable=SC2086
    exec nix develop "$PWD" $local -c ./build.sh --in-shell "$@"
fi
shift
[ -z "${NTWK_MISMATCH:-}" ] || [ -f ../.cargo/config.toml ] || { echo "$NTWK_MISMATCH" >&2; exit 1; }
wasm=wasm32-unknown-unknown
# pack_types!(file = ...) doesn't tell cargo about its .pact file: touch so an edited one is read
touch actor/src/lib.rs
for d in actor fetcher cli example tests/actor; do
    (cd $d && cargo build -q --release ${LOCKED:-} --target $wasm)
done
mkdir -p build
cp fetcher/target/$wasm/release/keeper_fetcher.wasm build/keeper-fetcher.wasm
cp example/target/$wasm/release/keeper_example.wasm build/keeper-example.wasm
cp tests/actor/target/$wasm/release/keeper_test_actor.wasm build/keeper-test-actor.wasm
ntwk-compose -o build/keeper.wasm actor/target/$wasm/release/keeper_machine_actor.wasm "$NTWK_WASMS/ntwk-client.wasm"
ntwk-compose -o build/keeper-cli.wasm cli/target/$wasm/release/keeper_machine_cli.wasm "$NTWK_WASMS/ntwk-client.wasm"
echo "built machine/build/*.wasm"
[ "${1:-}" = wasms ] || { cargo build -q --release ${LOCKED:-}; echo "built machine/target/release/keeper-machine"; }
