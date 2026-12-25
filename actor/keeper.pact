// The keeper actor: the root of a machine's one runtime. It starts each app on its list as a child,
// calls its setup, and does both again when it dies: after a wait that doubles with each quick death
// in a row, until there have been too many. The host (src/) reads the list, and tells it when an
// app's home is free.
//
// Theater doesn't stop a dead actor's children, and an app's own would hold its store and its port.
// So this follows every spawn in the runtime to know whose each actor is, and stops what's left of an
// app before starting it again.

record app {
    name: string,
    // its root's manifest, whole: the package (a built-in) and the grant
    manifest: string,
    // the export its root is set up by, each time it starts, and what that's given
    setup: string,
    args: list<string>,
    // the interface the host's discovery calls every few seconds ("" for none): `events` counts
    // these calls instead of listing them
    peers: string,
}

record limits {
    // a death this soon after a start is a quick one
    quick-ms: u64,
    // stop trying after this many quick deaths in a row
    give-up-after: u32,
    // the wait before a restart: this, doubled for each quick death in a row after the first
    first-wait-ms: u64,
    // but no longer than this
    most-wait-ms: u64,
}

record status {
    name: string,
    // up; down (it'll be started again); given-up (it won't, until asked); waiting (for the host)
    state: string,
    // when it came to be so, ms since 1970
    since: u64,
    // times it's been started again
    restarts: u32,
    // its root actor, while up
    root: string,
    // why it's not up; or while it's up, why it was last down
    why: string,
}

record event {
    // ms since 1970
    at: u64,
    // the actor it happened to
    actor: string,
    what: string,
    // this many of the same in a row, the last of them then
    times: u32,
}

record actor-info {
    id: string,
    name: string,
    parent-id: option<string>,
}

variant spawn-failure {
    bad-manifest(string),
    wasm-fetch(string),
    handler-registry(string),
    wasm-invalid(string),
    interface-mismatch(string),
    missing-interface(string),
    missing-metadata(string),
    init-failed(string),
    child-panicked(string),
    child-stopped(string),
    timeout(string),
    internal(string),
}

variant runtime-error {
    permission-denied(string),
    runtime-unavailable,
    actor-not-found(string),
    invalid-argument(string),
    spawn-failed(spawn-failure),
    internal(string),
}

imports {
    theater:simple/self {
        log: func(msg: string),
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/runtime {
        spawn: func(manifest: string, init-state: option<value>, wasm-bytes: option<list<u8>>) -> result<string, runtime-error>,
        stop-actor: func(id: string) -> result<_, runtime-error>,
        list-actors: func() -> result<list<actor-info>, runtime-error>,
        subscribe-to-spawns: func() -> result<_, runtime-error>,
    }
    theater:simple/lifecycle {
        monitor-filtered: func(subject: string, filter: value) -> result<_, string>,
    }
    theater:simple/timer {
        set-interval: func(name: string, interval-ms: u64) -> result<string, string>,
        clear-interval: func(name: string) -> result<_, string>,
        now: func() -> u64,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // from the host: once, the list; every app is `waiting` until it's started
    keeper:keeper/apps.setup: func(apps: list<app>, limits: limits) -> result<_, string>,
    // its home is this process's now: keep it up from here on
    keeper:keeper/apps.start: func(name: string) -> result<_, string>,
    // it can't be started yet, and why
    keeper:keeper/apps.wait: func(name: string, why: string) -> result<_, string>,

    // from the host, for the one-shot commands
    keeper:keeper/apps.ls: func() -> result<list<status>, string>,
    // stop it if it's up, and start it now, its quick deaths forgotten
    keeper:keeper/apps.restart: func(name: string) -> result<_, string>,
    // its root's recent chain, oldest first, and what the keeper did about it
    keeper:keeper/apps.events: func(name: string) -> result<list<event>, string>,

    // an app's time to start again has come
    theater:simple/timer.handle-tick: func(name: string) -> result<_, string>,
    // an event on an app's root's chain
    theater:simple/lifecycle-handlers.handle-actor-event: func(subject: string, event-type: string, data: list<u8>) -> result<_, string>,
    // an actor was spawned, anywhere in the runtime
    theater:simple/runtime-handlers.handle-actor-spawn: func(id: string, name: string, parent-id: option<string>) -> result<_, string>,
}
