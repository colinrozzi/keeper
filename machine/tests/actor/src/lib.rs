//! An actor that goes wrong as its state says, for the tests (../../keeper.rs). A word a line:
//! `err` its init fails; `spin` its init never ends, computing; `read <file>` its init reads that (a
//! named pipe that nobody writes to: waiting for good); `log <n>` it logs n lines; `die <ms>` it
//! panics that long after its init.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use packr_guest::{export, import, pack_types, Value};

packr_guest::setup_guest!();

pack_types! {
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
            log: func(msg: string),
            panic: func(reason: string) -> result<_, string>,
        }
        theater:simple/timer {
            set-interval: func(name: string, interval-ms: u64) -> result<string, string>,
        }
        theater:simple/filesystem {
            read-file: func(path: string) -> result<list<u8>, filesystem-error>,
        }
    }

    exports {
        theater:simple/actor.init: func(config: value) -> result<_, string>,
        theater:simple/timer.handle-tick: func(name: string) -> result<_, string>,
    }
}

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/self", name = "panic")]
fn end_with(reason: String) -> Result<(), String>;
#[import(module = "theater:simple/timer", name = "set-interval")]
fn set_interval(name: String, interval_ms: u64) -> Result<String, String>;
#[import(module = "theater:simple/filesystem", name = "read-file")]
fn read_file(path: String) -> Value;

static TICKED: theater_guest::StateCell<bool> = theater_guest::StateCell::new();

#[export(name = "theater:simple/actor.init")]
fn init(config: Value) -> Result<(), String> {
    let Value::String(config) = config else { return Err("wants its state as text".to_string()) };
    for line in config.lines() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let n = || rest.parse::<u64>().map_err(|_| format!("{line}: not a number"));
        match word {
            "err" => return Err("asked to err".to_string()),
            "spin" => loop {
                core::hint::black_box(0);
            },
            "read" => {
                if let Value::Result { value: Err(e), .. } = read_file(rest.to_string()) {
                    return Err(format!("{e:?}"));
                }
            }
            "log" => (0..n()?).for_each(|i| log(format!("line {i}"))),
            "die" => {
                set_interval("die".to_string(), n()?)?;
            }
            _ => return Err(format!("doesn't know {line:?}")),
        }
    }
    Ok(())
}

/// A timer goes off at once, and then after each interval: the second is the one meant
#[export(name = "theater:simple/timer.handle-tick")]
fn handle_tick(_name: String) -> Result<(), String> {
    if TICKED.is_set() {
        return end_with("asked to die".to_string());
    }
    TICKED.set(true);
    Ok(())
}
