//! The command line's actor (../src/cli.rs is its host): it signs what the owner says with the owner's
//! key, which only an actor can, and has the node keep it. ntwk-client, composed with it, does both.

#![no_std]

extern crate alloc;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value};

packr_guest::setup_guest!();

pack_types! {
    record event-file {
        id: string,
        file: list<u8>,
    }

    record event {
        id: string,
        author: string,
        sm: string,
        genesis: bool,
        parents: list<string>,
        body: list<u8>,
    }

    imports {
        // packr links an interface whole: this is all of it, used or not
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
    }

    exports {
        theater:simple/actor.init: func(config: value) -> result<_, string>,
        // once: the node to talk to. Answers the owner's key
        keeper:machine/cli.setup: func(node: string) -> result<string, string>,
        keeper:machine/cli.publish: func(ntwk: option<string>, parents: list<string>, body: list<u8>) -> result<string, string>,
    }
}

#[import(module = "ntwk:client/node", name = "use")]
fn node_use(node: String) -> Result<(), String>;
#[import(module = "ntwk:client/node", name = "key")]
fn node_key(name: String) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "publish")]
fn node_publish(key: String, sm: Value, parents: Vec<String>, body: Vec<u8>) -> Result<String, String>;

/// The person's key: one per key folder
const OWNER: &str = "ntwk-me";

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Result<(), String> {
    Ok(())
}

#[export(name = "keeper:machine/cli.setup")]
fn setup(node: String) -> Result<String, String> {
    node_use(node)?;
    node_key(OWNER.to_string())
}

#[export(name = "keeper:machine/cli.publish")]
fn publish(ntwk: Value, parents: Vec<String>, body: Vec<u8>) -> Result<String, String> {
    node_publish(OWNER.to_string(), ntwk, parents, body)
}
