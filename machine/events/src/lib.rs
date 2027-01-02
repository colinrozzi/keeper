//! What's said on a machine's ntwk, and what should run by it. No I/O: keeper (../actor), its host and
//! the command line (../cli) all use this.
//!
//! A body is lines, `<word> <rest>`, the first `kind <kind>`. Whatever may hold a newline comes last,
//! after its length. The owner says:
//!
//! ```text
//! kind machine            the genesis
//! name fleet-3
//!
//! kind start
//! name counter
//! url https://github.com/colinrozzi/keeper/releases/download/v0.2.0/keeper-example.wasm
//! sha256 <64 hex>
//! size 51234
//! restart first 1000 most 60000 quick 60000 give-up 5          or: restart never
//! grant tcp allowed_listen = ["127.0.0.1:8080"]                one line each, or none
//! state 5
//! hello
//!
//! kind stop
//! start sha256:<the start's id>
//!
//! kind collect
//! start sha256:<the start's id>
//! what chain              or: status
//! ```
//!
//! and keeper answers with a [`Report`], whose one parent is the command it's about.

#![no_std]

extern crate alloc;

mod chain;
mod grants;
mod wanted;

pub use chain::{Chain, Entry, KEEP};
pub use grants::{manifest, only, HANDLERS};
pub use wanted::Wanted;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The largest package keeper fetches
pub const MAX_PACKAGE: u64 = 10 * 1024 * 1024;

/// The genesis of a machine's ntwk, as its owner writes it: nothing in it varies, so whoever knows the
/// owner's key and the machine's name knows the ntwk's id, before it's published
pub fn genesis(name: &str) -> Result<Vec<u8>, String> {
    Ok(format!("kind machine\nname {}\n", label(name)?).into_bytes())
}

/// The ntwk of an owner's (`ed25519:<hex>`) machine of this name
pub fn ntwk_of(owner: &str, name: &str) -> Result<String, String> {
    let text = ntwk_event::encode(None, owner, &[], &genesis(name)?).map_err(|e| format!("the owner's key: {e}"))?;
    Ok(ntwk_event::id_of(&text))
}

/// A name, of a machine or an actor: it goes into manifests, file names and lines
fn label(x: &str) -> Result<&str, String> {
    let ok = !x.is_empty() && x.len() <= 64 && x.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then_some(x).ok_or_else(|| format!("{x:?} isn't a name: up to 64 lowercase letters, digits and dashes"))
}

/// What the owner says
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Start(Start),
    Stop { start: String },
    Collect { start: String, what: What },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub name: String,
    pub url: String,
    /// the package's: 64 hex
    pub sha256: String,
    pub size: u64,
    pub restart: Restart,
    /// a handler, and one `key = value` of its block, or none
    pub grants: Vec<(String, String)>,
    pub state: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Status,
    Chain,
}

/// Whether an actor that ended, by itself or not, runs again
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    Never,
    /// After a wait, all in ms: `first`, doubled for each quick end in a row after the first, `most` at
    /// most. An end sooner than `quick` after its start is a quick one; `give_up` of them in a row, and
    /// it's left
    After { first: u64, most: u64, quick: u64, give_up: u32 },
}

impl Default for Restart {
    fn default() -> Self {
        Restart::After { first: 1_000, most: 60_000, quick: 60_000, give_up: 5 }
    }
}

impl Restart {
    /// How long to wait after this many quick ends in a row (0: the last wasn't). None: it's left
    pub fn wait(&self, quick_ends: u32) -> Option<u64> {
        match *self {
            Restart::Never => None,
            Restart::After { give_up, .. } if quick_ends >= give_up => None,
            Restart::After { first, most, .. } => Some(doubled(first, quick_ends.saturating_sub(1), most)),
        }
    }

    pub fn is_quick(&self, lived: u64) -> bool {
        matches!(*self, Restart::After { quick, .. } if lived < quick)
    }
}

/// `first`, doubled `times`, `most` at most
pub fn doubled(first: u64, times: u32, most: u64) -> u64 {
    first.saturating_mul(1u64.checked_shl(times).unwrap_or(u64::MAX)).min(most)
}

/// The lines of a body, each asked for by its word
struct Lines<'a>(&'a [u8]);

impl<'a> Lines<'a> {
    fn peek(&self, word: &str) -> Option<(&'a str, &'a [u8])> {
        let end = self.0.iter().position(|&b| b == b'\n')?;
        let line = core::str::from_utf8(&self.0[..end]).ok()?;
        let rest = line.strip_prefix(word)?.strip_prefix(' ')?;
        Some((rest, &self.0[end + 1..]))
    }

    fn maybe(&mut self, word: &str) -> Option<&'a str> {
        let (value, rest) = self.peek(word)?;
        self.0 = rest;
        Some(value)
    }

    fn want(&mut self, word: &str) -> Result<&'a str, String> {
        self.maybe(word).ok_or_else(|| format!("wants a line `{word} ...` here"))
    }

    fn number(&mut self, word: &str) -> Result<u64, String> {
        number(self.want(word)?)
    }

    fn id(&mut self, word: &str) -> Result<String, String> {
        let v = self.want(word)?;
        if !ntwk_event::is_id(v) {
            return Err(format!("{word}: {v:?} isn't an event's id"));
        }
        Ok(v.to_string())
    }

    fn take(&mut self, len: u64) -> Result<&'a [u8], String> {
        if len > self.0.len() as u64 {
            return Err(format!("says {len} bytes, {} follow", self.0.len()));
        }
        let (these, rest) = self.0.split_at(len as usize);
        self.0 = rest;
        Ok(these)
    }

    fn end(&self) -> Result<(), String> {
        if self.0.is_empty() {
            return Ok(());
        }
        let line = self.0.split(|&b| b == b'\n').next().unwrap_or_default();
        Err(format!("doesn't know the line {:?}", String::from_utf8_lossy(&line[..line.len().min(80)])))
    }
}

fn number(x: &str) -> Result<u64, String> {
    x.parse().map_err(|_| format!("{x:?} isn't a number"))
}

/// A body's kind
pub fn kind(body: &[u8]) -> &str {
    Lines(body).maybe("kind").unwrap_or_default()
}

/// One line: what's in a report's `why`, whatever it says
fn one_line(x: &str) -> String {
    let mut out: String = x.chars().map(|c| if c.is_control() { ' ' } else { c }).take(2000).collect();
    if out.is_empty() {
        out.push('-');
    }
    out
}

impl Command {
    /// None: not a command, by its kind
    pub fn read(body: &[u8]) -> Option<Result<Command, String>> {
        let mut l = Lines(body);
        let kind = l.maybe("kind").filter(|k| ["start", "stop", "collect"].contains(k))?;
        if let Err(e) = l.number("at") {
            return Some(Err(e));
        }
        let read = match kind {
            "start" => Start::read(&mut l).map(Command::Start),
            "stop" => l.id("start").map(|start| Command::Stop { start }),
            "collect" => l.id("start").and_then(|start| match l.want("what")? {
                "status" => Ok(Command::Collect { start, what: What::Status }),
                "chain" => Ok(Command::Collect { start, what: What::Chain }),
                other => Err(format!("collects a chain or a status, not {other:?}")),
            }),
            _ => return None,
        };
        Some(read.and_then(|c| l.end().map(|_| c)))
    }

    /// The body, said at this time, in ms. An event is what's in it, so the same thing asked again is a
    /// command of its own only if its time is. Refused if reading it back wouldn't give this
    pub fn write(&self, at: u64) -> Result<Vec<u8>, String> {
        let body = match self {
            Command::Stop { start } => format!("kind stop\nat {at}\nstart {start}\n"),
            Command::Collect { start, what } => {
                let what = match what {
                    What::Status => "status",
                    What::Chain => "chain",
                };
                format!("kind collect\nat {at}\nstart {start}\nwhat {what}\n")
            }
            Command::Start(s) => {
                let restart = match s.restart {
                    Restart::Never => "never".to_string(),
                    Restart::After { first, most, quick, give_up } => format!("first {first} most {most} quick {quick} give-up {give_up}"),
                };
                let mut b = format!("kind start\nat {at}\nname {}\nurl {}\nsha256 {}\nsize {}\nrestart {restart}\n", s.name, s.url, s.sha256, s.size);
                for (handler, set) in &s.grants {
                    b.push_str(format!("grant {handler} {set}").trim_end());
                    b.push('\n');
                }
                b.push_str(&format!("state {}\n{}", s.state.len(), s.state));
                b
            }
        }
        .into_bytes();
        match Command::read(&body) {
            Some(Ok(c)) if c == *self => Ok(body),
            Some(Err(e)) => Err(e),
            _ => Err("a line of it holds a newline, or spaces at an end".to_string()),
        }
    }
}

impl Start {
    fn read(l: &mut Lines) -> Result<Start, String> {
        let name = label(l.want("name")?)?.to_string();
        let url = l.want("url")?.to_string();
        let sha256 = l.want("sha256")?.to_string();
        if !ntwk_event::is_id(&ntwk_event::id_from_hex(&sha256)) {
            return Err(format!("sha256: {sha256:?} isn't 64 lowercase hex"));
        }
        let size = l.number("size")?;
        if size > MAX_PACKAGE {
            return Err(format!("a package of {size} bytes: the most is {MAX_PACKAGE}"));
        }
        let restart = restart(l.want("restart")?)?;
        let mut grants = Vec::new();
        while let Some(g) = l.maybe("grant") {
            let (handler, set) = g.split_once(' ').unwrap_or((g, ""));
            grants.push((handler.to_string(), set.to_string()));
        }
        let len = l.number("state")?;
        let state = core::str::from_utf8(l.take(len)?).map_err(|_| "the state isn't text")?.to_string();
        Ok(Start { name, url, sha256, size, restart, grants, state })
    }

    /// The host it's fetched from, if it may be: one of these, over https (plain http only from this
    /// machine itself)
    pub fn host(&self, allowed: &[String]) -> Result<String, String> {
        let url = &self.url;
        // what readers of a URL disagree on isn't read at all
        if !url.bytes().all(|b| b.is_ascii_graphic() && !b"\\@<>\"`{}|^".contains(&b)) {
            return Err(format!("{url:?} isn't a URL this takes"));
        }
        let (plain, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
            (Some(r), _) => (false, r),
            (_, Some(r)) => (true, r),
            _ => return Err(format!("{url} isn't an https URL")),
        };
        let at = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = match at.rsplit_once(':') {
            Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
            _ => at,
        };
        if plain && host != "127.0.0.1" && host != "localhost" {
            return Err(format!("{url} is plain http: only https, except from this machine itself"));
        }
        if !allowed.iter().any(|a| a == host) {
            return Err(format!("{host} isn't a host this machine may fetch from ({})", allowed.join(", ")));
        }
        Ok(host.to_string())
    }
}

fn restart(x: &str) -> Result<Restart, String> {
    let words: Vec<&str> = x.split(' ').collect();
    match words.as_slice() {
        ["never"] => Ok(Restart::Never),
        ["first", first, "most", most, "quick", quick, "give-up", give_up] => Ok(Restart::After {
            first: number(first)?,
            most: number(most)?,
            quick: number(quick)?,
            give_up: number(give_up)?.try_into().map_err(|_| format!("give-up: {give_up} is too many"))?,
        }),
        _ => Err(format!("restart: wants `never`, or `first <ms> most <ms> quick <ms> give-up <times>`, not {x:?}")),
    }
}

/// What keeper says it did, signed by its node's key
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// the start it's about
    pub start: String,
    /// ms since 1970, by the machine's clock
    pub at: u64,
    pub did: Did,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Did {
    /// its init is done. The actor's id
    Started(String),
    /// the same, after it ended
    Restarted(String),
    /// it ended, and wasn't told to
    Died(String),
    /// it didn't start: not fetched, refused, or its init failed
    Failed(String),
    /// it ended quickly too many times, and is left
    GaveUp(String),
    /// as told
    Stopped,
    CollectedStatus(String),
    CollectedChain(Chain),
    /// there's no such actor here
    Gone,
}

impl Report {
    pub fn write(&self) -> Vec<u8> {
        let (kind, more) = match &self.did {
            Did::Started(actor) => ("started", format!("actor {}\n", one_line(actor))),
            Did::Restarted(actor) => ("restarted", format!("actor {}\n", one_line(actor))),
            Did::Died(why) => ("died", format!("why {}\n", one_line(why))),
            Did::Failed(why) => ("failed", format!("why {}\n", one_line(why))),
            Did::GaveUp(why) => ("gave-up", format!("why {}\n", one_line(why))),
            Did::Stopped => ("stopped", String::new()),
            Did::CollectedStatus(text) => ("collected", format!("what status\n{text}")),
            Did::CollectedChain(_) => ("collected", "what chain\n".to_string()),
            Did::Gone => ("collected", "what gone\n".to_string()),
        };
        let mut out = format!("kind {kind}\nstart {}\nat {}\n{more}", self.start, self.at).into_bytes();
        if let Did::CollectedChain(c) = &self.did {
            c.write(&mut out);
        }
        out
    }

    /// None: not a report, by its kind
    pub fn read(body: &[u8]) -> Option<Result<Report, String>> {
        let mut l = Lines(body);
        let kind = l.maybe("kind")?;
        if !["started", "restarted", "died", "failed", "gave-up", "stopped", "collected"].contains(&kind) {
            return None;
        }
        Some((|| {
            let (start, at) = (l.id("start")?, l.number("at")?);
            let did = match kind {
                "started" => Did::Started(l.want("actor")?.to_string()),
                "restarted" => Did::Restarted(l.want("actor")?.to_string()),
                "died" => Did::Died(l.want("why")?.to_string()),
                "failed" => Did::Failed(l.want("why")?.to_string()),
                "gave-up" => Did::GaveUp(l.want("why")?.to_string()),
                "stopped" => Did::Stopped,
                _ => match l.want("what")? {
                    "gone" => Did::Gone,
                    "chain" => Did::CollectedChain(Chain::read(&mut l)?),
                    _ => Did::CollectedStatus(String::from_utf8_lossy(l.take(l.0.len() as u64)?).into_owned()),
                },
            };
            l.end()?;
            Ok(Report { start, at, did })
        })())
    }
}

/// The line `keeper-machine key` prints, for `add`: which machine, where it's reached, whose it is, and
/// its node's key. All of it is public
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub name: String,
    /// where its node listens, `host:port`
    pub address: String,
    /// the key its nodes are vouched for by, `ed25519:<hex>`: who to sync with
    pub person: String,
    /// its node's: what reports are signed with
    pub node: String,
}

impl Machine {
    pub fn read(line: &str) -> Result<Machine, String> {
        match line.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["machine", name, address, person, node] => {
                label(name)?;
                for k in [person, node] {
                    ntwk_event::hex_of_key(k).ok_or_else(|| format!("{k:?} isn't a key"))?;
                }
                Ok(Machine { name: name.to_string(), address: address.to_string(), person: person.to_string(), node: node.to_string() })
            }
            _ => Err("wants the line `keeper-machine key` prints: machine <name> <host:port> <key> <key>".to_string()),
        }
    }

    pub fn write(&self) -> String {
        format!("machine {} {} {} {}\n", self.name, self.address, self.person, self.node)
    }
}

/// What the host starts keeper with, as its initial state
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bootstrap {
    /// whose commands count: `ed25519:<hex>`
    pub owner: String,
    pub name: String,
    pub listen: String,
    /// keeper's filesystem grant, whole
    pub folder: String,
    /// where packages may come from
    pub hosts: Vec<String>,
}

impl Bootstrap {
    pub fn write(&self) -> String {
        let mut out = format!("owner {}\nname {}\nlisten {}\nfolder {}\n", self.owner, self.name, self.listen, self.folder);
        for h in &self.hosts {
            out.push_str(&format!("host {h}\n"));
        }
        out
    }

    pub fn read(text: &str) -> Result<Bootstrap, String> {
        let mut l = Lines(text.as_bytes());
        let mut b = Bootstrap {
            owner: l.want("owner")?.to_string(),
            name: l.want("name")?.to_string(),
            listen: l.want("listen")?.to_string(),
            folder: l.want("folder")?.to_string(),
            hosts: Vec::new(),
        };
        while let Some(h) = l.maybe("host") {
            b.hosts.push(h.to_string());
        }
        l.end()?;
        ntwk_of(&b.owner, &b.name)?;
        Ok(b)
    }
}

#[cfg(test)]
mod tests;
