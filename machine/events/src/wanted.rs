//! What should run on a machine, as its ntwk has it: every start without a stop. Events may come in any
//! order, and more than once

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{Command, Start, What};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// by its event's id; or why it can't be read
    starts: BTreeMap<String, Result<Start, String>>,
    /// by the stop's id, the start's
    stops: BTreeMap<String, String>,
    collects: BTreeMap<String, (String, What)>,
    /// the commands keeper has reported on, in this run or an earlier one
    reported: BTreeSet<String>,
}

impl Wanted {
    /// An event by the owner. An error is for one that isn't a command, or can't be read and isn't a
    /// start: a start that can't be read is kept, to be answered
    pub fn command(&mut self, id: &str, body: &[u8]) -> Result<(), String> {
        let id = id.to_string();
        match Command::read(body) {
            Some(Ok(Command::Start(s))) => {
                self.starts.insert(id, Ok(s));
            }
            Some(Ok(Command::Stop { start })) => {
                self.stops.insert(id, start);
            }
            Some(Ok(Command::Collect { start, what })) => {
                self.collects.insert(id, (start, what));
            }
            Some(Err(e)) if crate::kind(body) == "start" => {
                self.starts.insert(id, Err(e));
            }
            Some(Err(e)) => return Err(e),
            None => return Err("not a command".to_string()),
        }
        Ok(())
    }

    /// An event by keeper: the commands it's about are its parents
    pub fn report(&mut self, parents: &[String]) {
        self.reported.extend(parents.iter().cloned());
    }

    pub fn is_stopped(&self, start: &str) -> bool {
        self.stops.values().any(|s| s == start)
    }

    /// The starts that should run
    pub fn run(&self) -> Vec<String> {
        let stopped: BTreeSet<&String> = self.stops.values().collect();
        self.starts.keys().filter(|id| !stopped.contains(id)).cloned().collect()
    }

    pub fn start(&self, id: &str) -> Option<&Result<Start, String>> {
        self.starts.get(id)
    }

    /// The stops not reported on yet, whose start is here: each with it
    pub fn stops(&self) -> Vec<(String, String)> {
        self.stops.iter().filter(|(id, start)| !self.reported.contains(*id) && self.starts.contains_key(*start)).map(|(a, b)| (a.clone(), b.clone())).collect()
    }

    /// The collects not answered yet, whose start is here. One whose start isn't here yet waits for it
    pub fn collects(&self) -> Vec<(String, String, What)> {
        let open = self.collects.iter().filter(|(id, (start, _))| !self.reported.contains(*id) && self.starts.contains_key(start));
        open.map(|(id, (start, what))| (id.clone(), start.clone(), *what)).collect()
    }
}
