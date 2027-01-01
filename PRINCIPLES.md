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
