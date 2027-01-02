//! An actor's manifest: what its start grants it, and nothing else

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::Start;

/// The handlers the host has (../../src/lib.rs): each one a start doesn't name is denied, so the actor
/// can't even import it
pub const HANDLERS: [&str; 11] = ["self", "timer", "random", "tcp", "filesystem", "rpc", "keys", "lifecycle", "message-server", "runtime", "http-client"];

/// The manifest of a start's actor, and the folder it's granted, if it is: under `files`, which is
/// keeper's folder for its actors' files.
///
/// Its package is a name only. Theater would read a path there, or fetch a URL, unchecked; keeper gives
/// it the bytes.
pub fn manifest(start: &Start, files: &str) -> Result<(String, Option<String>), String> {
    let mut granted: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut folder = None;
    for (handler, set) in &start.grants {
        let (key, value) = match set.split_once('=') {
            Some((k, v)) => (k.trim(), v.trim()),
            None if set.is_empty() => ("", ""),
            None => return Err(format!("grant {handler}: {set:?} isn't `key = value`")),
        };
        let line = match (handler.as_str(), key) {
            ("self" | "timer" | "random", "") => String::new(),
            ("tcp", "allowed_listen") => format!("allowed_listen = {}\n", strings(value).ok_or_else(|| format!("grant tcp: {value:?} isn't a list of addresses"))?),
            ("filesystem", "path") => {
                let path = string(value).filter(|p| is_inside(p)).ok_or_else(|| format!("grant filesystem: {value:?} isn't the path of a folder under keeper's files"))?;
                folder = Some(format!("{files}/{path}"));
                format!("path = {:?}\n", format!("{files}/{path}"))
            }
            ("tcp", "") => return Err("grant tcp: wants allowed_listen = [\"127.0.0.1:<port>\"]".to_string()),
            ("filesystem", "") => return Err("grant filesystem: wants path = \"<folder>\"".to_string()),
            ("self" | "timer" | "random" | "tcp" | "filesystem", key) => return Err(format!("grant {handler}: {key} can't be set by a start")),
            (other, _) => return Err(format!("grant {other}: a start can grant self, timer, random, tcp and filesystem")),
        };
        let lines = granted.entry(handler).or_default();
        if lines.iter().any(|l| !l.is_empty()) {
            return Err(format!("grant {handler}: {key} is there twice"));
        }
        lines.push(line);
    }
    let mut blocks: Vec<(&str, String)> = granted.into_iter().map(|(h, lines)| (h, lines.concat())).collect();
    if let Some((_, tcp)) = blocks.iter_mut().find(|(h, _)| *h == "tcp") {
        // Theater takes an absent list for any address
        tcp.push_str("allowed_connect = []\n");
    }
    let blocks: Vec<(&str, &str)> = blocks.iter().map(|(h, b)| (*h, b.as_str())).collect();
    let named = only("keeper-start", &blocks).replacen("name = \"keeper-start\"", &format!("name = {:?}", start.name), 1);
    Ok((named, folder))
}

/// The manifest of a package with these handlers, each with its block's lines, and no others
pub fn only(package: &str, blocks: &[(&str, &str)]) -> String {
    let mut out = format!("name = {package:?}\nversion = \"0.1.0\"\npackage = {package:?}\n");
    for h in HANDLERS {
        let block = blocks.iter().find(|(name, _)| *name == h).map_or("deny = true", |(_, lines)| lines.trim_end());
        out.push_str(&format!("\n[[handler]]\ntype = {h:?}\n{block}\n"));
    }
    out
}

/// A TOML string without escapes: what one is here
fn string(x: &str) -> Option<&str> {
    let x = x.strip_prefix('"')?.strip_suffix('"')?;
    x.chars().all(|c| !c.is_control() && c != '"' && c != '\\').then_some(x)
}

/// A TOML list of them, written again by this
fn strings(x: &str) -> Option<String> {
    let inner = x.strip_prefix('[')?.strip_suffix(']')?.trim();
    let inner = inner.strip_suffix(',').unwrap_or(inner);
    if inner.trim().is_empty() {
        return Some("[]".to_string());
    }
    let all: Option<Vec<String>> = inner.split(',').map(|s| string(s.trim()).map(|s| format!("{s:?}"))).collect();
    Some(format!("[{}]", all?.join(", ")))
}

/// A relative path that stays under where it starts
fn is_inside(path: &str) -> bool {
    path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}
