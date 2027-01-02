//! What keeper has to know of an actor's events: that its init is done, and that it ended. The payloads
//! are Theater's `ChainEventPayload`, whose cases are named as in Rust

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use packr_guest::{decode, Value};

use crate::host::{case, field, text};

const INIT: &str = "theater:simple/actor.init";

pub enum Seen {
    /// its init answered ok
    Ready,
    /// it ended: why, and its last word if it ended by itself
    Ended(String, Option<Vec<u8>>),
    Other,
}

pub fn seen(data: &[u8]) -> Seen {
    let Ok(v) = decode(data) else { return Seen::Other };
    let (kind, of) = case(Some(&v));
    let (what, of) = case(of);
    match (kind, what) {
        ("Wasm", "WasmResult") if text(field(of, "function_name")) == INIT => match field(of, "response") {
            Some(Value::Result { value: Err(_), .. }) => Seen::Other,
            _ => Seen::Ready,
        },
        ("Lifecycle", "Terminated") => match case(field(of, "cause")) {
            ("Completed", of) => {
                let word = match field(of, "final_state") {
                    Some(Value::Option { value: Some(b), .. }) => b.as_bytes().map(|b| b.into_owned()),
                    _ => None,
                };
                Seen::Ended("it ended by itself".to_string(), word)
            }
            ("Panicked", of) => Seen::Ended(text(field(of, "error")), None),
            ("PeerKilled", of) => Seen::Ended(format!("ended with {}", text(field(of, "peer"))), None),
            (cause, _) => Seen::Ended(cause.to_lowercase(), None),
        },
        _ => Seen::Other,
    }
}
