# keeper

Keeps an ntwk machine's long-lived apps up: one Theater runtime per machine, with a root actor that
starts each app on its list and starts it again when it dies. So at least one node of each kind of
state machine is always up here, and a one-shot command always has someone to sync with.

Status: a first version, with one app: an agent runner (ntwk-agents). What replaces it is beside it, in
[machine/](machine/README.md): one ntwk per machine, whose commands start and stop actors
([docs/design.md](docs/design.md)). Until the apps have moved there, both are here.

```text
keeper (one runtime per machine; launchd or systemd starts it)
  └── keeper                 root: the list, and restarts with backoff
       ├── agents-app        node + agent core + runner   (ntwk-agents)
       └── tickets-app       node + tickets core          (ntwk-tickets, later)
```

Apps run as actors, not processes, with Theater's permissions and each actor's chain. They don't talk
to each other: nothing tells one of another.

## Installing

On Linux (x86_64, with systemd), a [release](https://github.com/colinrozzi/keeper/releases) and a
script. No Nix:

```sh
curl -fsSL https://raw.githubusercontent.com/colinrozzi/keeper/main/install.sh | sudo sh
sudo su - keeper -c 'keeper ls'       # nothing yet: its list has no apps
sudo journalctl -u keeper
```

[install.sh](install.sh) gets the binary, checks its sha256 and puts it in `/usr/local/bin`; makes a
user `keeper`, whose home, `/var/lib/keeper`, has the list, the keys and the apps' files; writes a list
with no apps in it, `/var/lib/keeper/.config/keeper/keep.toml`, and a systemd unit; and starts it. The
binary is static, so any distribution will do: it's tested on Debian 11 and Ubuntu 24.04. To add an app,
put its files in `/var/lib/keeper`, readable by `keeper`, add it to [the list](#the-list), and
`sudo systemctl restart keeper`.

- Run it again to upgrade. It leaves everything but the binary and the unit as they are. For a named
  release, or to go back to one: `... | sudo sh -s -- v0.1.0`.
- `--user you` runs it as you, with your home's list, keys and peers, for an app whose commands you use
  yourself.
- To change the unit, `sudo systemctl edit keeper`: the script writes the unit itself anew.

On macOS, only the binary, then [launchd](#launchd): `... | KEEPER_BIN=~/.local/bin sh -s -- --binary-only`.

On NixOS, the binary the same way (`... | sudo sh -s -- --binary-only`), and the rest in
`configuration.nix`:

```nix
users.users.keeper = { isSystemUser = true; group = "keeper"; home = "/var/lib/keeper"; createHome = true; useDefaultShell = true; };
users.groups.keeper = { };
systemd.services.keeper = {
  wantedBy = [ "multi-user.target" ];
  wants = [ "network-online.target" ];
  after = [ "network-online.target" ];
  serviceConfig = { User = "keeper"; ExecStart = "/usr/local/bin/keeper run"; Restart = "always"; RestartSec = 5; KillMode = "process"; };
};
```

There it writes no list: an empty `/var/lib/keeper/.config/keeper/keep.toml` is one with no apps.

## Using it

```sh
./build.sh                                     # target/release/keeper; needs nix. Or install a release, above
mkdir -p ~/.local/share/keeper/packages ~/.config/keeper
nix build github:colinrozzi/ntwk-agents#app -o ~/.local/share/keeper/packages/agents
cp examples/keep.toml ~/.config/keeper/        # and read it

keeper run                    # keep the apps on the list up, until stopped
keeper ls [--json]            # each app: up or down, for how long, restarts, why
keeper restart agents         # stop it if it's up, and start it
keeper events agents          # what's happened to it lately: its root's chain, and the keeper's part
```

It replaces an `ntwk-agents runner start` you run by hand. Stop that first: they'd have the same home, which
is locked, and until it's free `keeper ls` shows the app `waiting`, and takes it up when it is.
Agents in tmux outlive either. Terminals and one-shot commands find the runner in
`$NTWK_PEERS/agents`, as before.

The keeper's folder is `$KEEPER_HOME`, or `~/.local/share/keeper`: its lock, so there's one keeper; its
socket; and where each app syncs. Keys and peers are ntwk's: `$NTWK_KEYS`, `$NTWK_PEERS`.

### The list

`~/.config/keeper/keep.toml`, or `--list <file>`. [examples/keep.toml](examples/keep.toml) has a runner's
whole entry. For each `[app.<name>]`:

- `package`: its root's wasm, and `spawns`, the packages that may spawn, by name, each a `.wasm` beside
  it. These are the app's own: its actors can spawn nothing else (`built_in_only`), and no other app can
  spawn them. Two apps may have different packages by one name, and each gets its own.
- `home`: its folder. The keeper locks `<home>/lock`, as an app's own host does.
- `sync`: where it syncs. Left out, it's a free port, kept from one run to the next.
- `setup`: the export to call on every start, and its arguments: text, or a file's text
  (`{ file = "..." }`, from the package's folder).
- `peers`: how it finds its kind on this machine: the folder in `$NTWK_PEERS` it's listed in while it's
  up, and the interface whose `add-peer` and `tick` are called.
- `[[app.<name>.handler]]` and `permission_policy`: its grant, as in a Theater manifest. A handler that
  isn't here is denied it. The handlers an app can have: `self`, `rpc`, `message-server`, `random`,
  `lifecycle`, `runtime`, `filesystem`, `keys`, `tcp`, `process`, `timer` and `http-client` (with the hosts it
  may ask, `allowed_hosts`).
  An app with a node of ntwk's needs `ntwk-node-*` among its `keys`, for the key that node makes itself
  (ntwk's docs/NODE-KEYS.md). Without it such an app doesn't start, and `keeper ls` says so.

`{home}` (the app's), `{your-home}`, `{sync}` and `{hostname}` are filled in, in `args` and the handlers.
The keeper reads the list and the packages once: to change either, start it again.

`[restarts]`, for all of them, by default:

```toml
[restarts]
quick_seconds = 60          # a death this soon after a start is a quick one
give_up_after = 5           # this many in a row, and it's `given up`, until `keeper restart`
first_wait_seconds = 1      # the wait before starting it again, doubled for each quick death after one
most_wait_seconds = 60
```

### launchd

`keeper plist` prints a launchd agent that runs this keeper at login, and again if it ends. It has your
PATH as it is now, since launchd's own has no tmux, git or claude in it, and the agents a runner starts
get it from the keeper. To install it:

```sh
keeper plist > ~/Library/LaunchAgents/ntwk.keeper.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/ntwk.keeper.plist
launchctl bootout gui/$(id -u)/ntwk.keeper          # to stop it for good
```

```xml
<dict>
  <key>Label</key><string>ntwk.keeper</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/you/work/keeper/target/release/keeper</string>
    <string>run</string>
    <string>--list</string>
    <string>/Users/you/.config/keeper/keep.toml</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>/Users/you/.nix-profile/bin:/usr/bin:/bin</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>AbandonProcessGroup</key><true/>      <!-- leave tmux, and the agents in it, running -->
  <key>StandardOutPath</key><string>/Users/you/.local/share/keeper/log</string>
  <key>StandardErrorPath</key><string>/Users/you/.local/share/keeper/log</string>
</dict>
```

## How it works

- **An app's packages** are in a runtime handler of its own, given to its root. Theater makes a child's
  handlers from its spawner's, so all the app's actors have that one. The keeper doesn't know what any is.
- **Starting an app** is spawning its root and calling its setup, both by the keeper actor, so it can do
  it again by itself. The host only reads the list, and hands it over once.
- **When a root dies**, the keeper hears it on the root's chain (the lifecycle monitor). Theater doesn't
  stop a dead actor's children, and here they'd hold the app's store and port, so the keeper follows
  every spawn in its runtime to know whose each actor is, and stops what's left of the app first.
- **An app's root restarts its own children**, as without a keeper. If it gives up on one it should die,
  or it looks up when it isn't: ntwk-agents' does.
- **Discovery** is ntwk-syncer's `discover`, from the host, once for each root: when a root dies its
  app is taken off the peers list, and it's listed again, at the same address, with the next.
- **Grants**: the keeper actor has what all the apps need together, as Theater lets an actor grant only
  what it has, and `inspect` and `mutate` over its runtime. Each app gets its own part.
- **`events`** are kept by the keeper actor, the last 200 for each app; Theater keeps none itself. The
  host's peer calls, every two seconds, are counted, not listed, unless one fails or the root dies in it.
- **The socket** is `sock` in the keeper's folder, which only you can open.

```
actor/     the keeper actor: keeper.pact, its interface; lib.rs; show.rs, a chain's events in a line
src/       the host: list.rs, the list; spawns.rs, what each app may spawn; lib.rs, the runtime, homes
           and discovery; socket.rs; main.rs
examples/  keep.toml
tests/     a keeper with ntwk-agents' app, real tmux on a socket of the test's own, and test homes
           install.sh, the install on a clean machine, in docker
install.sh installs a release
machine/   the keeper to come, with a README of its own
```

## Building

```sh
./build.sh                                        # target/release/keeper
nix build                                         # the same, in result/bin/
nix develop .#test -c cargo test --release        # the tests, after ./build.sh
```

ntwk's and Theater's crates are git dependencies, pinned by the Cargo.locks, and ntwk's wasms, which its
host crates embed, come from its flake, pinned by flake.lock at the same revision (checked). The tests'
app and commands are ntwk-agents' flake's. `tools/update-deps.sh` takes the newest of them all.

To change ntwk, Theater or ntwk-agents with it, checked out beside this repo:

```sh
tools/local-deps.sh on                            # whichever of ../ntwk and ../theater are there
./build.sh
nix develop .#test $(tools/local-deps.sh args) -c cargo test --release
tools/local-deps.sh off
```

It works as in ntwk-agents (see its README). ntwk-agents is then `../ntwk-agents` as git tracks it.

## Releasing

Push a tag, `v` and Cargo.toml's version:

```sh
git tag v0.1.0 && git push origin v0.1.0
```

[release.yml](.github/workflows/release.yml) runs the tests, builds `keeper-linux-x86_64` (static, with
musl) and `keeper-darwin-aarch64`, tries the install on Debian 11 and Ubuntu 24.04, and if all of that
went well makes the release, with each binary's `.sha256`. Beside them go `keeper-machine-<platform>` and
`keeper-example.wasm`, a package to try it with. A pull request does all but the release.
`tests/install.sh debian:11 <folder>` is the install's test, with docker.

Its tests compile only what's here: the dependencies are `.#ci-deps`, a derivation, which `tools/ci-cargo.sh` puts in
`target/`. That and ntwk's packages are downloaded from cache.colinrozzi.com if the nixos box has built them. So after a
change to Cargo.toml, Cargo.lock or flake.lock, build them there, or each run compiles them itself, some 20 minutes more:

```sh
nix build --no-link .#devShells.x86_64-linux.ci .#devShells.x86_64-linux.default
```
