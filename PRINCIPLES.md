# Principles

The decisions that shape keeper, with the reason for each, so they don't have to be found again. Judge
a change by these. When a change makes a new decision of this kind, add it here in the same PR.

Each one says what was decided, why, what it means in practice, and where it was decided.

## An app ships all it runs, and keeper doesn't know what that is

An app's spawns are its own packages, by its own names, from its own folder. Two apps may each have an
`ntwk-node`, in different bytes, and each gets its own.

**Why:** Colin: "I don't even think keeper should know that its children are starting ntwk nodes, like
not terribly important, I do think each app should ship a copy. I think if the node is something
separate to be managed, we should rethink the architecture. seems like the way we are moving there are
many many ntwks with many different apps, and forcing them into one is going to be hard. I think we
should think of them more like tcp connections than we do a runtime".

**So:** nothing in keeper compares, shares or names what apps spawn, and moving one app to a new node
moves no other. A node is an app's, as a connection is.

*Colin, 2027-01-01 (ticket t-19be20).*

## An app's actors spawn only that app's packages

What isn't among an app's packages (its root, and its `spawns`) is refused to every actor in the app,
though another app has it. The keeper itself can spawn only the roots.

**Why:** the list says what runs on the machine, so nothing outside it should. And a name found in
another app's folder would tie the two together again.

**So:** each app's root gets a runtime handler with its app's packages in it. Theater makes a child's
handlers from its spawner's, so everything under the root has the same one, and no manifest can ask
for another (src/spawns.rs). An app that needs a package ships it.

*Decided in building, ticket t-19be20. That only what's on the list can spawn is from before.*

## A package is a URL and its sha256

A start on a machine's ntwk names where its package is, its sha256 and its size. keeper fetches it, and runs it
only if both match what the owner signed. It keeps a copy, named by its hash and checked at each use.

**Why:** Colin: "I think I agree with what you said before, where the keeper just pulls from a url plus its
sha256, so that we can publish it from github or packs or in the future, an http interface over store". The
hash is what's trusted, so it doesn't matter who serves it, and nothing else has to run for keeper to start
an actor again.

**So:** keeper knows of no store, and where packages are published changes nothing in it. What it fetches
from is still a short list of hosts, over https, as a URL is a request made from inside the machine's network.
Chains aren't put anywhere else either: a collect's answer is one event, with as much as one holds.

*Colin, 2027-01-01 (ticket t-ffb054d601ce). The list of hosts was decided in its plan.*

## What waits is an actor of its own

keeper waits for no actor's init and no download. An actor is spawned without waiting, watched from its first
event; a download is an actor whose whole life is that download (machine/fetcher).

**Why:** Colin: "I really like the b plan a lot, i feel like that is the ideal handling of that theater
principle. the goal is that the entire runtime does not lock up, not that any specific actor doesn't wait. I
think having actors that wait on things like that actually makes a lot of sense and simplifies implementations
a lot of the time". keeper itself is the one that mustn't: it has stops to obey.

**So:** the fetcher is plain code from top to bottom, and stopping a download is killing an actor. Something
else that takes its time should be one too, not a state in keeper.

*Colin, 2027-01-01 (ticket t-ffb054d601ce).*

## A start that fails is an end like any other

An init that errs, or isn't done in 30 s, is `failed`, and then the restart policy says what's next, as after a
death: each counts as a quick one. What can't change by trying is left at once: a wrong hash or size, a host or a
grant that isn't allowed.

**Why:** the usual reason for an init to fail for a moment is that something it needs isn't there yet, as the
port of the actor it replaces. And the policy is the owner's: one that says `never` is obeyed here too. A
server that's down isn't the actor's doing, so a fetch is tried until it works and counts for nothing.

*Decided in building, ticket t-ffb054d601ce.*
