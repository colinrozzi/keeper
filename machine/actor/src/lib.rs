//! keeper: runs the actors its machine's ntwk says to, and says there what became of them.
//!
//! The host (../src) starts it with its bootstrap and does nothing more. It starts a node and ntwk's
//! syncer, both linked to it: if either ends it does too, then the host, and the machine's own
//! supervisor starts all of it again. It reads all the ntwk has before it starts anything, so a
//! start that was stopped doesn't run again meanwhile.
//!
//! What should run is ../events' `Wanted`. For each start there's a [`Run`], from when it's first tried
//! until it's stopped; `launch` and `ended` are its two ends. Nothing here waits for an actor's init or for
//! the network: an actor is spawned watched, a fetch is an actor of its own (../fetcher), and how either
//! went is an event. One timer looks at whatever is due.

#![no_std]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use keeper_machine_events::{doubled, manifest, ntwk_of, only, Bootstrap, Chain, Did, Machine, Report, Restart, Start, Wanted, What, KEEP};
use packr_guest::{export, pack_types, Value, ValueType};
use theater_guest::{filters, StateCell};

mod host;
mod seen;

use host::{answer, log, now, unit};
use seen::{seen, Seen};

packr_guest::setup_guest!();

pack_types!(file = "keeper.pact");

/// How long an actor's init may take
const INIT_MS: u64 = 30_000;
/// How often to look at what's due
const TICK_MS: u64 = 500;
/// How many of those between the syncer's ticks
const SYNC_EVERY: u32 = 4;
/// The wait after a fetch that failed, doubled each time, and the longest
const FETCH_AGAIN_MS: u64 = 1_000;
const FETCH_MOST_MS: u64 = 300_000;
/// How long a fetch's request may take: less than the 60 s Theater gives an init, so that it ends with a
/// reason
const FETCH_MS: u64 = 50_000;
const CALL_MS: u64 = 20_000;

enum Phase {
    /// its package is being fetched, by this actor
    Fetching(String),
    /// its init is running, until this time at most
    Starting(String, u64),
    Up(String),
    /// down, or not fetched, until then
    Waiting(u64),
    /// not run again until keeper is
    Left,
}

/// What keeper does about a start
struct Run {
    name: String,
    restart: Restart,
    phase: Phase,
    since: u64,
    /// times it was spawned
    runs: u32,
    /// times it came up
    ups: u32,
    /// quick ends in a row
    quick: u32,
    /// failed fetches in a row
    unfetched: u32,
    why: String,
    chain: Chain,
}

struct State {
    boot: Bootstrap,
    ntwk: String,
    /// the node's key: its name, and as events name it
    key_name: String,
    key: String,
    syncer: String,
    ticks: u32,
    /// the node's last event when this started: nothing is done before it's been read
    reads_to: u64,
    ready: bool,
    wanted: Wanted,
    runs: BTreeMap<String, Run>,
    /// whose each actor is, until its last event is here: its start, and which of its runs
    actors: BTreeMap<String, (String, u32)>,
}

static STATE: StateCell<State> = StateCell::new();

fn package(sha256: &str) -> String {
    format!("packages/{sha256}.wasm")
}

// ── starting keeper ─────────────────────────────────────────────────────────

fn begin(boot: Bootstrap) -> Result<State, String> {
    let ntwk = ntwk_of(&boot.owner, &boot.name)?;
    for d in ["node", "packages", "files"] {
        host::create_dir(d).map_err(|e| format!("{d}: {e}"))?;
    }
    // as ntwk-host's node-manifest.toml has it
    let store = format!("path = {:?}", format!("{}/node", boot.folder));
    let node = only("ntwk-node", &[("self", ""), ("filesystem", &store), ("message-server", ""), ("keys", "keys = [\"ntwk-node-*\"]")]);
    let node = host::spawn(&node).map_err(|e| format!("the node: {e}"))?;
    host::link(node.clone())?;
    host::node_use(node.clone())?;
    let (key_name, key) = host::node_key().map_err(|e| format!("the node's key: {e}"))?;

    let tcp = format!("allowed_listen = [{:?}]\nallowed_connect = []", boot.listen);
    let keys = format!("keys = [{key_name:?}, \"ntwk-me\"]");
    let syncer = only("ntwk-syncer", &[("self", ""), ("rpc", ""), ("tcp", &tcp), ("keys", &keys), ("random", ""), ("message-server", "")]);
    let syncer = host::spawn(&syncer).map_err(|e| format!("the syncer: {e}"))?;
    host::link(syncer.clone())?;
    let ask = |f: &str, args| host::call(&syncer, &format!("ntwk:sync/syncer.{f}"), args, CALL_MS).map_err(|e| format!("the syncer's {f}: {e}"));
    let text = |x: &str| Value::String(x.to_string());
    let person = match ask("setup", vec![text(&node), text(&boot.listen)])? {
        Value::String(hex) => ntwk_event::key_from_hex(&hex),
        other => return Err(format!("the syncer's setup: {other:?}")),
    };
    let owner = ntwk_event::hex_of_key(&boot.owner).unwrap_or_default();
    ask("sync", vec![text(&ntwk), Value::List { elem_type: ValueType::String, items: vec![text(owner)] }])?;

    // for `keeper-machine key`
    let me = Machine { name: boot.name.clone(), address: boot.listen.clone(), person, node: key.clone() };
    host::write("machine", me.write().into_bytes()).map_err(|e| format!("machine: {e}"))?;

    host::register()?;
    let reads_to = host::last(&ntwk)?;
    host::watch(&ntwk)?;
    host::set_interval("look".to_string(), TICK_MS)?;
    log(format!("keeper: {} follows {ntwk}, on {}", boot.name, boot.listen));
    Ok(State { boot, ntwk, key_name, key, syncer, ticks: 0, reads_to, ready: reads_to == 0, wanted: Wanted::default(), runs: BTreeMap::new(), actors: BTreeMap::new() })
}

// ── one start ───────────────────────────────────────────────────────────────

impl State {
    /// Say something on the ntwk, about a command. Once it's said it's answered
    fn say(&mut self, command: &str, start: &str, did: Did) {
        let what = match &did {
            Did::Started(a) => format!("started, {a}"),
            Did::Restarted(a) => format!("restarted, {a}"),
            Did::Died(why) => format!("died: {why}"),
            Did::Failed(why) => format!("failed: {why}"),
            Did::GaveUp(why) => format!("gave up: {why}"),
            Did::Stopped => "stopped".to_string(),
            Did::CollectedStatus(_) | Did::CollectedChain(_) => "collected".to_string(),
            Did::Gone => "collected: gone".to_string(),
        };
        let name = self.runs.get(start).map(|r| r.name.as_str()).unwrap_or_default();
        log(format!("keeper: {name} {start} {what}"));
        let body = Report { start: start.to_string(), at: now(), did }.write();
        match host::publish(&self.key_name, &self.ntwk, command, body) {
            Ok(_) => self.wanted.report(&[command.to_string()]),
            Err(e) => log(format!("keeper: couldn't say so: {e}")),
        }
    }

    fn set(&mut self, id: &str, phase: Phase) {
        if let Some(r) = self.runs.get_mut(id) {
            r.phase = phase;
            r.since = now();
        }
    }

    /// Say why it isn't running, and leave it
    fn refuse(&mut self, id: &str, why: String) {
        if let Some(r) = self.runs.get_mut(id) {
            r.why = why.clone();
        }
        self.set(id, Phase::Left);
        self.say(id, id, Did::Failed(why));
    }

    /// A start that's wanted and has no run yet
    fn take_up(&mut self, id: &str) {
        let Some(read) = self.wanted.start(id).cloned() else { return };
        let (name, restart) = match &read {
            Ok(s) => (s.name.clone(), s.restart),
            Err(_) => (String::new(), Restart::Never),
        };
        let run = Run { name, restart, phase: Phase::Left, since: now(), runs: 0, ups: 0, quick: 0, unfetched: 0, why: String::new(), chain: Chain::default() };
        self.runs.insert(id.to_string(), run);
        // what can't be right is said before anything is fetched
        let checked = read.and_then(|s| s.host(&self.boot.hosts).and_then(|_| manifest(&s, &self.files())));
        match checked {
            Ok(_) => self.launch(id),
            Err(why) => self.refuse(id, why),
        }
    }

    fn files(&self) -> String {
        format!("{}/files", self.boot.folder)
    }

    /// Spawn it, if its package is here, or fetch that first
    fn launch(&mut self, id: &str) {
        let Some(Ok(start)) = self.wanted.start(id).cloned() else { return };
        let path = package(&start.sha256);
        let wasm = match host::read(&path) {
            Ok(Some(b)) if ntwk_event::hex_of_id(&ntwk_event::id_of(&b)) == Some(&start.sha256) => b,
            Ok(Some(_)) => {
                log(format!("keeper: {path} isn't what its name says: fetching it again"));
                if let Err(e) = host::delete(&path) {
                    return self.unfetched(id, format!("deleting {path}: {e}"));
                }
                return self.fetch(id, &start);
            }
            Ok(None) => return self.fetch(id, &start),
            Err(e) => return self.unfetched(id, format!("{path}: {e}")),
        };
        let spawned = manifest(&start, &self.files()).and_then(|(manifest, folder)| {
            if let Some(f) = folder {
                // keeper's own paths start at its folder
                let f = f.strip_prefix(&self.boot.folder).unwrap_or(&f).trim_start_matches('/').to_string();
                host::create_dir(&f).map_err(|e| format!("{f}: {e}"))?;
            }
            host::spawn_watched(&manifest, &start.state, Some(wasm), filters::everything())
        });
        let Some(r) = self.runs.get_mut(id) else { return };
        r.unfetched = 0;
        r.runs += 1;
        match spawned {
            Ok(actor) => {
                self.actors.insert(actor.clone(), (id.to_string(), r.runs));
                self.set(id, Phase::Starting(actor, now() + INIT_MS));
            }
            Err(why) => {
                self.set(id, Phase::Starting(String::new(), 0));
                self.ended(id, why);
            }
        }
    }

    fn fetch(&mut self, id: &str, start: &Start) {
        let hosts: Vec<String> = self.boot.hosts.iter().map(|h| format!("{h:?}")).collect();
        let http = format!("allowed_hosts = [{}]", hosts.join(", "));
        let fs = format!("path = {:?}", format!("{}/packages", self.boot.folder));
        // one byte is the least it reads: a body of none is then the wrong size, not too large
        let grant = format!(
            "\n[permission_policy.http_client]\ntype = \"restrict\"\nconfig = {{ allowed_methods = [\"GET\"], timeout = {FETCH_MS}, max_response_bytes = {} }}\n",
            start.size.max(1)
        );
        let manifest = only("keeper-fetcher", &[("self", ""), ("http-client", &http), ("filesystem", &fs)]) + &grant;
        let state = format!("{}\n{}\n{}\n{}.wasm\n", start.url, start.sha256, start.size, start.sha256);
        // its end only: its other events hold the whole package
        match host::spawn_watched(&manifest, &state, None, filters::terminations()) {
            Ok(fetcher) => {
                self.actors.insert(fetcher.clone(), (id.to_string(), 0));
                self.set(id, Phase::Fetching(fetcher));
            }
            Err(e) => self.unfetched(id, format!("the fetcher: {e}")),
        }
    }

    /// A fetch failed, and may work later: said once
    fn unfetched(&mut self, id: &str, why: String) {
        let Some(r) = self.runs.get_mut(id) else { return };
        r.why = why.clone();
        let wait = doubled(FETCH_AGAIN_MS, r.unfetched, FETCH_MOST_MS);
        r.unfetched += 1;
        let first = r.unfetched == 1;
        self.set(id, Phase::Waiting(now() + wait));
        if first {
            self.say(id, id, Did::Failed(why));
        } else {
            log(format!("keeper: {id} not fetched, the next try in {wait} ms: {why}"));
        }
    }

    fn fetched(&mut self, id: &str, why: String, word: Option<Vec<u8>>) {
        let word = word.map(|w| String::from_utf8_lossy(&w).into_owned()).unwrap_or_else(|| format!("again the fetcher: {why}"));
        match word.split_once(' ') {
            None if word == "ok" => self.launch(id),
            Some(("no", why)) => self.refuse(id, why.to_string()),
            Some(("again", why)) => self.unfetched(id, why.to_string()),
            _ => self.unfetched(id, format!("the fetcher said {word:?}")),
        }
    }

    /// Its init is done
    fn up(&mut self, id: &str, actor: String) {
        self.set(id, Phase::Up(actor.clone()));
        let Some(r) = self.runs.get_mut(id) else { return };
        r.ups += 1;
        let did = if r.ups == 1 { Did::Started(actor) } else { Did::Restarted(actor) };
        self.say(id, id, did);
    }

    /// It ended, before its init was done or after, and wasn't told to
    fn ended(&mut self, id: &str, why: String) {
        let Some(r) = self.runs.get_mut(id) else { return };
        let started = matches!(r.phase, Phase::Up(_));
        let quick = !started || r.restart.is_quick(now().saturating_sub(r.since));
        r.quick = if quick { r.quick + 1 } else { 0 };
        r.why = why.clone();
        let (restart, quick) = (r.restart, r.quick);
        // what's next is set before it's said, as a status may be asked for next
        match restart.wait(quick) {
            Some(wait) => self.set(id, Phase::Waiting(now() + wait)),
            None => self.set(id, Phase::Left),
        }
        self.say(id, id, if started { Did::Died(why.clone()) } else { Did::Failed(why.clone()) });
        if restart != Restart::Never && restart.wait(quick).is_none() {
            self.say(id, id, Did::GaveUp(format!("{quick} quick ends in a row, the last: {why}")));
        }
    }

    fn stop(&mut self, stop: &str, id: &str) {
        match self.runs.get(id).map(|r| &r.phase) {
            Some(Phase::Up(actor)) => host::stop(actor),
            // one that's in its init, or in a request, may not hear a stop
            Some(Phase::Starting(actor, _) | Phase::Fetching(actor)) => host::kill(actor),
            _ => {}
        }
        self.say(stop, id, Did::Stopped);
        self.runs.remove(id);
        self.actors.retain(|_, (start, _)| start != id);
    }

    fn collect(&mut self, collect: &str, id: &str, what: What) {
        let did = match (self.runs.get(id), what) {
            (None, _) => Did::Gone,
            (Some(r), What::Chain) => Did::CollectedChain(r.chain.clone()),
            (Some(r), What::Status) => Did::CollectedStatus(r.status()),
        };
        self.say(collect, id, did);
    }

    // ── all of them ─────────────────────────────────────────────────────────

    /// Make what runs what should
    fn act(&mut self) {
        if !self.ready {
            return;
        }
        // a collect that came with a stop is for what's still here
        for (collect, id, what) in self.wanted.collects() {
            if self.runs.contains_key(&id) {
                self.collect(&collect, &id, what);
            }
        }
        for (stop, id) in self.wanted.stops() {
            self.stop(&stop, &id);
        }
        for id in self.wanted.run() {
            if !self.runs.contains_key(&id) {
                self.take_up(&id);
            }
        }
        for (collect, id, what) in self.wanted.collects() {
            self.collect(&collect, &id, what);
        }
    }

    fn told(&mut self, message: Vec<u8>) {
        for e in host::notification(message) {
            if e.author == self.key {
                self.wanted.report(&e.parents);
            } else if e.author == self.boot.owner {
                let taken = host::body(&e.id).and_then(|b| match keeper_machine_events::kind(&b) {
                    "machine" => Ok(()),
                    _ => self.wanted.command(&e.id, &b),
                });
                if let Err(why) = taken {
                    log(format!("keeper: {}: {why}", e.id));
                }
            }
            self.ready |= e.pos >= self.reads_to;
        }
        self.act();
    }

    fn event(&mut self, subject: String, kind: String, data: Vec<u8>) {
        let Some((id, run)) = self.actors.get(&subject).cloned() else { return };
        let Some(r) = self.runs.get_mut(&id) else { return };
        let starting = matches!(&r.phase, Phase::Starting(a, _) if *a == subject);
        let current = starting || matches!(&r.phase, Phase::Up(a) | Phase::Fetching(a) if *a == subject);
        if let Some(n) = kind.strip_prefix("monitor-dropped:") {
            r.chain.dropped += n.parse().unwrap_or(1);
            if starting {
                // its init's result may be among them. If it failed, its end is still to come: that one
                // is never dropped
                self.up(&id, subject);
            }
            return;
        }
        // an event is only read if it may matter: it can be large
        let what = match kind.as_str() {
            "wasm" if starting && data.len() <= KEEP => seen(&data),
            "terminated" => seen(&data),
            _ => Seen::Other,
        };
        if run > 0 {
            r.chain.push(run, &kind, data);
        }
        match what {
            Seen::Ready => self.up(&id, subject),
            Seen::Ended(why, word) => {
                self.actors.remove(&subject);
                match (current, run) {
                    (false, _) => {}
                    (true, 0) => self.fetched(&id, why, word),
                    (true, _) => self.ended(&id, why),
                }
            }
            Seen::Other => {}
        }
    }

    fn look(&mut self) {
        let at = now();
        let due: Vec<String> = self.runs.iter().filter(|(_, r)| matches!(r.phase, Phase::Waiting(due) | Phase::Starting(_, due) if at >= due)).map(|(id, _)| id.clone()).collect();
        for id in due {
            match self.runs.get(&id).map(|r| &r.phase) {
                Some(Phase::Starting(actor, _)) => {
                    host::kill(actor);
                    self.ended(&id, format!("its init wasn't done in {} s", INIT_MS / 1000));
                }
                _ => self.launch(&id),
            }
        }
        if self.ticks.is_multiple_of(SYNC_EVERY) {
            if let Err(e) = host::call(&self.syncer, "ntwk:sync/syncer.tick", vec![], CALL_MS) {
                log(format!("keeper: the syncer's tick: {e}"));
            }
        }
        self.ticks = self.ticks.wrapping_add(1);
    }
}

impl Run {
    fn status(&self) -> String {
        let (state, actor) = match &self.phase {
            Phase::Fetching(_) => ("fetching", ""),
            Phase::Starting(a, _) => ("starting", a.as_str()),
            Phase::Up(a) => ("up", a.as_str()),
            Phase::Waiting(_) if self.unfetched > 0 => ("not-fetched", ""),
            Phase::Waiting(_) => ("down", ""),
            Phase::Left => ("left", ""),
        };
        let why = if self.why.is_empty() { "-".to_string() } else { self.why.replace('\n', " ") };
        format!(
            "state {state}\nsince {}\nactor {}\nrestarts {}\nlast-down {why}\nevents {}\n",
            self.since,
            if actor.is_empty() { "-" } else { actor },
            self.ups.saturating_sub(1),
            self.chain.entries.len() as u64 + self.chain.left_out + self.chain.dropped,
        )
    }
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(config: Value) -> Value {
    let Value::String(text) = &config else { return unit(Err("keeper: wants its bootstrap as text".to_string())) };
    unit(Bootstrap::read(text).and_then(begin).map(|st| STATE.set(st)).map_err(|e| format!("keeper: {e}")))
}

// An error here would end the timer, and a keeper without one restarts nothing
#[export(name = "theater:simple/timer.handle-tick")]
fn handle_tick(_name: String) -> Value {
    if STATE.is_set() {
        STATE.with_mut(|st| st.look());
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/lifecycle-handlers.handle-actor-event")]
fn handle_actor_event(subject: String, event_type: String, data: Vec<u8>) -> Value {
    if STATE.is_set() {
        STATE.with_mut(|st| st.event(subject, event_type, data));
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Vec<u8>) -> Value {
    if STATE.is_set() {
        STATE.with_mut(|st| st.told(message));
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-request")]
fn handle_request(_id: String, _message: Vec<u8>) -> Value {
    let bytes = ValueType::List(alloc::boxed::Box::new(ValueType::U8));
    answer(Ok(Value::Option { inner_type: bytes.clone(), value: None }), ValueType::Option(alloc::boxed::Box::new(bytes)))
}

#[export(name = "theater:simple/message-server-client.handle-channel-open")]
fn handle_channel_open(_id: String, _message: Vec<u8>) -> Value {
    let bytes = ValueType::List(alloc::boxed::Box::new(ValueType::U8));
    let refuse = Value::Record {
        type_name: "channel-accept".to_string(),
        fields: vec![("accepted".to_string(), Value::Bool(false)), ("message".to_string(), Value::Option { inner_type: bytes, value: None })],
    };
    answer(Ok(refuse), ValueType::Record("channel-accept".to_string()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-message")]
fn handle_channel_message(_id: String, _message: Vec<u8>) -> Value {
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-close")]
fn handle_channel_close(_id: String) -> Value {
    unit(Ok(()))
}
