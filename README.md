# keeper

Keeps an ntwk machine's long-lived apps up: one Theater runtime per machine, with a root actor that
starts each app on its list and starts it again when it dies. So at least one node of each kind of
state machine is always up here, and a one-shot command always has someone to sync with.

Status: a design.

```text
keeper (one runtime per machine; launchd or systemd starts it)
  └── keeper                 root: the list, and restarts with backoff
       ├── agents-app        node + agent core + runner   (ntwk-agents)
       └── tickets-app       node + tickets core          (ntwk-tickets, later)
```

- **The list** names packages, not commands: each app's root wasm (from its flake), its home, its
  grant, and its setup. The host registers each as a built-in, and the apps may spawn only those
  (`built_in_only`).
- **Restarts** come from the lifecycle monitor, with backoff; after too many quick deaths the keeper
  stops trying and says so. Each app's root restarts its own children, as now.
- **Natively in Theater:** apps run as actors, not processes, with Theater's permissions and each
  actor's chain. They don't talk to each other, for now.
- **Managing it:** the keeper holds `inspect` and `mutate` over its tree, and answers `keeper ls`
  (each app: up or down, restarts, since when), `keeper restart <app>`, `keeper events <app>`.
- **One per machine:** it locks its folder, like a node store.
