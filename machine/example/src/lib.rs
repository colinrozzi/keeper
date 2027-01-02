//! An actor for keeper to run: it listens where its initial state says, and tells whoever connects what
//! that says.
//!
//! ```text
//! listen 127.0.0.1:8080
//! say hello
//! ```
//!
//! An actor for keeper is one wasm that takes its configuration as text in `init`, and gets nothing
//! after it. This one wants the grants `self` and `tcp allowed_listen = ["127.0.0.1:8080"]`.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types! {
    imports {
        theater:simple/self {
            log: func(msg: string),
        }
        theater:simple/tcp {
            listen: func(address: string) -> result<string, string>,
            activate: func(connection-id: string) -> result<_, string>,
            send: func(connection-id: string, data: list<u8>) -> result<u64, string>,
            close: func(connection-id: string) -> result<_, string>,
        }
    }

    exports {
        theater:simple/actor.init: func(config: value) -> result<_, string>,
        theater:simple/tcp-client.handle-connection: func(connection-id: string) -> result<_, string>,
        theater:simple/tcp-client.handle-connection-transfer: func(connection-id: string) -> result<_, string>,
        theater:simple/tcp-client.on-connect: func(connection-id: string, outcome: result<_, string>) -> result<_, string>,
        theater:simple/tcp-client.on-data: func(connection-id: string, data: list<u8>) -> result<_, string>,
        theater:simple/tcp-client.on-close: func(connection-id: string, reason: string) -> result<_, string>,
    }
}

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/tcp", name = "listen")]
fn listen(address: String) -> Result<String, String>;
#[import(module = "theater:simple/tcp", name = "activate")]
fn activate(conn: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "send")]
fn send(conn: String, data: Vec<u8>) -> Result<u64, String>;
#[import(module = "theater:simple/tcp", name = "close")]
fn close(conn: String) -> Result<(), String>;

static SAY: StateCell<String> = StateCell::new();

#[export(name = "theater:simple/actor.init")]
fn init(config: Value) -> Result<(), String> {
    let Value::String(config) = config else { return Err("wants its state as text".to_string()) };
    let line = |word: &str| config.lines().find_map(|l| l.strip_prefix(word)?.strip_prefix(' '));
    let address = line("listen").ok_or("its state has no line `listen <host:port>`")?;
    SAY.set(line("say").unwrap_or("hello").to_string());
    listen(address.to_string())?;
    log(format!("listening on {address}"));
    Ok(())
}

#[export(name = "theater:simple/tcp-client.handle-connection")]
fn handle_connection(conn: String) -> Result<(), String> {
    activate(conn.clone())?;
    send(conn.clone(), SAY.with(|s| format!("{s}\n")).into_bytes())?;
    close(conn)
}

#[export(name = "theater:simple/tcp-client.handle-connection-transfer")]
fn handle_connection_transfer(_conn: String) -> Result<(), String> {
    Ok(())
}

#[export(name = "theater:simple/tcp-client.on-connect")]
fn on_connect(_conn: String, _outcome: Value) -> Result<(), String> {
    Ok(())
}

#[export(name = "theater:simple/tcp-client.on-data")]
fn on_data(_conn: String, _data: Vec<u8>) -> Result<(), String> {
    Ok(())
}

#[export(name = "theater:simple/tcp-client.on-close")]
fn on_close(_conn: String, _reason: String) -> Result<(), String> {
    Ok(())
}
