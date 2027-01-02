//! The last of an actor's chain, kept within what one event holds

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{number, Lines};

/// An event's text is 1 MiB at most (ntwk's node): this leaves room for its lines
pub const KEEP: usize = 1024 * 1024 - 4096;

/// What an [`Entry`] costs in memory beside its bytes, about: many small events cost more than they hold
const OVERHEAD: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// which of the actor's runs, from 1: a restarted actor's chain follows its last one's
    pub run: u32,
    /// its type, as Theater names it
    pub kind: String,
    /// Theater's encoding of it
    pub data: Vec<u8>,
}

impl Entry {
    fn head(&self) -> String {
        format!("event {} {} {}\n", self.run, self.data.len(), self.kind)
    }

    fn cost(&self) -> usize {
        self.head().len().max(OVERHEAD) + self.data.len() + 1
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chain {
    pub entries: VecDeque<Entry>,
    size: usize,
    /// events that came and aren't here: older ones, and ones larger than all of this
    pub left_out: u64,
    /// events Theater had to drop before keeper saw them
    pub dropped: u64,
}

impl Chain {
    pub fn push(&mut self, run: u32, kind: &str, data: Vec<u8>) {
        let e = Entry { run, kind: kind.chars().map(|c| if c.is_control() { ' ' } else { c }).collect(), data };
        let cost = e.cost();
        if cost > KEEP {
            self.left_out += 1;
            return;
        }
        self.size += cost;
        self.entries.push_back(e);
        while self.size > KEEP {
            let Some(old) = self.entries.pop_front() else { break };
            self.size -= old.cost();
            self.left_out += 1;
        }
    }

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(format!("left-out {}\ndropped {}\n", self.left_out, self.dropped).as_bytes());
        for e in &self.entries {
            out.extend_from_slice(e.head().as_bytes());
            out.extend_from_slice(&e.data);
            out.push(b'\n');
        }
    }

    pub(crate) fn read(l: &mut Lines) -> Result<Chain, String> {
        let (left_out, dropped) = (l.number("left-out")?, l.number("dropped")?);
        let mut c = Chain::default();
        while let Some(head) = l.maybe("event") {
            let mut words = head.splitn(3, ' ');
            let mut next = || words.next().ok_or("an event wants its run, its length and its type");
            let (run, len, kind) = (number(next()?)?, number(next()?)?, next()?.to_string());
            let data = l.take(len)?.to_vec();
            if l.take(1)? != b"\n" {
                return Err("an event is longer than it says".to_string());
            }
            let e = Entry { run: run as u32, kind, data };
            c.size += e.cost();
            c.entries.push_back(e);
        }
        (c.left_out, c.dropped) = (left_out, dropped);
        Ok(c)
    }
}
