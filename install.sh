#!/bin/sh
# keeper installer: a release's binary, a keep.toml, and a systemd unit. No Nix.
#
#   curl -fsSL https://raw.githubusercontent.com/colinrozzi/keeper/main/install.sh | sudo sh
#   ... | sudo sh -s -- v0.1.0             # a named release, instead of the latest
#   ... | sudo sh -s -- --sha256 HEX       # check it against this, not the release's own .sha256
#   ... | sudo sh -s -- --user NAME        # run it as this user, instead of one made for it
#   ... | sh -s -- --binary-only           # only the binary: macOS, NixOS, or no systemd
#
# On Linux x86_64 with systemd, as root, it:
#   - puts the binary in /usr/local/bin (or $KEEPER_BIN), once its sha256 matches
#   - makes a system user `keeper`, with its home in /var/lib/keeper, unless there's one
#   - writes ~keeper/.config/keeper/keep.toml, with no apps in it, unless there's one
#   - writes /etc/systemd/system/keeper.service, enables it and (re)starts it
#   - waits for `keeper ls` to answer
#
# Run it again to upgrade, or with an older release's name to go back. It leaves the list, the keys
# and the apps' homes alone, and writes the unit anew: change that with `systemctl edit keeper`.
#
# --from URL takes the files from there instead of from GitHub: file:///a/folder, say.
set -eu

releases="https://github.com/colinrozzi/keeper/releases"
bin="${KEEPER_BIN:-/usr/local/bin}"
unit=/etc/systemd/system/keeper.service

die() { echo "install.sh: $*" >&2; exit 1; }
need() { [ "$1" -ge 2 ] || die "$2 needs a value"; }

version=latest from="" want="" user=keeper service=1
while [ $# -gt 0 ]; do
    case "$1" in
    --sha256) need $# "$1"; want=$2; shift 2 ;;
    --user) need $# "$1"; user=$2; shift 2 ;;
    --from) need $# "$1"; from=$2; shift 2 ;;
    --binary-only) service=""; shift ;;
    v[0-9]*) version=$1; shift ;;
    *) die "$1? See the top of this script" ;;
    esac
done

case "$(uname -s)-$(uname -m)" in
Linux-x86_64) asset=keeper-linux-x86_64 ;;
Darwin-arm64) asset=keeper-darwin-aarch64 ;;
*) die "no release for $(uname -s) $(uname -m): build it, as the README says" ;;
esac
command -v curl >/dev/null || die "needs curl"
if [ -n "$service" ]; then
    [ "$(uname -s)" = Linux ] || die "here, --binary-only: then \`keeper plist\` has launchd run it (see the README)"
    [ ! -e /etc/NIXOS ] || die "on NixOS, --binary-only: the unit goes in configuration.nix (see the README)"
    [ -d /run/systemd/system ] || die "systemd isn't running here: --binary-only installs just the binary"
    [ "$(id -u)" = 0 ] || die "run it as root, or with --binary-only and \$KEEPER_BIN"
fi

if [ -z "$from" ]; then
    if [ "$version" = latest ]; then from=$releases/latest/download; else from=$releases/download/$version; fi
fi
get() { curl -fsSL --proto '=https,file' "$from/$1" -o "$2" || die "couldn't get $from/$1"; }
# macOS has shasum, not sha256sum
sum() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -c1-64; }

mkdir -p "$bin"
# beside where it's going, so that the last step is a rename: a running keeper keeps its old file
tmp=$(mktemp -d "$bin/.keeper.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
echo "getting $asset ($version)"
get "$asset" "$tmp/keeper"
if [ -z "$want" ]; then
    get "$asset.sha256" "$tmp/sha256"
    want=$(cut -c1-64 "$tmp/sha256")
fi
got=$(sum "$tmp/keeper")
[ "$got" = "$want" ] || die "$asset's sha256 is $got, not $want: nothing installed"
chmod 755 "$tmp/keeper"
mv -f "$tmp/keeper" "$bin/keeper"
echo "installed $bin/keeper, sha256 $got"
[ -n "$service" ] || exit 0

if ! id "$user" >/dev/null 2>&1; then
    [ "$user" = keeper ] || die "no user $user"
    useradd --system --user-group --create-home --home-dir /var/lib/keeper --shell /bin/sh keeper
    chmod 700 /var/lib/keeper
    echo "made the user keeper"
fi
as() { runuser -u "$user" -- env HOME="$home" "$@"; }
home=$(getent passwd "$user" | cut -d: -f6)
list=$home/.config/keeper/keep.toml

if [ ! -e "$list" ]; then
    as mkdir -p "$home/.config/keeper"
    # shellcheck disable=SC2016 # $0 is for that sh
    as sh -c 'cat > "$0"' "$list" <<'TOML'
# What keeper keeps up: an [app.<name>] for each. None yet. What goes in one:
#   https://github.com/colinrozzi/keeper#the-list
# The keeper reads this once: after a change, `systemctl restart keeper`
TOML
    echo "wrote $list, with no apps in it"
fi

cat > "$unit" <<UNIT
# Written by keeper's install.sh, which writes it again: change it with \`systemctl edit keeper\`
[Unit]
Description=keeper: keeps this machine's ntwk apps up
Documentation=https://github.com/colinrozzi/keeper
Wants=network-online.target
After=network-online.target

[Service]
User=$user
ExecStart=$bin/keeper run
Restart=always
RestartSec=5
# leave tmux, and the agents in it, running, as under launchd
KillMode=process

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable --quiet keeper
systemctl restart keeper

tries=0
until as "$bin/keeper" ls >/dev/null 2>&1; do
    tries=$((tries + 1))
    if [ $tries -ge 30 ]; then
        journalctl -u keeper -n 20 --no-pager >&2 || true
        die "keeper is installed, but isn't answering: its log is above"
    fi
    sleep 1
done
cat <<END
keeper is up, as $user. What it keeps up is in $list

  sudo su - $user -c "$bin/keeper ls"
  journalctl -u keeper
END
