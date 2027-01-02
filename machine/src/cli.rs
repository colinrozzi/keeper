//! The owner's command line: says things on a machine's ntwk, and reads there what keeper answers.
//!
//! Each call is a host of its own, for as long as it takes: a node that has every machine's ntwk, and
//! ntwk's syncer, connected to the one machine. What's said while the machine can't be reached is in
//! the node, and gets there with the next call that does reach it.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use keeper_machine_events::{genesis, kind, ntwk_of, Command, Did, Machine, Report, Restart, Start, What};
use ntwk_host::theater::actor::ActorHandle;
use ntwk_host::theater::config::actor_manifest::HandlerConfig;
use ntwk_host::theater::pack_bridge::{Value, ValueType};
use ntwk_host::theater::messages::TheaterCommand;
use ntwk_host::Host;
use ntwk_syncer::Syncer;
use tokio::sync::mpsc;

/// The actor that signs, composed of cli/ and ntwk-client by build.sh
const CLI_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/build/keeper-cli.wasm"));

const POLL: Duration = Duration::from_millis(100);
/// How long nothing new has to come for what's here to be all there is
const QUIET: Duration = Duration::from_secs(1);

pub struct Options {
    /// the command line's own folder
    pub home: PathBuf,
    /// your keys: the owner's is among them
    pub keys: PathBuf,
    /// how long to wait for an answer
    pub timeout: Duration,
}

/// An event of a machine's ntwk
pub struct Said {
    pub id: String,
    pub author: String,
    pub parents: Vec<String>,
    pub body: Vec<u8>,
}

/// The node, and the owner's key in it, connected to a machine
pub struct Desk {
    host: Host,
    signer: ActorHandle,
    syncer: Syncer,
    timeout: Duration,
    machine: Machine,
    ntwk: String,
    /// the owner's key
    pub owner: String,
    said: Vec<Said>,
    /// how far the node's list has been read
    at: u64,
    /// when the last command was said
    last: u64,
    running: Running,
    _lock: std::fs::File,
}

fn machines(home: &std::path::Path) -> PathBuf {
    home.join("machines")
}

/// Keep the line `keeper-machine key` printed on a machine, and say the machine is yours
pub async fn add(opts: Options, line: &str, at: Option<&str>) -> Result<Machine, String> {
    let mut machine = Machine::read(line)?;
    if let Some(at) = at {
        machine.address = at.to_string();
    }
    let dir = machines(&opts.home);
    let file = dir.join(&machine.name);
    std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, machine.write())).map_err(|e| format!("{}: {e}", file.display()))?;
    let desk = Desk::open(opts, &machine.name).await?;
    desk.publish(None, &[], genesis(&machine.name)?).await?;
    let connected = desk.connected().await;
    desk.close().await;
    connected.map(|_| machine)
}

/// A node's runtime. Ended when this is dropped: a second node on the same folder would take events the
/// first never hears of
struct Running(mpsc::UnboundedSender<TheaterCommand>);

impl Running {
    /// End it, and wait until it has
    async fn end(self) {
        let _ = self.0.send(TheaterCommand::ShutdownRuntime);
        self.0.closed().await;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.send(TheaterCommand::ShutdownRuntime);
    }
}

/// Start the actor that signs. It, and the owner's key
async fn sign_in(host: &Host) -> Result<(ActorHandle, String), String> {
    let (_, signer) = host.spawn("keeper-cli", CLI_WASM, vec![HandlerConfig::unit("rpc"), ntwk_host::keys(&["ntwk-me"])]).await?;
    match host.call(&signer, "keeper:machine/cli.setup", vec![s(&host.node().to_string())]).await? {
        Value::String(k) => Ok((signer, k)),
        other => Err(format!("your key: {other:?}")),
    }
}

/// The command line's folder, once no other has it
async fn hold(opts: &Options) -> Result<std::fs::File, String> {
    let from = Instant::now();
    loop {
        match crate::lock(&opts.home)? {
            Some(l) => return Ok(l),
            None if from.elapsed() > opts.timeout => return Err(format!("another keeper-machine has {}", opts.home.display())),
            None => tokio::time::sleep(POLL).await,
        }
    }
}

/// Your key, made if you have none: what a machine's `run` takes for its owner
pub async fn owner(opts: Options) -> Result<String, String> {
    let _lock = hold(&opts).await?;
    let builder = ntwk_host::Builder::with_keys(&opts.home, &opts.keys).show_logs(false);
    let running = Running(builder.commands());
    let host = builder.start().await?;
    let owner = sign_in(&host).await?.1;
    running.end().await;
    Ok(owner)
}

impl Desk {
    pub async fn open(opts: Options, machine: &str) -> Result<Desk, String> {
        let file = machines(&opts.home).join(machine);
        let line = std::fs::read_to_string(&file).map_err(|_| format!("no machine {machine}: keeper-machine add <the line `keeper-machine key` prints there>"))?;
        let machine = Machine::read(&line).map_err(|e| format!("{}: {e}", file.display()))?;
        let lock = hold(&opts).await?;
        let listen = ntwk_syncer::free_address()?;
        let builder = ntwk_host::Builder::with_keys(&opts.home, &opts.keys).show_logs(false).handler(ntwk_syncer::tcp_template(vec![listen.clone()]));
        let running = Running(builder.commands());
        let host = builder.start().await?;
        let (signer, owner) = sign_in(&host).await?;
        let ntwk = ntwk_of(&owner, &machine.name)?;
        let person = ntwk_event::hex_of_key(&machine.person).unwrap_or_default().to_string();
        let sync = ntwk_syncer::Options {
            listen,
            peers_dir: None,
            // without its key, so in plain: an encrypted connection needs each to list the other (ntwk's
            // peers/peers.pact), and the machine doesn't know this node. It comes through a tunnel
            peers: vec![machine.address.clone()],
            everything: false,
            sync: vec![(ntwk.clone(), vec![person])],
        };
        let syncer = ntwk_syncer::start(&host, sync).await?;
        let mut desk = Desk { host, signer, syncer, timeout: opts.timeout, machine, ntwk, owner, said: Vec::new(), at: 0, last: 0, running, _lock: lock };
        desk.read().await?;
        Ok(desk)
    }

    /// Leave, so that another can open the same folder
    pub async fn close(self) {
        self.running.end().await;
    }

    async fn publish(&self, ntwk: Option<&str>, parents: &[&str], body: Vec<u8>) -> Result<String, String> {
        let ntwk = Value::Option { inner_type: ValueType::String, value: ntwk.map(|n| Box::new(s(n))) };
        let parents = Value::List { elem_type: ValueType::String, items: parents.iter().map(|p| s(p)).collect() };
        match self.host.call(&self.signer, "keeper:machine/cli.publish", vec![ntwk, parents, Value::Bytes(body)]).await? {
            Value::String(id) => Ok(id),
            other => Err(format!("{other:?}")),
        }
    }

    /// Say a command, and answer its id. Its parent is what it's about: a start, or the genesis
    pub async fn say(&mut self, command: &Command) -> Result<String, String> {
        let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u64);
        self.last = now.max(self.last + 1);
        let body = command.write(self.last)?;
        let about = match command {
            Command::Start(_) => &self.ntwk,
            Command::Stop { start } | Command::Collect { start, .. } => start,
        };
        self.publish(Some(&self.ntwk), &[about], body).await
    }

    /// Wait until the machine is connected
    pub async fn connected(&self) -> Result<(), String> {
        let from = Instant::now();
        while !self.syncer.status().await?.lines().any(|l| l.starts_with("peer ") && l.contains(" syncing ")) {
            if from.elapsed() > self.timeout {
                return Err(format!("{} can't be reached at {}", self.machine.name, self.machine.address));
            }
            tokio::time::sleep(POLL).await;
        }
        Ok(())
    }

    /// Read what's new in the node. How many there were
    async fn read(&mut self) -> Result<usize, String> {
        let before = self.said.len();
        loop {
            let after = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(self.at))) };
            let page = self.host.call(self.host.node_handle(), "ntwk:core/ntwk-node.list", vec![s(&self.ntwk), after, Value::U32(64)]).await?;
            for e in items(field(&page, "entries")) {
                if let Some(Value::U64(pos)) = field(e, "pos") {
                    self.at = *pos;
                }
                let Some(Value::String(id)) = field(e, "core").and_then(|c| field(c, "id")) else { continue };
                let one = Value::List { elem_type: ValueType::String, items: vec![s(id)] };
                // one at a time: each can be 1 MiB
                let got = self.host.call(self.host.node_handle(), "ntwk:core/ntwk-node.get", vec![one]).await?;
                let Some(Value::Option { value: Some(e), .. }) = items(Some(&got)).first() else { continue };
                let Some(text) = field(e, "text").and_then(|t| t.as_bytes()) else { continue };
                let e = ntwk_event::parse(&text).map_err(|e| e.to_string())?;
                self.said.push(Said { id: e.id.clone(), author: e.author.clone(), parents: e.parents.clone(), body: e.body.to_vec() });
            }
            if field(&page, "more") != Some(&Value::Bool(true)) {
                return Ok(self.said.len() - before);
            }
        }
    }

    /// What keeper has said about a command, and nobody else: its node signed it
    pub fn reports(&self, command: &str) -> Vec<Report> {
        let by_it = self.said.iter().filter(|e| e.author == self.machine.node && e.parents.iter().any(|p| p == command));
        let mut all: Vec<Report> = by_it.filter_map(|e| Report::read(&e.body)?.ok()).collect();
        all.sort_by_key(|r| r.at);
        all
    }

    /// Wait for what keeper says about a command, until it's said something this takes
    pub async fn answer(&mut self, command: &str, takes: impl Fn(&Report) -> bool) -> Result<Report, String> {
        let from = Instant::now();
        loop {
            self.read().await?;
            if let Some(r) = self.reports(command).into_iter().find(|r| takes(r)) {
                return Ok(r);
            }
            if from.elapsed() > self.timeout {
                self.connected().await?;
                return Err(format!("no answer from {} in {} s. It's in your node, and it may still come", self.machine.name, self.timeout.as_secs()));
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Read until nothing new comes
    pub async fn catch_up(&mut self) -> Result<(), String> {
        self.connected().await?;
        let mut last = Instant::now();
        while last.elapsed() < QUIET {
            if self.read().await? > 0 {
                last = Instant::now();
            }
            tokio::time::sleep(POLL).await;
        }
        Ok(())
    }

    /// The machine's starts, oldest first: each with its id, and its stop's if it has one
    pub fn starts(&self) -> Vec<(String, Start, bool)> {
        let commands: Vec<(&String, Command)> = self.said.iter().filter(|e| e.author == self.owner).filter_map(|e| Some((&e.id, Command::read(&e.body)?.ok()?))).collect();
        let stopped = |id: &str| commands.iter().any(|(_, c)| matches!(c, Command::Stop { start } if start == id));
        commands.iter().filter_map(|(id, c)| if let Command::Start(s) = c { Some((id.to_string(), s.clone(), stopped(id))) } else { None }).collect()
    }

    /// The start with this id, or the one whose id starts so, or the one of this name that isn't stopped
    pub fn start(&self, which: &str) -> Result<String, String> {
        let hex = which.strip_prefix("sha256:").unwrap_or(which);
        let all = self.starts();
        let by_name: Vec<&String> = all.iter().filter(|(_, s, stopped)| s.name == which && !stopped).map(|(id, ..)| id).collect();
        let by_id: Vec<&String> = all.iter().filter(|(id, ..)| hex.len() >= 6 && id["sha256:".len()..].starts_with(hex)).map(|(id, ..)| id).collect();
        match (by_name.as_slice(), by_id.as_slice()) {
            ([one], _) | ([], [one]) => Ok(one.to_string()),
            ([], []) => Err(format!("no start {which} on {}", self.machine.name)),
            (many, _) => Err(format!("{which} is more than one start on {}: name it by its id: {}", self.machine.name, many.iter().map(|id| short(id)).collect::<Vec<_>>().join(", "))),
        }
    }

    /// Each start, and the last keeper said of it
    pub fn table(&self) -> String {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        let mut rows = vec![["NAME", "START", "LAST SAID", "AGO", "WHY"].map(String::from)];
        for (id, start, stopped) in self.starts() {
            let stop = self.said.iter().filter(|e| stopped && e.author == self.owner && matches!(Command::read(&e.body), Some(Ok(Command::Stop { start })) if start == id));
            let mut all: Vec<Report> = self.reports(&id).into_iter().chain(stop.flat_map(|e| self.reports(&e.id))).collect();
            all.sort_by_key(|r| r.at);
            let (said, ago, why) = match all.last() {
                Some(r) => {
                    let (said, why) = did(&r.did);
                    (said, span(now.saturating_sub(r.at) / 1000), why)
                }
                None => (if stopped { "stop sent" } else { "nothing yet" }.to_string(), String::new(), String::new()),
            };
            rows.push([start.name, short(&id), said, ago, why]);
        }
        let width = |c: usize| rows.iter().map(|r| r[c].chars().count()).max().unwrap_or(0);
        let (a, b, c, d) = (width(0), width(1), width(2), width(3));
        rows.iter().map(|r| format!("{:<a$}  {:<b$}  {:<c$}  {:<d$}  {}", r[0], r[1], r[2], r[3], r[4]).trim_end().to_string() + "\n").collect()
    }

    /// How many events of this kind are here
    pub fn count(&self, of: &str) -> usize {
        self.said.iter().filter(|e| kind(&e.body) == of).count()
    }

    /// The node, and the ntwk's id in it
    pub fn node(&self) -> (&Host, &str) {
        (&self.host, &self.ntwk)
    }
}

/// An id, short enough to read and long enough to name it by
pub fn short(id: &str) -> String {
    id.strip_prefix("sha256:").unwrap_or(id).chars().take(12).collect()
}

/// What keeper did, and why, in words
pub fn did(d: &Did) -> (String, String) {
    let (said, why) = match d {
        Did::Started(_) => ("started", ""),
        Did::Restarted(_) => ("restarted", ""),
        Did::Died(why) => ("died", why.as_str()),
        Did::Failed(why) => ("failed", why.as_str()),
        Did::GaveUp(why) => ("gave up", why.as_str()),
        Did::Stopped => ("stopped", ""),
        Did::CollectedStatus(_) | Did::CollectedChain(_) => ("collected", ""),
        Did::Gone => ("gone", ""),
    };
    (said.to_string(), why.to_string())
}

/// What was collected, to print
pub fn collected(d: &Did) -> String {
    match d {
        Did::CollectedStatus(text) => text.clone(),
        Did::CollectedChain(c) => {
            let mut out = format!("{} events", c.entries.len());
            if c.left_out > 0 {
                out.push_str(&format!(", and {} older or too large to keep", c.left_out));
            }
            if c.dropped > 0 {
                out.push_str(&format!(", and {} that came too fast to keep", c.dropped));
            }
            out.push('\n');
            for e in &c.entries {
                out.push_str(&format!("{}  {}\n", e.run, crate::show::event(&e.kind, &e.data)));
            }
            out
        }
        _ => "gone: the machine has no such actor now\n".to_string(),
    }
}

/// `5s`, `3m`, `2h 10m`, `4d 1h`
fn span(s: u64) -> String {
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        _ => format!("{}d {}h", s / 86_400, s % 86_400 / 3600),
    }
}

fn s(x: &str) -> Value {
    Value::String(x.to_string())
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

// ── the words of a command ──────────────────────────────────────────────────

/// A start, from the command line's options
pub fn start_of(args: &[&str]) -> Result<Start, String> {
    let mut start = Start { name: String::new(), url: String::new(), sha256: String::new(), size: 0, restart: Restart::default(), grants: Vec::new(), state: String::new() };
    let mut file = None;
    let mut args = args.iter();
    while let Some(option) = args.next() {
        let value = args.next().ok_or_else(|| format!("{option} wants a value"))?.to_string();
        let number = |what: &str| value.parse::<u64>().map_err(|_| format!("{what}: {value:?} isn't a number"));
        match *option {
            "--name" => start.name = value,
            "--url" => start.url = value,
            "--sha256" => start.sha256 = value.trim_start_matches("sha256:").to_string(),
            "--size" => start.size = number("--size")?,
            "--package" => file = Some(value),
            "--state" => start.state = value,
            "--state-file" => start.state = std::fs::read_to_string(&value).map_err(|e| format!("{value}: {e}"))?,
            "--grant" => {
                let (handler, set) = value.split_once(' ').unwrap_or((&value, ""));
                start.grants.push((handler.to_string(), set.trim().to_string()));
            }
            "--restart" if value == "never" => start.restart = Restart::Never,
            "--restart" => {
                let Restart::After { first, most, quick, .. } = Restart::default() else { unreachable!() };
                start.restart = Restart::After { first, most, quick, give_up: number("--restart")? as u32 };
            }
            _ => return Err(format!("doesn't know {option}")),
        }
    }
    if let Some(path) = file {
        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
        start.size = bytes.len() as u64;
        start.sha256 = ntwk_event::id_of(&bytes)["sha256:".len()..].to_string();
    }
    for (option, missing) in [("--name", start.name.is_empty()), ("--url", start.url.is_empty()), ("--sha256 and --size, or --package", start.sha256.is_empty())] {
        if missing {
            return Err(format!("start wants {option}"));
        }
    }
    Ok(start)
}

/// A collect's word
pub fn what_of(word: &str) -> Result<What, String> {
    match word {
        "chain" => Ok(What::Chain),
        "status" => Ok(What::Status),
        _ => Err(format!("collects a chain or a status, not {word:?}")),
    }
}
