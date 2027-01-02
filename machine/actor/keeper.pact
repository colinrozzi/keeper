// keeper: the one actor a machine's host starts. It follows its machine's ntwk, runs what the owner's
// commands there say to, and says there what became of it (../events has the words).
//
// It has no interface of its own: it's told through the ntwk, and configured by its initial state.

record spawn-options {
    monitor: option<value>,
    wait: bool,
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

variant filesystem-error {
    not-found(string),
    permission-denied(string),
    already-exists(string),
    not-a-directory(string),
    is-a-directory(string),
    invalid-path(string),
    io-error(string),
}

record channel-accept {
    accepted: bool,
    message: option<list<u8>>,
}

// ntwk-client's (ntwk's client/client.pact)
record event {
    id: string,
    author: string,
    sm: string,
    genesis: bool,
    parents: list<string>,
    body: list<u8>,
}

record event-file {
    id: string,
    file: list<u8>,
}

record stored {
    pos: u64,
    id: string,
    sm: string,
    author: string,
    parents: list<string>,
}

record notification {
    watch: string,
    stored: list<stored>,
}

record node-key {
    name: string,
    key: string,
}

record listed {
    ids: list<string>,
    last: u64,
    more: bool,
}

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/runtime {
        spawn: func(manifest: string, init-state: option<value>, wasm-bytes: option<list<u8>>, options: spawn-options) -> result<string, runtime-error>,
        stop-actor: func(id: string) -> result<_, runtime-error>,
        kill-actor: func(id: string) -> result<_, runtime-error>,
    }
    theater:simple/lifecycle {
        link: func(subject: string) -> result<_, string>,
    }
    theater:simple/timer {
        set-interval: func(name: string, interval-ms: u64) -> result<string, string>,
        now: func() -> u64,
    }
    theater:simple/filesystem {
        read-file: func(path: string) -> result<list<u8>, filesystem-error>,
        exists: func(path: string) -> result<bool, filesystem-error>,
        create-dir: func(path: string) -> result<_, filesystem-error>,
        delete-file: func(path: string) -> result<_, filesystem-error>,
        write-file-durable: func(path: string, content: list<u8>) -> result<_, filesystem-error>,
    }
    theater:simple/message-server-host {
        register: func() -> result<_, string>,
    }
    // packr links an interface whole: these are all of each, used or not
    ntwk:client/node {
        use: func(node: string) -> result<_, string>,
        key: func(name: string) -> result<string, string>,
        publish: func(key: string, sm: option<string>, parents: list<string>, body: list<u8>) -> result<string, string>,
        admit: func(file: list<u8>) -> result<string, string>,
        files: func(ids: list<string>) -> result<list<event-file>, string>,
        events: func(ids: list<string>) -> result<list<event>, string>,
        watch: func(watcher: string, sms: option<list<string>>, since: option<u64>) -> result<string, string>,
        unwatch: func(watch: string) -> result<_, string>,
    }
    ntwk:client/identity {
        node-key: func() -> result<node-key, string>,
        vouch: func(person: string) -> result<list<u8>, string>,
    }
    ntwk:client/store {
        has: func(ids: list<string>) -> result<list<bool>, string>,
        list: func(ntwk: string, after: u64) -> result<listed, string>,
    }
    ntwk:client/events {
        read: func(text: list<u8>) -> result<event, string>,
        notification: func(message: list<u8>) -> option<notification>,
    }
}

exports {
    // its initial state is its bootstrap, as text (../events: Bootstrap)
    theater:simple/actor.init: func(config: value) -> result<_, string>,
    theater:simple/timer.handle-tick: func(name: string) -> result<_, string>,
    theater:simple/lifecycle-handlers.handle-actor-event: func(subject: string, event-type: string, data: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-send: func(message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-request: func(request-id: string, message: list<u8>) -> result<option<list<u8>>, string>,
    theater:simple/message-server-client.handle-channel-open: func(channel-id: string, message: list<u8>) -> result<channel-accept, string>,
    theater:simple/message-server-client.handle-channel-message: func(channel-id: string, message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-channel-close: func(channel-id: string) -> result<_, string>,
}
