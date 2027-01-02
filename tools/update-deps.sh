#!/bin/sh
# Take the newest Theater and ntwk main: in every Cargo.lock, and in flake.lock, whose ntwk (its
# wasms) has to be the revision Cargo.lock has; and the newest ntwk-agents, which the tests run. Then
# build, test and commit.
#
#   tools/update-deps.sh            today's keeper's
#   tools/update-deps.sh machine    machine/'s, whose ntwk is its own (machine/flake.nix)
#
# ntwk-agents has the same script, but for ntwk-agents in flake.lock.
set -eu
cd "$(dirname "$0")/.."
part=${1:-}
[ ! -f .cargo/config.toml ] || { echo "update-deps: tools/local-deps.sh off first" >&2; exit 1; }
command -v cargo >/dev/null || exec nix develop "$PWD" -c "$PWD/tools/update-deps.sh" $part

case $part in
machine) locks=$(git ls-files 'machine/*Cargo.lock') ;;
"") locks=$(git ls-files Cargo.lock '*/Cargo.lock' ':!machine') ;;
*) sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 2 ;;
esac
for l in $locks; do
    crates=$(awk -F '"' '/^name = / { n = $2 } /^source = "git\+https:\/\/github.com\/colinrozzi\// { print n }' "$l")
    # shellcheck disable=SC2086
    [ -z "$crates" ] || (cd "$(dirname "$l")" && cargo update -q $crates)
done
# --refresh: nix otherwise remembers for an hour where main was
if [ "$part" = machine ]; then
    nix flake update --flake "$PWD/machine" --refresh ntwk
else
    nix flake update --refresh ntwk ntwk-agents
fi

for repo in theater ntwk; do
    revs=$(cat $locks | sed -n "s|^source = \"git+https://github.com/colinrozzi/$repo[?#].*#\{0,1\}\([0-9a-f]\{40\}\)\"$|\1|p" | sort -u)
    # main moved while this ran
    [ "$(echo "$revs" | wc -l)" -eq 1 ] || { echo "update-deps: more than one $repo: run it again:" $revs >&2; exit 1; }
    [ -z "$revs" ] || echo "$repo $revs"
done
