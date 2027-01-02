//! Fetches one package for keeper: gets its URL, checks its size and sha256, writes it, and ends.
//!
//! Theater's http `request` holds its caller until it's done. That's as it should be for an actor with
//! nothing else to do, so that's what this is: keeper starts one for each fetch, goes on, and hears
//! how it went from its end. A stop meanwhile kills it.
//!
//! Its initial state is the URL, the sha256's hex, the size, and the file to write, a line each. Its
//! last word (`shutdown`'s data) is `ok`; `no <why>`, if trying again can't help; or `again <why>`.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};

packr_guest::setup_guest!();

pack_types! {
    record http-header {
        name: string,
        value: string,
    }

    record http-request {
        method: string,
        url: string,
        headers: list<http-header>,
        body: option<list<u8>>,
    }

    record http-response {
        status: u16,
        headers: list<http-header>,
        body: option<list<u8>>,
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

    imports {
        theater:simple/self {
            shutdown: func(data: option<list<u8>>) -> result<_, string>,
        }
        theater:simple/http-client {
            request: func(req: http-request) -> result<http-response, string>,
        }
        theater:simple/filesystem {
            write-file-durable: func(path: string, content: list<u8>) -> result<_, filesystem-error>,
        }
    }

    exports {
        theater:simple/actor.init: func(config: value) -> result<_, string>,
    }
}

#[import(module = "theater:simple/self", name = "shutdown")]
fn shutdown(data: Value) -> Value;
#[import(module = "theater:simple/http-client", name = "request")]
fn request(req: Value) -> Value;
#[import(module = "theater:simple/filesystem", name = "write-file-durable")]
fn write_file(path: String, content: Value) -> Value;

enum Not {
    Ever(String),
    Now(String),
}

fn fetch(config: &str) -> Result<(), Not> {
    let words: Vec<&str> = config.lines().collect();
    let [url, sha256, size, path] = words[..] else { return Err(Not::Ever("the fetcher wants a URL, a sha256, a size and a file".to_string())) };
    let size: usize = size.parse().map_err(|_| Not::Ever(format!("{size:?} isn't a size")))?;

    let bytes = || ValueType::List(Box::new(ValueType::U8));
    let req = Value::Record {
        type_name: "http-request".to_string(),
        fields: vec![
            ("method".to_string(), Value::String("GET".to_string())),
            ("url".to_string(), Value::String(url.to_string())),
            ("headers".to_string(), Value::List { elem_type: ValueType::Record("http-header".to_string()), items: vec![] }),
            ("body".to_string(), Value::Option { inner_type: bytes(), value: None }),
        ],
    };
    let response = match request(req) {
        Value::Result { value: Ok(v), .. } => *v,
        Value::Result { value: Err(e), .. } => {
            let why = match *e {
                Value::String(why) => why,
                other => format!("{other:?}"),
            };
            // its grant reads no more than the size (../../actor), and goes to no host but those allowed
            if why.contains("larger than max_response_bytes") {
                return Err(Not::Ever(format!("{url} is larger than the {size} bytes the start says")));
            }
            if why.contains("not in allowed_hosts") || why.contains("from https to http") {
                return Err(Not::Ever(why));
            }
            return Err(Not::Now(format!("{url}: {why}")));
        }
        other => return Err(Not::Now(format!("{url}: {other:?}"))),
    };
    let Value::Record { fields, .. } = response else { return Err(Not::Now(format!("{url}: not a response"))) };
    let mut body = Vec::new();
    for (name, v) in fields {
        match (name.as_str(), v) {
            ("status", Value::U16(200)) => {}
            ("status", v) => {
                let status = if let Value::U16(n) = v { n } else { 0 };
                return Err(Not::Now(format!("{url} answered {status}")));
            }
            ("body", Value::Option { value: Some(b), .. }) => {
                body = match *b {
                    Value::Bytes(b) => b,
                    other => other.as_bytes().map(|b| b.into_owned()).unwrap_or_default(),
                }
            }
            _ => {}
        }
    }
    if body.len() != size {
        return Err(Not::Ever(format!("{url} is {} bytes, and the start says {size}", body.len())));
    }
    // an id is the sha256 of a text: of any bytes, as here
    let id = ntwk_event::id_of(&body);
    if ntwk_event::hex_of_id(&id) != Some(sha256) {
        return Err(Not::Ever(format!("{url} has {id}, and the start says sha256:{sha256}")));
    }
    match write_file(path.to_string(), Value::Bytes(body)) {
        Value::Result { value: Ok(_), .. } => Ok(()),
        other => Err(Not::Now(format!("writing {path}: {other:?}"))),
    }
}

#[export(name = "theater:simple/actor.init")]
fn init(config: Value) -> Value {
    let said = match &config {
        Value::String(text) => match fetch(text) {
            Ok(()) => "ok".to_string(),
            Err(Not::Ever(why)) => format!("no {why}"),
            Err(Not::Now(why)) => format!("again {why}"),
        },
        _ => "no the fetcher wants its state as text".to_string(),
    };
    shutdown(Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: Some(Box::new(Value::Bytes(said.into_bytes()))) });
    Value::Result { ok_type: ValueType::Tuple(vec![]), err_type: ValueType::String, value: Ok(Box::new(Value::Tuple(vec![]))) }
}
