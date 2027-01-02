//! An event of an actor's chain, in a line

use ntwk_host::theater::pack_bridge::{decode_value, Value};

/// How long a value may be in it
const WIDTH: usize = 160;

pub fn event(kind: &str, data: &[u8]) -> String {
    if data.is_empty() {
        return kind.to_string();
    }
    match decode_value(data) {
        Ok(v) => line(&v),
        Err(_) => format!("{kind}, {} bytes", data.len()),
    }
}

fn line(v: &Value) -> String {
    let (what, of) = match v {
        Value::Variant { payload, .. } => case(payload.first()),
        _ => ("", None),
    };
    let get = |name: &str| field(if what.is_empty() { inner(v) } else { of }, name);
    let text = |name: &str| match get(name) {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    };
    let short = |name: &str| get(name).map(|v| cut(&value(v))).unwrap_or_default();
    match what {
        "WasmCall" => format!("{} called with {}", text("function_name"), short("params")),
        "WasmResult" => format!("{} answered {}", text("function_name"), short("response")),
        "WasmError" => format!("{} failed: {}", text("function_name"), text("message")),
        "Terminated" => format!("ended: {}", short("cause")),
        "" if get("interface").is_some() => match (text("interface").as_str(), text("function").as_str(), get("input")) {
            ("theater:simple/self", "log", Some(said)) => format!("log: {}", cut(&said_by(said))),
            (interface, function, _) => format!("{interface}.{function} with {} = {}", short("input"), short("output")),
        },
        _ => cut(&value(v)),
    }
}

/// What a log's input says: its text, alone or as a list of one
fn said_by(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Tuple(all) if all.len() == 1 => said_by(&all[0]),
        v => value(v),
    }
}

fn inner(v: &Value) -> Option<&Value> {
    case(Some(v)).1
}

fn case(v: Option<&Value>) -> (&str, Option<&Value>) {
    match v {
        Some(Value::Variant { case_name, payload, .. }) => (case_name, payload.first()),
        _ => ("", None),
    }
}

fn field<'a>(v: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    match v {
        Some(Value::Record { fields, .. }) => fields.iter().find(|(n, _)| n.replace('-', "_") == name).map(|(_, v)| v),
        _ => None,
    }
}

fn cut(x: &str) -> String {
    let x = x.replace('\n', " ");
    match x.char_indices().nth(WIDTH) {
        Some((at, _)) => format!("{}...", &x[..at]),
        None => x,
    }
}

fn list(all: &[Value]) -> String {
    // no more than can be shown: a list of bytes can be long
    let shown: Vec<String> = all.iter().take(WIDTH).map(value).collect();
    shown.join(", ")
}

fn value(v: &Value) -> String {
    match v {
        Value::String(x) => format!("{x:?}"),
        Value::Bool(x) => x.to_string(),
        Value::U8(x) => x.to_string(),
        Value::U16(x) => x.to_string(),
        Value::U32(x) => x.to_string(),
        Value::U64(x) => x.to_string(),
        Value::S32(x) => x.to_string(),
        Value::S64(x) => x.to_string(),
        Value::Bytes(x) => format!("<{} bytes>", x.len()),
        Value::List { items, .. } => format!("[{}]", list(items)),
        Value::Tuple(all) => format!("({})", list(all)),
        Value::Option { value: None, .. } => "none".to_string(),
        Value::Option { value: Some(v), .. } => value(v),
        Value::Result { value: Ok(v), .. } => format!("ok {}", value(v)),
        Value::Result { value: Err(e), .. } => format!("err {}", value(e)),
        Value::Record { fields, .. } => {
            let all: Vec<String> = fields.iter().map(|(n, v)| format!("{n}: {}", value(v))).collect();
            format!("{{{}}}", all.join(", "))
        }
        Value::Variant { case_name, payload, .. } if payload.is_empty() => case_name.clone(),
        Value::Variant { case_name, payload, .. } => format!("{case_name}({})", list(payload)),
        other => format!("{other:?}"),
    }
}
