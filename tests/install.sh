#!/bin/sh
# install.sh on a clean machine with systemd and no Nix, in a container:
#
#   tests/install.sh debian:11 dist        # dist has keeper-linux-x86_64 and its .sha256
#
# Needs docker. The keep.toml it starts with has no apps.
set -eu
image=$1
dist=$(cd "$2" && pwd)
repo=$(cd "$(dirname "$0")/.." && pwd)
name=keeper-install-$$

# what a server has that the image doesn't. Debian 11's security updates are in the archive now
docker build -q -t "$name" - <<DOCKER
FROM $image
RUN if grep -q bullseye /etc/os-release; then \
      printf 'deb http://archive.debian.org/%s main\n' 'debian bullseye' 'debian-security bullseye-security' > /etc/apt/sources.list; fi; \
    apt-get update && apt-get install -y --no-install-recommends systemd systemd-sysv curl ca-certificates
CMD ["/sbin/init"]
DOCKER
trap 'docker rm -f "$name" >/dev/null; docker rmi "$name" >/dev/null' EXIT
docker run -d --privileged --cgroupns=private --tmpfs /run --name "$name" -v "$repo/install.sh:/install.sh:ro" -v "$dist:/dist:ro" "$name" >/dev/null

in_it() { docker exec "$name" "$@"; }
install() { in_it sh /install.sh --from file:///dist "$@"; }
main_pid() { in_it systemctl show -p MainPID --value keeper; }
fail() { echo "FAILED: $*" >&2; in_it journalctl --no-pager -n 40 >&2 || true; exit 1; }
# try for 30 seconds
until_ok() { for _ in $(seq 60); do if "$@" >/dev/null 2>&1; then return; fi; sleep 0.5; done; fail "$*"; }
says_so() { [ "$(in_it su - keeper -c "keeper ls")" = "APP  STATE  FOR  RESTARTS  WHY" ]; }

until_ok in_it test -d /run/systemd/system
until_ok in_it systemctl show-environment
# shellcheck disable=SC2016 # they're for that sh
in_it sh -c '. /etc/os-release; echo "== $PRETTY_NAME, $(ldd --version | head -n 1)"; if command -v nix || test -e /nix; then exit 1; fi'

echo "== a wrong sha256 installs nothing"
if install --sha256 "$(printf '%064d' 0)"; then fail "it took a wrong sha256"; fi
in_it sh -c '! test -e /usr/local/bin/keeper && ! test -e /etc/systemd/system/keeper.service && ! id keeper 2>/dev/null' || fail "it left something"

echo "== the install"
install || fail "install.sh"
says_so || fail "keeper ls"
in_it systemctl is-active keeper || fail "not active"
in_it systemctl is-enabled keeper || fail "not enabled"
[ "$(in_it stat -c %U "/proc/$(main_pid)")" = keeper ] || fail "not run as keeper"

echo "== killed, it comes back"
was=$(main_pid)
in_it sh -c "kill -9 $was" # the shell's: Debian's image has no other
back() { p=$(main_pid) && [ "$p" != 0 ] && [ "$p" != "$was" ] && says_so; }
until_ok back

echo "== again, as an upgrade: the list stays, and the new one is running"
in_it sh -c 'echo "# mine" >> /var/lib/keeper/.config/keeper/keep.toml'
was=$(main_pid)
install || fail "install.sh, again"
in_it grep -qx '# mine' /var/lib/keeper/.config/keeper/keep.toml || fail "it wrote over the list"
back || fail "it's the old one that's running"

echo "== a list it can't read: it says so, and fails"
in_it sh -c 'echo "nonsense" >> /var/lib/keeper/.config/keeper/keep.toml'
if out=$(install 2>&1); then fail "it said it's up"; fi
echo "$out" | grep -q "keep.toml: TOML parse error" || fail "it didn't say why: $out"
echo "ok: $image"
