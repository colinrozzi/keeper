#!/bin/sh
# Take the newest Theater and ntwk main: in every Cargo.lock, and in flake.lock, whose ntwk (its
# wasms) has to be the revision Cargo.lock has; and the newest ntwk-agents, which the tests run. Then
# build, test and commit.
#
# ntwk-agents has the same script, but for ntwk-agents in flake.lock.
set -eu
cd "$(dirname "$0")/.."
[ ! -f .cargo/config.toml ] || { echo "update-deps: tools/local-deps.sh off first" >&2; exit 1; }
command -v cargo >/dev/null || exec nix develop "$PWD" -c "$PWD/tools/update-deps.sh"

locks=$(git ls-files Cargo.lock '*/Cargo.lock')
for l in $locks; do
    crates=$(awk -F '"' '/^name = / { n = $2 } /^source = "git\+https:\/\/github.com\/colinrozzi\// { print n }' "$l")
    # shellcheck disable=SC2086
    [ -z "$crates" ] || (cd "$(dirname "$l")" && cargo update -q $crates)
done
# --refresh: nix otherwise remembers for an hour where main was
nix flake update --refresh ntwk ntwk-agents

for repo in theater ntwk; do
    revs=$(cat $locks | sed -n "s|^source = \"git+https://github.com/colinrozzi/$repo[?#].*#\{0,1\}\([0-9a-f]\{40\}\)\"$|\1|p" | sort -u)
    # main moved while this ran
    [ "$(echo "$revs" | wc -l)" -eq 1 ] || { echo "update-deps: more than one $repo: run it again:" $revs >&2; exit 1; }
    [ -z "$revs" ] || echo "$repo $revs"
done
