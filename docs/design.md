# keeper: a runtime, and a ntwk of commands

A design, not built yet. Ticket t-6f29d2. It replaces what keeper is today (a list, read once, and a supervisor
that knows about ntwks).

## What Colin decided, 2026-12-31 and 2027-01-01

"I think the keeper should just be the runtime start, and then it should start a ntwk of its own that we can use to
push commands to it. The commands should be to start or stop actors, or to collect actor chains / information"

"I think one ntwk per machine. I think an actor should have a configurable restart policy."

On configuration: "yes, that should be passed through initial state".

On what keeper knows: "I don't even think keeper should know that its children are starting ntwk nodes, like not
terribly important, I do think each app should ship a copy. ... seems like the way we are moving there are many many
ntwks with many different apps, and forcing them into one is going to be hard. I think we should think of them more
like tcp connections than we do a runtime"

Why: "whenever we want to deploy something new to the node, we don't go through a full rebuild and redeploy, but
rather just like an update in a ntwk, and the previous actor gets taken down and the new one put in". And, of host's
root actor: "root and keeper do converge into one supervisor".

## What keeper is

1. It starts the Theater runtime.
2. It starts a node of its own, and follows its machine's ntwk: one ntwk per machine.
3. It does what that ntwk's commands say, and writes what happened back into it.

Nothing else. No list file, no socket, no peers, no ntwk keys for its actors: what an actor is, and whether it runs
nodes of its own, is the actor's.

## The commands

- **start**: an actor, as a package by its hash; its grants; its initial state (its configuration); its restart
  policy. Its id is the event's.
- **stop**: an actor that was started.
- **collect**: an actor's chain, or its status, or the machine's (disk, memory, versions). The answer is an event
  by keeper; a chain too big for an event goes into store-ntwk, and the event names its hash.

keeper writes what it did: started, died (why), restarted, stopped, gave up.

## Restarts

Each start says its policy: never, or again after a death with a backoff, and when to give up. What should run on a
machine is every start without a later stop, as the ntwk has it: after a reboot, keeper starts all of that again.

## Configuration

An actor's configuration is its initial state, given at spawn: paths, addresses, a ntwk to follow, whatever it
takes. There's no setup call after it, and keeper fills nothing in. An app that spawns children gives them theirs.

## Packages

By their hash, from store-ntwk (so this follows store-ntwk on the fleet): keeper gets the bytes, checks them and
spawns them. An actor's own spawns are its own packages (t-19be20): two apps can have two different `ntwk-node`s.

## Decided with Colin, 2027-01-01 ("yes I agree, this is perfect")

- **Who may write commands.** The machine's ntwk has an owner, Colin, by his key in its genesis: the owner may do
  anything, and grants other keys less (which commands; optionally which packages, such as those published by the
  publisher key). Taking a grant back is another event.
- **The host and the actor.** All of keeper is the keeper actor: following the ntwk, supervising, answering collects.
  The host only starts Theater and spawns it, with its bootstrap as initial state.
- **One runtime a machine**, as now. A runtime that crashes gets its cause fixed.
- **Reaching it.** It listens as any ntwk does, but on loopback only, through a tunnel, until encrypted sync
  (t-219732) is in: a collect sends chains, and a chain can hold a secret today (t-dd47ba). Then it opens up.
- **Bootstrap.** keeper makes its own key on its first start. The owner's public key is a NixOS option in host's flake
  (a one-line file elsewhere). The ntwk's id comes from the owner and the machine's name, so there's none to copy.
- **Moving from today.** A clean break, on the fleet first: the new keeper runs there, and apps move to reading their
  initial state one at a time. The old keeper stays where it is until its apps have moved, then goes. No setup call
  or list file in the new one.

## First slice

On one fleet box: keeper following its machine's ntwk; start and stop of one actor by hash, with a restart policy
and its initial state; collect of its chain.
