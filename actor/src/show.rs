//! What's on a chain, in a line each. The payloads are theater's `ChainEventPayload`, whose cases are
//! named as in Rust.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use packr_guest::Value;

/// How long a value may be in a line
const WIDTH: usize = 160;

pub enum Seen {
    /// one of its exports was called: which, and with what
    Called(String, String),
    /// and what that answered
    Answered(String, String),
    /// or why it failed
    Failed(String, String),
    /// it called one of the host's functions
    Did(String),
    Logged(String),
    /// it's over, and why
    Ended(String),
    Other(String),
}

impl Seen {
    pub fn line(self) -> String {
        match self {
            Seen::Called(f, with) => format!("{f}({with})"),
            Seen::Answered(f, what) => format!("{f} answered {what}"),
            Seen::Failed(f, why) => format!("{f} failed: {why}"),
            Seen::Logged(what) => format!("log: {what}"),
            Seen::Ended(why) => format!("ended: {why}"),
            Seen::Did(what) | Seen::Other(what) => what,
        }
    }
}

fn case(v: &Value) -> (&str, Option<&Value>) {
    match v {
        Value::Variant { case_name, payload, .. } => (case_name, payload.first()),
        _ => ("", None),
    }
}

fn get<'a>(v: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    match v {
        Some(Value::Record { fields, .. }) => fields.iter().find(|(n, _)| n.replace('-', "_") == name).map(|(_, v)| v),
        _ => None,
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn short(v: Option<&Value>) -> String {
    cut(&v.map(value).unwrap_or_default(), WIDTH)
}

fn cut(x: &str, width: usize) -> String {
    let x = x.replace('\n', " ");
    match x.char_indices().nth(width) {
        Some((at, _)) => format!("{}...", &x[..at]),
        None => x,
    }
}

/// A call's arguments, without the brackets around them
fn args(v: Option<&Value>) -> String {
    match v {
        Some(Value::Tuple(all)) => cut(&list(all), WIDTH),
        v => short(v),
    }
}

pub fn seen(v: &Value, event_type: &str) -> Seen {
    let (kind, of) = case(v);
    match kind {
        "HostFunction" => {
            let (interface, function) = (text(get(of, "interface")), text(get(of, "function")));
            let input = get(of, "input");
            if interface == "theater:simple/self" && function == "log" {
                return Seen::Logged(match input {
                    Some(Value::Tuple(all)) => text(all.first()),
                    v => text(v),
                });
            }
            Seen::Did(format!("{interface}.{function}({}) = {}", args(input), short(get(of, "output"))))
        }
        "Wasm" => {
            let (kind, of) = of.map(case).unwrap_or(("", None));
            let f = text(get(of, "function_name"));
            match kind {
                "WasmCall" => Seen::Called(f, args(get(of, "params"))),
                "WasmResult" => Seen::Answered(f, short(get(of, "response"))),
                "WasmError" => Seen::Failed(f, text(get(of, "message"))),
                _ => Seen::Other(format!("{kind} {}", short(of))),
            }
        }
        "Lifecycle" => match of.map(case).unwrap_or(("", None)) {
            ("Terminated", of) => Seen::Ended(cause(get(of, "cause"))),
            (kind, _) => Seen::Other(kind.to_lowercase()),
        },
        _ => Seen::Other(event_type.to_string()),
    }
}

/// Why an actor ended (theater's TerminationCause)
fn cause(v: Option<&Value>) -> String {
    let (kind, of) = v.map(case).unwrap_or(("", None));
    match kind {
        "Panicked" => format!("panicked: {}", text(get(of, "error"))),
        "PeerKilled" => format!("with {}, which it's linked to", text(get(of, "peer"))),
        "" => "no cause given".to_string(),
        kind => kind.to_lowercase(),
    }
}

/// An error's text: a string's own, a variant's `case: detail`
pub fn error(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Variant { case_name, payload, .. } => match payload.first() {
            Some(p) => format!("{case_name}: {}", error(p)),
            None => case_name.clone(),
        },
        other => value(other),
    }
}

fn list(all: &[Value]) -> String {
    all.iter().map(value).collect::<Vec<_>>().join(", ")
}

/// A value, briefly
pub fn value(v: &Value) -> String {
    match v {
        Value::String(x) => format!("{:?}", cut(x, WIDTH)),
        Value::Bool(x) => x.to_string(),
        Value::U8(x) => x.to_string(),
        Value::U16(x) => x.to_string(),
        Value::U32(x) => x.to_string(),
        Value::U64(x) => x.to_string(),
        Value::S32(x) => x.to_string(),
        Value::S64(x) => x.to_string(),
        Value::List { items, .. } if matches!(items.first(), Some(Value::U8(_))) => format!("<{} bytes>", items.len()),
        Value::List { items, .. } => format!("[{}]", list(items)),
        Value::Option { value: None, .. } => "none".to_string(),
        Value::Option { value: Some(v), .. } => value(v),
        Value::Result { value: Ok(v), .. } => match &**v {
            Value::Tuple(all) if all.is_empty() => "ok".to_string(),
            v => format!("ok {}", value(v)),
        },
        Value::Result { value: Err(e), .. } => format!("err {}", error(e)),
        Value::Record { fields, .. } => {
            let all: Vec<String> = fields.iter().map(|(n, v)| format!("{n}: {}", value(v))).collect();
            format!("{{{}}}", all.join(", "))
        }
        Value::Variant { case_name, payload, .. } if payload.is_empty() => case_name.clone(),
        Value::Variant { case_name, payload, .. } => format!("{case_name}({})", list(payload)),
        Value::Tuple(all) => format!("({})", list(all)),
        other => format!("{other:?}"),
    }
}

/// `1s`, `1.5s`, `2m 5s`
pub fn duration(ms: u64) -> String {
    match ms {
        0..=59_999 if ms % 1000 == 0 => format!("{}s", ms / 1000),
        0..=59_999 => format!("{}.{}s", ms / 1000, ms % 1000 / 100),
        _ => format!("{}m {}s", ms / 60_000, ms % 60_000 / 1000),
    }
}
