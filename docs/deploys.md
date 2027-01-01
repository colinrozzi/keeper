# Deploys through the keeper actor

A design, not built yet. Ticket t-6f29d2.

## What it's for

Colin, 2026-12-31: "I think something closer to root might actually be the ideal, where we could have an actor that
could start and manage other actors. That way whenever we want to deploy something new to the node, we don't go
through a full rebuild and redeploy, but rather just like an update in a ntwk, and the previous actor gets taken down
and the new one put in".

And, of root and keeper (host's root actor on server2, and this): "I think yes, root and keeper do converge into one
supervisor."

## Why keeper, not root

Both are a Theater runtime with one actor that starts and manages the rest. keeper's already runs on every machine,
and already does the ntwk part (each app's node, its peers). root's instructions come from manifests signed by an
approver; keeper's from a local list. The step from here to what Colin describes is smaller: keeper's actor follows
one more ntwk. From root, the ideas come, not the code: keeping the last version to go back to, and a say over who
may change what runs. When this works, server2's services move onto keeper, and root and its deployer go.

## How

- **What runs is in an ntwk**, a deploy ntwk that each machine's keeper follows: an app, by name, is a pack by its
  hash, with its grant. A change is an event; nothing is written on the machine by hand.
- **The keeper actor makes the change, one app at a time.** It gets the bytes by their hash (from packs, or
  store-ntwk), checks them, stops the old app and starts the new one in the same home. The others don't notice.
- **It keeps the last version.** Going back is the same change, the other way.
- **Each change is on its chain**: what, from what, on whose event.
- **A rebuild is for what's under it**: Theater, the keeper binary and its actor, and the NixOS host. Rarely.

## Not decided

- **New bytes in a running runtime.** Today keeper builds each app's packages in by name at the start, and nothing
  can spawn anything else. A swap needs the runtime to take a pack by its hash while it runs. Likely a Theater
  change: Colin's to read.
- **One `ntwk-node` a keeper.** Two apps with different nodes are refused, so moving one app's node moves everyone's.
  Either each app brings its own, or the node changes with the keeper.
- **Who may write a deploy event.** Every event is signed already; the question is what each key may change. Likely
  the deploy ntwk's rules (Colin anything; a narrower deploy key for what's published from a tag on main).
- **Stop, then start, or the other way.** Two versions can't hold one port or one home; stop first, and go back if the
  new one doesn't come up, to begin with.
- **A new version reads the old one's home.** Whether an app migrates what it finds is the app's.
- **Per machine or per role** (every fleet box runs packs; one runs git-ntwk's adapter).
- **Secrets** stay files on the machine, placed once; a deploy event never carries one (t-dd47ba for the rest).

## First slice

After store-ntwk runs on the fleet (Colin, 2026-12-31: "should this follow after the storage ntwk"), so that bytes
by their hash are there whichever machines are up.

One fleet box; a deploy ntwk with one app in it; the keeper actor swaps it when its event changes, and goes back when
the new one doesn't start.
