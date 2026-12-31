//! The keeper actor: see keeper.pact.
//!
//! Nothing here holds the state while it calls out: spawning an app or calling its setup takes a
//! while, and what happens meanwhile (its chain, its spawns, a death) is waiting when that's done.

#![no_std]

extern crate alloc;

mod show;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{decode, export, import, pack_types, Value, ValueType};
use show::Seen;
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "keeper.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);

#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;

#[import(module = "theater:simple/runtime", name = "spawn")]
fn rt_spawn(manifest: String, init_state: Value, wasm: Value) -> Value;
#[import(module = "theater:simple/runtime", name = "stop-actor")]
fn rt_stop(id: String) -> Value;
#[import(module = "theater:simple/runtime", name = "subscribe-to-spawns")]
fn rt_spawns() -> Value;
#[import(module = "theater:simple/runtime", name = "list-actors")]
fn rt_actors() -> Value;

#[import(module = "theater:simple/lifecycle", name = "monitor-filtered")]
fn monitor(subject: String, filter: Value) -> Result<(), String>;

#[import(module = "theater:simple/timer", name = "set-interval")]
fn set_interval(name: String, interval_ms: u64) -> Result<String, String>;
#[import(module = "theater:simple/timer", name = "clear-interval")]
fn clear_interval(name: String) -> Result<(), String>;
#[import(module = "theater:simple/timer", name = "now")]
fn now() -> u64;

/// How long an app's setup may take. The keeper does nothing else meanwhile
const SETUP_MS: u64 = 60_000;

/// How much of an app's chain is kept
const EVENTS: usize = 200;

/// How early a timer may go off, by the wall clock
const EARLY_MS: u64 = 50;

/// The fewest actors known of before the gone ones are forgotten
const KIN: usize = 64;

struct Event {
    at: u64,
    actor: String,
    what: String,
    times: u32,
}

struct App {
    manifest: String,
    setup: String,
    args: Vec<String>,
    peers: String,
    /// up, down, given-up or waiting
    state: &'static str,
    since: u64,
    restarts: u32,
    /// its root actor: "" while it's not up
    root: String,
    /// the root before that, whose spawns may not all have been heard of
    last_root: String,
    why: String,
    /// quick deaths in a row
    quick: u32,
    /// while down: when to start it again
    due: u64,
    events: VecDeque<Event>,
    /// by root, what's happened since the host's last peer call to it began, if that isn't over. The
    /// last root's own events may still come once the next is up
    during: BTreeMap<String, Vec<String>>,
}

struct Limits {
    quick: u64,
    give_up_after: u32,
    first_wait: u64,
    most_wait: u64,
}

struct State {
    apps: BTreeMap<String, App>,
    limits: Limits,
    /// whose each actor is: its app, and the root it's under (or is)
    kin: BTreeMap<String, (String, String)>,
    /// forget the gone ones when there are this many
    prune_at: usize,
}

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn none(t: ValueType) -> Value {
    Value::Option { inner_type: t, value: None }
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::List { items, .. }) => items,
        _ => &[],
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn number(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::U64(n)) => *n,
        Some(Value::U32(n)) => *n as u64,
        _ => 0,
    }
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn unit(r: Result<(), String>) -> Value {
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

/// A host call's answer, its error as text
fn result(v: Value) -> Result<Value, String> {
    match v {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(show::error(&e)),
        other => Err(show::value(&other)),
    }
}

fn call(actor: &str, f: &str, args: Vec<Value>, ms: u64) -> Result<Value, String> {
    let timeout = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(ms))) };
    let options = Value::Option { inner_type: ValueType::Record("call-options".to_string()), value: Some(Box::new(rec("call-options", vec![("timeout-ms", timeout)]))) };
    result(rpc_call(actor.to_string(), f.to_string(), Value::Tuple(args), options))
}

/// With an app of the list
fn with<R>(name: &str, f: impl FnOnce(&mut App) -> R) -> Result<R, String> {
    if !STATE.is_set() {
        return Err("not set up".to_string());
    }
    STATE.with_mut(|st| st.apps.get_mut(name).map(f)).ok_or_else(|| format!("no app {name} on the list"))
}

// ── what happened ───────────────────────────────────────────────────────────

impl App {
    fn note(&mut self, at: u64, actor: &str, what: String) {
        if let Some(last) = self.events.back_mut() {
            if last.what == what && last.actor == actor {
                last.at = at;
                last.times += 1;
                return;
            }
        }
        if self.events.len() == EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(Event { at, actor: actor.to_string(), what, times: 1 });
    }

    /// An event of its root's chain. The host's peer calls come every few seconds, so one that went
    /// well is only counted, though what the app logged during it is kept. One that failed, or that it
    /// died in, is listed with what happened during it
    fn saw(&mut self, at: u64, actor: &str, seen: Seen) {
        let is_peers = |f: &str| !self.peers.is_empty() && f.strip_prefix(self.peers.as_str()).is_some_and(|f| f.starts_with('.'));
        match (seen, self.during.contains_key(actor)) {
            (Seen::Called(f, _), false) if is_peers(&f) => {
                self.during.insert(actor.to_string(), Vec::new());
            }
            (Seen::Answered(f, _), true) if is_peers(&f) => {
                self.during.remove(actor);
                self.note(at, actor, format!("{}: calls from the keeper's host, answered", self.peers));
            }
            // stopped by the keeper, not by what it was doing: the call it was cut off in is no news
            (Seen::Ended(why), true) if why == "stopped" => {
                self.during.remove(actor);
                self.note(at, actor, Seen::Ended(why).line());
            }
            (seen @ (Seen::Failed(..) | Seen::Ended(_)), true) => {
                for what in self.during.remove(actor).unwrap_or_default() {
                    self.note(at, actor, what);
                }
                self.note(at, actor, seen.line());
            }
            (seen @ Seen::Logged(_), true) => self.note(at, actor, seen.line()),
            (seen, true) => {
                if let Some(during) = self.during.get_mut(actor) {
                    if during.len() < EVENTS {
                        during.push(seen.line());
                    }
                }
            }
            (seen, false) => self.note(at, actor, seen.line()),
        }
    }
}

/// Say what the keeper did, in its log and among the app's events
fn say(name: &str, what: String) {
    log(format!("{name}: {what}"));
    let at = now();
    let _ = with(name, |a| a.note(at, "", what));
}

// ── starting and stopping ───────────────────────────────────────────────────

/// Spawn an app's root and set it up
fn launch(name: &str) -> Result<(), String> {
    let (manifest, setup, args) = with(name, |a| (a.manifest.clone(), a.setup.clone(), a.args.clone()))?;
    let id = match result(rt_spawn(format!("inline:{manifest}"), none(ValueType::U64), none(ValueType::List(Box::new(ValueType::U8)))))? {
        Value::String(id) => id,
        other => return Err(show::value(&other)),
    };
    let at = now();
    STATE.with_mut(|st| {
        if let Some(a) = st.apps.get_mut(name) {
            // the actors of the root before last are long stopped, and their spawns all heard of
            st.kin.retain(|_, (app, root)| app != name || *root == a.last_root);
            st.kin.insert(id.clone(), (name.to_string(), id.clone()));
            a.root = id.clone();
            a.during.retain(|root, _| *root == a.last_root);
            a.last_root = id.clone();
            a.since = at;
        }
    });
    monitor(id.clone(), theater_guest::filters::everything()).map_err(|e| format!("couldn't watch it: {e}"))?;
    if !setup.is_empty() {
        call(&id, &setup, args.iter().map(|a| s(a)).collect(), SETUP_MS).map_err(|e| format!("its setup: {e}"))?;
    }
    Ok(())
}

/// Stop an app's root, if it's running, and whatever it started. What it started that this hasn't
/// heard of yet is stopped when it does (handle-actor-spawn)
fn clear(name: &str, root: &str) {
    if root.is_empty() {
        return;
    }
    let _ = with(name, |a| a.root.clear());
    // the root first, or it would start its children again
    let _ = result(rt_stop(root.to_string()));
    let rest: Vec<String> = STATE.with(|st| st.kin.iter().filter(|(id, (_, r))| r == root && *id != root).map(|(id, _)| id.clone()).collect());
    for id in rest {
        // most are gone already: an app stops its own
        let _ = result(rt_stop(id));
    }
}

fn start(name: &str) -> Result<(), String> {
    let _ = clear_interval(name.to_string());
    let began = now();
    let r = launch(name);
    let at = now();
    match &r {
        Ok(()) => {
            with(name, |a| {
                a.state = "up";
                a.since = at;
            })?;
            say(name, "up".to_string());
        }
        Err(e) => {
            let _ = with(name, |a| a.since = began);
            died(name, format!("didn't start: {e}"), true);
        }
    }
    r
}

/// An app's root died, or didn't start: stop what's left of it, and start it again in a while, or no
/// more
fn died(name: &str, why: String, quick: bool) {
    let Ok(root) = with(name, |a| a.root.clone()) else { return };
    clear(name, &root);
    let at = now();
    let next = STATE.with_mut(|st| {
        let l = &st.limits;
        let a = st.apps.get_mut(name)?;
        let quick = quick || at.saturating_sub(a.since) < l.quick;
        a.quick = if quick { a.quick + 1 } else { 0 };
        a.since = at;
        a.why = why.clone();
        if a.quick >= l.give_up_after {
            a.state = "given-up";
            return Some(Err(a.quick));
        }
        let wait = l.first_wait.saturating_mul(1 << a.quick.saturating_sub(1).min(30)).min(l.most_wait);
        a.state = "down";
        a.due = at + wait;
        Some(Ok(wait))
    });
    match next {
        Some(Ok(wait)) => {
            say(name, format!("{why}; starting it again in {}", show::duration(wait)));
            let _ = clear_interval(name.to_string());
            if let Err(e) = set_interval(name.to_string(), wait.max(1)) {
                let _ = with(name, |a| a.state = "given-up");
                say(name, format!("no timer to start it again by, so not trying: {e}"));
            }
        }
        Some(Err(n)) => say(name, format!("{why}; {n} quick deaths in a row, so not starting it again: keeper restart {name}")),
        None => {}
    }
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(result(rt_spawns()).map(|_| ()))
}

#[export(name = "keeper:keeper/apps.setup")]
fn setup(apps: Value, limits: Value) -> Value {
    let at = now();
    let apps = items(Some(&apps))
        .iter()
        .map(|a| {
            let app = App {
                manifest: text(field(a, "manifest")),
                setup: text(field(a, "setup")),
                args: items(field(a, "args")).iter().map(|x| text(Some(x))).collect(),
                peers: text(field(a, "peers")),
                state: "waiting",
                since: at,
                restarts: 0,
                root: String::new(),
                last_root: String::new(),
                why: String::new(),
                quick: 0,
                due: 0,
                events: VecDeque::new(),
                during: BTreeMap::new(),
            };
            (text(field(a, "name")), app)
        })
        .collect();
    let limits = Limits {
        quick: number(field(&limits, "quick-ms")),
        give_up_after: number(field(&limits, "give-up-after")) as u32,
        first_wait: number(field(&limits, "first-wait-ms")),
        most_wait: number(field(&limits, "most-wait-ms")),
    };
    STATE.set(State { apps, limits, kin: BTreeMap::new(), prune_at: KIN });
    unit(Ok(()))
}

#[export(name = "keeper:keeper/apps.start")]
fn start_app(name: String) -> Value {
    unit(match with(&name, |a| a.state) {
        // if that failed, it'll be tried again, as after a death
        Ok("waiting") => {
            let _ = start(&name);
            Ok(())
        }
        Ok(state) => Err(format!("{name} is {state}")),
        Err(e) => Err(e),
    })
}

#[export(name = "keeper:keeper/apps.wait")]
fn wait(name: String, why: String) -> Value {
    unit(match with(&name, |a| a.state) {
        Ok("waiting") => {
            say(&name, format!("waiting: {why}"));
            with(&name, |a| a.why = why)
        }
        Ok(state) => Err(format!("{name} is {state}")),
        Err(e) => Err(e),
    })
}

#[export(name = "keeper:keeper/apps.ls")]
fn ls() -> Value {
    let of = ValueType::Record("status".to_string());
    if !STATE.is_set() {
        return answer(Err("not set up".to_string()), ValueType::List(Box::new(of)));
    }
    let all = STATE.with(|st| {
        st.apps
            .iter()
            .map(|(name, a)| {
                rec("status", vec![("name", s(name)), ("state", s(a.state)), ("since", Value::U64(a.since)), ("restarts", Value::U32(a.restarts)), ("root", s(&a.root)), ("why", s(&a.why))])
            })
            .collect()
    });
    answer(Ok(Value::List { elem_type: of.clone(), items: all }), ValueType::List(Box::new(of)))
}

#[export(name = "keeper:keeper/apps.restart")]
fn restart(name: String) -> Value {
    let r = with(&name, |a| (a.state, a.why.clone(), a.root.clone())).and_then(|(state, why, root)| {
        if state == "waiting" {
            return Err(format!("{name} can't start yet: {why}"));
        }
        say(&name, "asked to restart it".to_string());
        clear(&name, &root);
        with(&name, |a| {
            a.quick = 0;
            a.restarts += 1;
            a.why = "restarted by hand".to_string();
        })?;
        start(&name)
    });
    unit(r)
}

#[export(name = "keeper:keeper/apps.events")]
fn events(name: String) -> Value {
    let of = ValueType::Record("event".to_string());
    let r = with(&name, |a| {
        let all = a.events.iter().map(|e| rec("event", vec![("at", Value::U64(e.at)), ("actor", s(&e.actor)), ("what", s(&e.what)), ("times", Value::U32(e.times))])).collect();
        Value::List { elem_type: of.clone(), items: all }
    });
    answer(r, ValueType::List(Box::new(of)))
}

#[export(name = "theater:simple/timer.handle-tick")]
fn handle_tick(name: String) -> Value {
    // a timer goes off at once, then after each interval: this is for the second time
    let at = now();
    if with(&name, |a| a.state == "down" && at + EARLY_MS >= a.due) == Ok(true) {
        let _ = with(&name, |a| a.restarts += 1);
        let _ = start(&name);
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/lifecycle-handlers.handle-actor-event")]
fn handle_actor_event(subject: String, event_type: String, data: Vec<u8>) -> Value {
    let Some((name, _)) = STATE.with(|st| st.kin.get(&subject).cloned()) else { return unit(Ok(())) };
    let seen = match decode(&data) {
        Ok(v) if !data.is_empty() => show::seen(&v, &event_type),
        _ => Seen::Other(event_type),
    };
    let ended = match &seen {
        Seen::Ended(why) => Some(why.clone()),
        _ => None,
    };
    let at = now();
    let current = with(&name, |a| {
        a.saw(at, &subject, seen);
        a.root == subject
    });
    // one this stopped itself isn't its app's root any more
    if let (Some(why), Ok(true)) = (ended, current) {
        died(&name, format!("ended: {why}"), false);
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/runtime-handlers.handle-actor-spawn")]
fn handle_actor_spawn(id: String, _name: String, parent: Value) -> Value {
    if !STATE.is_set() {
        return unit(Ok(()));
    }
    let Value::Option { value: Some(parent), .. } = parent else { return unit(Ok(())) };
    let parent = text(Some(&parent));
    let left_over = STATE.with_mut(|st| {
        let (name, root) = st.kin.get(&parent)?.clone();
        let current = st.apps.get(&name).is_some_and(|a| a.root == root);
        st.kin.insert(id.clone(), (name, root));
        Some(!current)
    });
    if left_over == Some(true) {
        // its app's root died before this was heard of
        let _ = result(rt_stop(id));
    }
    if STATE.with(|st| st.kin.len() >= st.prune_at) {
        forget();
    }
    unit(Ok(()))
}

/// Forget the actors that are gone: an app may start any number, one after another
fn forget() {
    let Ok(all) = result(rt_actors()) else { return };
    let live: Vec<String> = items(Some(&all)).iter().map(|a| text(field(a, "id"))).collect();
    STATE.with_mut(|st| {
        st.kin.retain(|id, (_, root)| id == root || live.contains(id));
        st.prune_at = KIN.max(st.kin.len() * 2);
    });
}
