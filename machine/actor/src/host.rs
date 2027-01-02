//! What the host and the packages linked in do, with plain types

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{import, Value, ValueType};

#[import(module = "theater:simple/self", name = "log")]
pub fn log(msg: String);
#[import(module = "theater:simple/self", name = "self")]
pub fn self_id() -> String;
#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;
#[import(module = "theater:simple/runtime", name = "spawn")]
fn rt_spawn(manifest: String, init_state: Value, wasm: Value, options: Value) -> Value;
#[import(module = "theater:simple/runtime", name = "stop-actor")]
fn rt_stop(id: String) -> Value;
#[import(module = "theater:simple/runtime", name = "kill-actor")]
fn rt_kill(id: String) -> Value;
#[import(module = "theater:simple/lifecycle", name = "link")]
pub fn link(subject: String) -> Result<(), String>;
#[import(module = "theater:simple/timer", name = "set-interval")]
pub fn set_interval(name: String, interval_ms: u64) -> Result<String, String>;
#[import(module = "theater:simple/timer", name = "now")]
pub fn now() -> u64;
#[import(module = "theater:simple/filesystem", name = "read-file")]
fn fs_read(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "exists")]
fn fs_exists(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "create-dir")]
fn fs_create_dir(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "delete-file")]
fn fs_delete(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "write-file-durable")]
fn fs_write(path: String, content: Value) -> Value;
#[import(module = "theater:simple/message-server-host", name = "register")]
pub fn register() -> Result<(), String>;

#[import(module = "ntwk:client/node", name = "use")]
pub fn node_use(node: String) -> Result<(), String>;
#[import(module = "ntwk:client/node", name = "publish")]
fn node_publish(key: String, sm: Value, parents: Vec<String>, body: Vec<u8>) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "events")]
fn node_events(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/node", name = "watch")]
fn node_watch(watcher: String, sms: Value, since: Value) -> Result<String, String>;
#[import(module = "ntwk:client/identity", name = "node-key")]
fn own_key() -> Value;
#[import(module = "ntwk:client/store", name = "list")]
fn store_list(ntwk: String, after: u64) -> Value;
#[import(module = "ntwk:client/events", name = "notification")]
fn events_notification(message: Vec<u8>) -> Value;

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn none(t: ValueType) -> Value {
    Value::Option { inner_type: t, value: None }
}

fn some(t: ValueType, v: Value) -> Value {
    Value::Option { inner_type: t, value: Some(Box::new(v)) }
}

fn bytes() -> ValueType {
    ValueType::List(Box::new(ValueType::U8))
}

pub fn field<'a>(v: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    match v {
        Some(Value::Record { fields, .. }) => fields.iter().find(|(n, _)| n.replace('-', "_") == name).map(|(_, v)| v),
        _ => None,
    }
}

pub fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn items(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::List { items, .. }) => items,
        _ => &[],
    }
}

/// A variant's case, and what it holds
pub fn case(v: Option<&Value>) -> (&str, Option<&Value>) {
    match v {
        Some(Value::Variant { case_name, payload, .. }) => (case_name, payload.first()),
        _ => ("", None),
    }
}

/// An error's text: a string's own, a variant's `case: detail`
fn error(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Variant { case_name, payload, .. } => match payload.first() {
            Some(p) => format!("{case_name}: {}", error(p)),
            None => case_name.clone(),
        },
        other => format!("{other:?}"),
    }
}

fn result(v: Value) -> Result<Value, String> {
    match v {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(error(&e)),
        other => Err(format!("{other:?}")),
    }
}

pub fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    Value::Result {
        ok_type,
        err_type: ValueType::String,
        value: match r {
            Ok(v) => Ok(Box::new(v)),
            Err(e) => Err(Box::new(Value::String(e))),
        },
    }
}

pub fn unit(r: Result<(), String>) -> Value {
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

// ── actors ──────────────────────────────────────────────────────────────────

/// Call an actor's export, within this many ms
pub fn call(actor: &str, f: &str, args: Vec<Value>, ms: u64) -> Result<Value, String> {
    let options = Value::Record { type_name: "call-options".to_string(), fields: vec![("timeout-ms".to_string(), some(ValueType::U64, Value::U64(ms)))] };
    result(rpc_call(actor.to_string(), f.to_string(), Value::Tuple(args), some(ValueType::Record("call-options".to_string()), options)))
}

fn id_of(v: Result<Value, String>) -> Result<String, String> {
    match v? {
        Value::String(id) => Ok(id),
        other => Err(format!("{other:?}")),
    }
}

fn spawn_options(monitor: Value, wait: bool) -> Value {
    Value::Record { type_name: "spawn-options".to_string(), fields: vec![("monitor".to_string(), monitor), ("wait".to_string(), Value::Bool(wait))] }
}

/// Spawn one of the host's own packages, and wait for its init
pub fn spawn(manifest: &str) -> Result<String, String> {
    let options = spawn_options(none(ValueType::String), true);
    id_of(result(rt_spawn(format!("inline:{manifest}"), none(ValueType::String), none(bytes()), options)))
}

/// Spawn and watch an actor, and don't wait for its init. Without bytes, it's one of the host's own
pub fn spawn_watched(manifest: &str, state: &str, wasm: Option<Vec<u8>>, filter: Value) -> Result<String, String> {
    let options = spawn_options(some(filter.infer_type(), filter), false);
    let wasm = match wasm {
        Some(b) => some(bytes(), Value::Bytes(b)),
        None => none(bytes()),
    };
    id_of(result(rt_spawn(format!("inline:{manifest}"), some(ValueType::String, s(state)), wasm, options)))
}

/// Stop an actor, its port and files free once this is back: some seconds at most, if it won't
pub fn stop(id: &str) {
    if let Err(e) = result(rt_stop(id.to_string())) {
        log(format!("stopping {id}: {e}"));
    }
}

/// End one at once, whatever it's doing
pub fn kill(id: &str) {
    if let Err(e) = result(rt_kill(id.to_string())) {
        log(format!("killing {id}: {e}"));
    }
}

// ── files ───────────────────────────────────────────────────────────────────

pub fn create_dir(path: &str) -> Result<(), String> {
    result(fs_create_dir(path.to_string())).map(|_| ())
}

pub fn write(path: &str, content: Vec<u8>) -> Result<(), String> {
    result(fs_write(path.to_string(), Value::Bytes(content))).map(|_| ())
}

pub fn delete(path: &str) -> Result<(), String> {
    result(fs_delete(path.to_string())).map(|_| ())
}

/// None: there's no such file
pub fn read(path: &str) -> Result<Option<Vec<u8>>, String> {
    if result(fs_exists(path.to_string()))? != Value::Bool(true) {
        return Ok(None);
    }
    Ok(Some(match result(fs_read(path.to_string()))? {
        Value::Bytes(b) => b,
        other => other.as_bytes().map(|b| b.into_owned()).ok_or("not bytes")?,
    }))
}

// ── the node ────────────────────────────────────────────────────────────────

/// An event the node has told of
pub struct Stored {
    pub pos: u64,
    pub id: String,
    pub author: String,
    pub parents: Vec<String>,
}

/// The node's key: its name, to sign with, and its public half
pub fn node_key() -> Result<(String, String), String> {
    let k = result(own_key())?;
    Ok((text(field(Some(&k), "name")), text(field(Some(&k), "key"))))
}

pub fn publish(key: &str, ntwk: &str, parent: &str, body: Vec<u8>) -> Result<String, String> {
    node_publish(key.to_string(), some(ValueType::String, s(ntwk)), vec![parent.to_string()], body)
}

/// The position of the last event the node has of this ntwk: 0 if none
pub fn last(ntwk: &str) -> Result<u64, String> {
    let mut at = 0;
    loop {
        let page = result(store_list(ntwk.to_string(), at))?;
        if let Some(Value::U64(n)) = field(Some(&page), "last") {
            at = *n;
        }
        if field(Some(&page), "more") != Some(&Value::Bool(true)) {
            return Ok(at);
        }
    }
}

/// Be told of this ntwk's events, from the first
pub fn watch(ntwk: &str) -> Result<(), String> {
    let ntwks = Value::List { elem_type: ValueType::String, items: vec![s(ntwk)] };
    node_watch(self_id(), some(ValueType::List(Box::new(ValueType::String)), ntwks), some(ValueType::U64, Value::U64(0))).map(|_| ())
}

pub fn notification(message: Vec<u8>) -> Vec<Stored> {
    let Value::Option { value: Some(n), .. } = events_notification(message) else { return Vec::new() };
    let read = |e: &Value| Stored {
        pos: if let Some(Value::U64(n)) = field(Some(e), "pos") { *n } else { 0 },
        id: text(field(Some(e), "id")),
        author: text(field(Some(e), "author")),
        parents: items(field(Some(e), "parents")).iter().map(|p| text(Some(p))).collect(),
    };
    items(field(Some(&n), "stored")).iter().map(read).collect()
}

pub fn body(id: &str) -> Result<Vec<u8>, String> {
    let all = result(node_events(vec![id.to_string()]))?;
    let e = items(Some(&all)).first().ok_or_else(|| format!("the node doesn't have {id}"))?;
    field(Some(e), "body").and_then(|b| b.as_bytes()).map(|b| b.into_owned()).ok_or_else(|| format!("{id} has no body"))
}
