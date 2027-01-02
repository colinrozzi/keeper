# keeper-machine

A machine's keeper: one Theater runtime, whose one actor follows the machine's ntwk and runs what its owner
says there. To put something new on a machine is to say so, not to rebuild it. Why it's so is in
[../docs/design.md](../docs/design.md) and [../PRINCIPLES.md](../PRINCIPLES.md).

```text
keeper-machine run (the host; systemd starts it)
  └── keeper             follows the machine's ntwk, starts and stops, says what happened
       ├── ntwk-node     the ntwk's events
       ├── ntwk-syncer   its owner's command line connects here, on loopback
       ├── <an actor>    one for each start
       └── keeper-fetcher   one for each download, for as long as that takes
```

Status: a first slice. An actor here is one wasm, which spawns nothing and takes its configuration as text.

## Setting a machine up

On yours, get your key, which the machine obeys:

```sh
keeper-machine owner                  # ed25519:...
```

On the machine, as a user of its own:

```sh
keeper-machine run --owner ed25519:... --name fleet-3 --listen 127.0.0.1:7410 \
    --host github.com --host release-assets.githubusercontent.com --host packs.colinrozzi.com
keeper-machine key                    # machine fleet-3 127.0.0.1:7410 ed25519:... ed25519:...
```

`--host` is where packages may come from, by exact name, redirects too: GitHub sends a release's file to the
second one. It listens on loopback only, so yours needs a tunnel, and what the two say is in plain inside it
(ntwk encrypts between nodes that each list the other, and the machine knows none of yours). Copy the line `key` printed, once; it's the
machine's public keys, and how you know that an answer is the machine's:

```sh
ssh -N -L 7410:127.0.0.1:7410 fleet-3 &
keeper-machine add machine fleet-3 127.0.0.1:7410 ed25519:... ed25519:...      # --at <host:port>, if the tunnel's port is another
```

## Running an actor

```sh
keeper-machine start fleet-3 --name example \
    --url https://github.com/colinrozzi/keeper/releases/download/v0.2.0/keeper-example.wasm \
    --package keeper-example.wasm \
    --grant self --grant 'tcp allowed_listen = ["127.0.0.1:8080"]' \
    --state 'listen 127.0.0.1:8080
say hello'
keeper-machine ls fleet-3
keeper-machine collect fleet-3 example            # its chain, or: ... example status
keeper-machine stop fleet-3 example
```

- **The package** is fetched from the URL, over https, and run only if its sha256 and size are what the start
  says: `--sha256` and `--size`, or `--package`, a copy of your own that they're worked out from. 10 MiB at
  most. The machine keeps a copy, so it needs no network to start it again.
- **Grants**, one each: `self`, `timer`, `random`, `tcp allowed_listen = [...]` (on `127.0.0.1`), and `filesystem path =
  "<folder>"`, under `data/files` in keeper's folder. It can't import any other handler, and a start that asks for
  more is `failed`.
- **Its initial state** is the text, which its `init` gets. Nothing is called after that.
- **Restarts:** after 1 s, doubled for each quick end in a row (within a minute of its start) up to a minute, until
  there have been five; `--restart 3` is until three, and `--restart never` is not at all. An init that fails, or
  isn't done in 30 s, counts as a quick end.
- **A download that fails** is said once, and tried again until it works or the start is stopped. A wrong hash or
  size, or a host that isn't allowed, isn't tried again until keeper restarts.
- **A chain** is its last 1 MiB, from this run of keeper's. The answer says how many events were left out: older ones,
  ones larger than that, and ones that came faster than keeper could take them.

What you say while the machine can't be reached is in your node, and gets there with the next command that does
reach it. A start that's named in a stop never runs, whichever of them arrives first.

**When keeper itself restarts** (the machine's reboot, a new version, or its node or syncer failing, which ends
it), every start without a stop is started again. That includes those that were `--restart never` and ended,
and those it gave up on: to keep one from coming back, stop it.

## What's on a machine's ntwk

Its id is worked out from the owner's key and the machine's name, so the machine follows it before the owner has
published anything. Only what the owner signed is obeyed. A command holds when it was said, so the same one said
again is another. keeper's answers (`started`, `restarted`, `died`, `failed`,
`gave-up`, `stopped`, `collected`) are signed with its node's key, each with the command it's about as its parent.
[events/src/lib.rs](events/src/lib.rs) has the words of each.

A collected chain can hold whatever the actor was given, and everyone the ntwk is synced with has it.

## Its folder

`--home`, else `$KEEPER_MACHINE_HOME`, or `~/.local/share/keeper-machine`:

```
keys/      the machine's keys. No actor can be granted a file here
data/      node/, its events; packages/, by hash; files/, what its actors are granted; machine, the line `key` prints
cli/       the command line's: its own node, and the machines you've added
```

Old packages aren't cleared out.

## Building

```sh
machine/build.sh                                          # machine/target/release/keeper-machine
nix develop ./machine -c sh -c 'cd machine && cargo test --release' # after it
nix develop ./machine -c sh -c 'cd machine/events && cargo test'
```

It has a flake of its own, for an ntwk of its own: `tools/update-deps.sh machine` takes the newest.
`tools/local-deps.sh on` is for both keepers.

```
src/       the host: lib.rs, the runtime; cli.rs, the owner's side; main.rs, its words
actor/     keeper. Composed with ntwk's client (ntwk-compose), as cli/ is
fetcher/   fetches one package
cli/       signs what the owner says
events/    what's said, a manifest from a start, and what should run. No I/O: all of them use it
example/   an actor to try it with
tests/     machines on real runtimes; memory.rs, what the largest things cost
```
