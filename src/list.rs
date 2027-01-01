//! The list: a TOML file of the apps to keep up (examples/keep.toml), and what it comes to: each
//! app's manifest and packages, and what the runtime's handlers have to allow for all of them
//! together.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ntwk_host::theater;
use serde::Deserialize;
use theater::config::actor_manifest::{FileSystemHandlerConfig, HandlerConfig, HttpClientHandlerConfig, ManifestConfig};
use theater::config::inheritance::HandlerPermissionPolicy;
use theater_handler_process::ProcessHandlerConfig;
use theater_handler_tcp::TcpHandlerConfig;

/// The handlers an app can be granted
pub const HANDLERS: [&str; 12] = ["self", "rpc", "message-server", "random", "lifecycle", "runtime", "filesystem", "keys", "tcp", "process", "timer", "http-client"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    restarts: Restarts,
    #[serde(default)]
    app: BTreeMap<String, Entry>,
}

/// When to start an app again, and when to stop trying
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Restarts {
    /// a death this soon after a start is a quick one
    pub quick_seconds: f64,
    /// this many quick deaths in a row, and it's not started again until asked
    pub give_up_after: u32,
    /// the wait before a restart: this, doubled for each quick death in a row after the first
    pub first_wait_seconds: f64,
    /// but no longer than this
    pub most_wait_seconds: f64,
}

impl Default for Restarts {
    fn default() -> Self {
        Restarts { quick_seconds: 60.0, give_up_after: 5, first_wait_seconds: 1.0, most_wait_seconds: 60.0 }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    package: String,
    #[serde(default)]
    spawns: Vec<String>,
    home: String,
    sync: Option<String>,
    setup: Option<Setup>,
    peers: Option<Peers>,
    /// as in a Theater manifest: `[[app.x.handler]]`, `[app.x.permission_policy.runtime]`
    #[serde(default)]
    handler: Vec<toml::Table>,
    #[serde(default)]
    permission_policy: HandlerPermissionPolicy,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    call: String,
    #[serde(default)]
    args: Vec<Arg>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Arg {
    Text(String),
    /// a file's text: a path from the package's folder
    File { file: String },
}

/// How an app finds its kind on this machine
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Peers {
    /// what its root exports `add-peer` and `tick` in
    pub interface: String,
    /// the folder they list themselves in, in `$NTWK_PEERS`
    pub folder: String,
}

/// An app to keep up
#[derive(Debug, Clone)]
pub struct App {
    pub name: String,
    pub home: PathBuf,
    /// where it syncs
    pub sync: String,
    pub peers: Option<Peers>,
    /// its root's manifest. Its package is the app's name: what the keeper spawns it by
    pub manifest: ManifestConfig,
    pub root: Arc<Vec<u8>>,
    /// by name: the only packages its actors may spawn, its root's among them
    pub packages: BTreeMap<String, Arc<Vec<u8>>>,
    pub setup: String,
    pub args: Vec<String>,
}

/// What a runtime needs to run every app on the list
pub struct List {
    pub restarts: Restarts,
    pub apps: Vec<App>,
    /// what the keeper has to have, to grant each app its own
    pub all: Union,
}

/// Every app's grants together
#[derive(Debug, Default, PartialEq)]
pub struct Union {
    /// the folder that has every app's in it
    pub files: Option<PathBuf>,
    pub keys: BTreeSet<String>,
    /// none: no app has it
    pub tcp: Option<TcpHandlerConfig>,
    pub process: Option<ProcessHandlerConfig>,
    /// the hosts any app may send HTTP requests to
    pub http: BTreeSet<String>,
}

impl List {
    /// Read the list. `address` gives an app that syncs, and doesn't say where, its address
    pub fn read(file: &Path, address: impl Fn(&str) -> Result<String, String>) -> Result<List, String> {
        let said = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
        let text = std::fs::read_to_string(file).map_err(|e| said(&e))?;
        let f: File = toml::from_str(&text).map_err(|e| said(&e))?;
        let r = &f.restarts;
        if [r.quick_seconds, r.first_wait_seconds, r.most_wait_seconds].iter().any(|s| !s.is_finite() || *s < 0.0) || r.give_up_after == 0 {
            return Err(said(&"restarts: seconds from 0 up, and give_up_after from 1"));
        }
        // paths in it are from its own folder
        let dir = std::path::absolute(file).map_err(|e| said(&e))?.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut list = List { restarts: f.restarts, apps: Vec::new(), all: Union::default() };
        for (name, e) in f.app {
            list.add(&dir, &name, e, &address).map_err(|e| said(&format!("app {name}: {e}")))?;
        }
        Ok(list)
    }

    fn add(&mut self, dir: &Path, name: &str, e: Entry, address: &impl Fn(&str) -> Result<String, String>) -> Result<(), String> {
        // it names files of the keeper's, and a timer
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err("a name is letters, digits, - and _".to_string());
        }
        let package = path(dir, &e.package);
        let root = package.file_stem().filter(|_| package.extension().is_some_and(|x| x == "wasm")).ok_or("package: the path of a .wasm")?.to_string_lossy().into_owned();
        let beside = package.parent().unwrap_or(dir).to_path_buf();
        let mut packages = BTreeMap::new();
        for p in std::iter::once(&root).chain(&e.spawns) {
            let from = beside.join(format!("{p}.wasm"));
            let wasm = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
            packages.insert(p.clone(), Arc::new(wasm));
        }

        let home = path(dir, &e.home);
        std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
        let home = std::fs::canonicalize(&home).map_err(|e| format!("{}: {e}", home.display()))?;
        let sync = match e.sync {
            Some(s) => s,
            None => address(name)?,
        };
        let blanks = [("{home}", home.to_string_lossy().into_owned()), ("{your-home}", crate::your_home().to_string_lossy().into_owned()), ("{sync}", sync.clone()), ("{hostname}", hostname())];
        let fill = |text: &str| fill(text, &blanks);

        let mut handlers = Vec::new();
        for mut block in e.handler {
            for (_, v) in block.iter_mut() {
                fill_in(v, &fill)?;
            }
            // it may spawn its own app's packages (spawns.rs)
            if block.get("type").and_then(|t| t.as_str()) == Some("runtime") && !block.contains_key("deny") {
                block.insert("app".to_string(), name.into());
            }
            let block: HandlerConfig = toml::Value::Table(block).try_into().map_err(|e: toml::de::Error| e.to_string())?;
            let of = block.type_name().to_string();
            if !HANDLERS.contains(&of.as_str()) {
                return Err(format!("no handler {of:?}: there's {}", HANDLERS.join(", ")));
            }
            if handlers.iter().any(|h: &HandlerConfig| h.type_name() == of) {
                return Err(format!("handler {of} twice"));
            }
            if !block.denied() {
                self.all.add(&block).map_err(|e| format!("handler {of}: {e}"))?;
            }
            handlers.push(block);
        }
        // a handler left out would come from the keeper, which has every app's
        for of in HANDLERS {
            if !handlers.iter().any(|h| h.type_name() == of) {
                handlers.push(HandlerConfig::new(of, Deny { deny: true }));
            }
        }

        let (setup, args) = match e.setup {
            Some(s) => {
                let args = s.args.iter().map(|a| match a {
                    Arg::Text(t) => fill(t),
                    Arg::File { file } => {
                        let from = path(&beside, file);
                        std::fs::read_to_string(&from).map_err(|e| format!("{}: {e}", from.display()))
                    }
                });
                (s.call, args.collect::<Result<_, _>>()?)
            }
            None => (String::new(), Vec::new()),
        };
        let manifest = ManifestConfig {
            name: root,
            version: "0.1.0".to_string(),
            package: name.to_string(),
            description: None,
            long_description: None,
            initial_state: None,
            static_package: false,
            permission_policy: e.permission_policy,
            handlers,
        };
        self.apps.push(App { name: name.to_string(), home, sync, peers: e.peers, root: packages[&manifest.name].clone(), packages, manifest, setup, args });
        Ok(())
    }
}

#[derive(serde::Serialize)]
struct Deny {
    deny: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keys {
    keys: Vec<String>,
}

impl Union {
    /// Widen this by an app's block
    fn add(&mut self, block: &HandlerConfig) -> Result<(), String> {
        let bad = |e: toml::de::Error| e.message().to_string();
        match block.type_name() {
            "filesystem" => {
                let c: FileSystemHandlerConfig = block.parse().map_err(|e| e.to_string())?;
                if let Some(p) = c.path.filter(|_| c.new_dir != Some(true)) {
                    if !p.is_absolute() {
                        return Err(format!("path {}: not a full path (from its home: {{home}}/...)", p.display()));
                    }
                    self.files = Some(match self.files.take() {
                        Some(have) => have.ancestors().find(|a| p.starts_with(a)).unwrap_or(Path::new("/")).to_path_buf(),
                        None => p,
                    });
                }
            }
            "keys" => self.keys.extend(block.parse::<Keys>().map_err(bad)?.keys),
            "http-client" => self.http.extend(block.parse::<HttpClientHandlerConfig>().map_err(|e| e.to_string())?.allowed_hosts),
            "tcp" => {
                let c: TcpHandlerConfig = block.parse().map_err(bad)?;
                let have = self.tcp.get_or_insert_with(|| TcpHandlerConfig { allowed_listen: Some(Vec::new()), allowed_connect: Some(Vec::new()), ..Default::default() });
                join(&mut have.allowed_listen, c.allowed_listen);
                join(&mut have.allowed_connect, c.allowed_connect);
            }
            "process" => {
                let c: ProcessHandlerConfig = block.parse().map_err(bad)?;
                let have = self.process.get_or_insert_with(|| ProcessHandlerConfig { allowed_programs: Some(Vec::new()), inherit_env: false, ..Default::default() });
                join(&mut have.allowed_programs, c.allowed_programs);
                have.inherit_env |= c.inherit_env;
            }
            _ => {}
        }
        Ok(())
    }
}

/// Both of two lists of what's allowed, where none allows anything
fn join(have: &mut Option<Vec<String>>, more: Option<Vec<String>>) {
    match (have.as_mut(), more) {
        (Some(have), Some(more)) => {
            for m in more {
                if !have.contains(&m) {
                    have.push(m);
                }
            }
        }
        _ => *have = None,
    }
}

/// A path in the list: from your home if it starts with `~/`, else from `dir`
fn path(dir: &Path, p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => crate::your_home().join(rest),
        None => dir.join(p),
    }
}

/// Fill in a text's blanks. A `{word}` that isn't one is a mistake
fn fill(text: &str, blanks: &[(&str, String)]) -> Result<String, String> {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match blanks.iter().find(|(b, _)| rest.starts_with(b)) {
            Some((b, with)) => {
                out.push_str(with);
                rest = &rest[b.len()..];
            }
            None => return Err(format!("{text:?}: the blanks are {{home}}, {{your-home}}, {{sync}} and {{hostname}}")),
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn fill_in(v: &mut toml::Value, fill: &impl Fn(&str) -> Result<String, String>) -> Result<(), String> {
    match v {
        toml::Value::String(s) => *s = fill(s)?,
        toml::Value::Array(all) => {
            for v in all {
                fill_in(v, fill)?;
            }
        }
        toml::Value::Table(t) => {
            for (_, v) in t.iter_mut() {
                fill_in(v, fill)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// This machine's short name
fn hostname() -> String {
    let out = std::process::Command::new("hostname").arg("-s").output().ok();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|h| !h.is_empty()).unwrap_or_else(|| "keeper".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list in a folder of its own, with a few packages beside it
    fn read(text: &str) -> Result<List, String> {
        let dir = tempfile::tempdir().unwrap();
        for (name, wasm) in [("a/root", "a"), ("a/node", "node"), ("b/other", "b"), ("b/node", "another node"), ("c/third", "c"), ("c/node", "node")] {
            let at = dir.path().join(format!("{name}.wasm"));
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, wasm).unwrap();
        }
        std::fs::write(dir.path().join("a/node.toml"), "path = \"{store}\"").unwrap();
        std::fs::write(dir.path().join("keep.toml"), text).unwrap();
        List::read(&dir.path().join("keep.toml"), |_| Ok("127.0.0.1:7".to_string()))
    }

    fn block(list: &List, app: usize, of: &str) -> HandlerConfig {
        list.apps[app].manifest.handlers.iter().find(|h| h.type_name() == of).unwrap().clone()
    }

    #[test]
    fn blanks_files_and_defaults() {
        let list = read(
            r#"
            [app.one]
            package = "a/root.wasm"
            spawns = ["node"]
            home = "homes/one"
            setup = { call = "x:y/z.setup", args = ["{home}/in", "{sync}", "{your-home}/x", { file = "node.toml" }] }
            [[app.one.handler]]
            type = "tcp"
            allowed_listen = ["{sync}"]
            "#,
        )
        .unwrap();
        let a = &list.apps[0];
        assert!(a.home.ends_with("homes/one") && a.home.is_absolute());
        assert_eq!(a.args, [&format!("{}/in", a.home.display()), "127.0.0.1:7", &format!("{}/x", crate::your_home().display()), "path = \"{store}\""], "a file is as it is");
        assert_eq!(a.packages.keys().collect::<Vec<_>>(), ["node", "root"]);
        assert_eq!((a.manifest.name.as_str(), a.manifest.package.as_str()), ("root", "one"));
        let tcp: TcpHandlerConfig = block(&list, 0, "tcp").parse().unwrap();
        assert_eq!(tcp.allowed_listen, Some(vec!["127.0.0.1:7".to_string()]));
        // what it isn't granted, it's denied, or it would have the keeper's
        assert!(["process", "keys", "http-client"].iter().all(|h| block(&list, 0, h).denied()));
        assert_eq!(list.restarts.give_up_after, 5);
    }

    #[test]
    fn the_keeper_has_every_apps_grant_and_no_more() {
        let list = read(
            r#"
            [app.one]
            package = "a/root.wasm"
            home = "homes/one"
            handler = [
                { type = "filesystem", path = "{home}" },
                { type = "keys", keys = ["me"] },
                { type = "process", allowed_programs = ["tmux", "git"] },
                { type = "tcp", allowed_listen = ["{sync}"] },
                { type = "http-client", allowed_hosts = ["api.example.com"] },
            ]
            [app.two]
            package = "c/third.wasm"
            home = "homes/two"
            handler = [
                { type = "filesystem", path = "{home}/in" },
                { type = "keys", keys = ["me", "you"] },
                { type = "process", allowed_programs = ["git"], inherit_env = false },
            ]
            "#,
        )
        .unwrap();
        assert!(list.all.files.as_ref().unwrap().ends_with("homes"), "{:?}", list.all.files);
        assert_eq!(list.all.keys.iter().collect::<Vec<_>>(), ["me", "you"]);
        let process = list.all.process.unwrap();
        assert_eq!((process.allowed_programs, process.inherit_env), (Some(vec!["tmux".to_string(), "git".to_string()]), true));
        let tcp = list.all.tcp.unwrap();
        assert_eq!((tcp.allowed_listen.map(|l| l.len()), tcp.allowed_connect), (Some(1), None), "connecting anywhere wasn't ruled out");
        assert_eq!(list.all.http.iter().collect::<Vec<_>>(), ["api.example.com"]);
    }

    #[test]
    fn each_apps_packages_are_its_own() {
        let app = |name: &str, package: &str| format!("[app.{name}]\npackage = \"{package}.wasm\"\nspawns = [\"node\"]\nhome = \"{name}\"\nhandler = [{{ type = \"runtime\" }}]\n");
        let list = read(&format!("{}{}", app("one", "a/root"), app("two", "b/other"))).unwrap();
        let node = |n: usize| list.apps[n].packages["node"].as_slice();
        assert_eq!((node(0), node(1)), (&b"node"[..], &b"another node"[..]));
        assert_eq!((list.apps[0].root.as_slice(), list.apps[1].root.as_slice()), (&b"a"[..], &b"b"[..]));
        assert!(!list.apps[1].packages.contains_key("root"));
        // and its root's runtime handler is told whose they are
        assert_eq!(block(&list, 1, "runtime").parse::<crate::spawns::Of>().unwrap().app, "two");
    }

    #[test]
    fn mistakes_are_said() {
        let app = |rest: &str| format!("[app.one]\npackage = \"a/root.wasm\"\nhome = \"h\"\n{rest}");
        for (text, says) in [
            (app("spawns = [\"nothing\"]"), "nothing.wasm"),
            (app("hoem = \"h\""), "hoem"),
            (app("setup = { call = \"x\", args = [\"{hom}\"] }"), "{home}, {your-home}, {sync}"),
            (app("handler = [{ type = \"disk\" }]"), "no handler \"disk\""),
            (app("handler = [{ type = \"self\" }, { type = \"self\" }]"), "twice"),
            (app("handler = [{ type = \"filesystem\", path = \"x\" }]"), "not a full path"),
            ("[app.\"a b\"]\npackage = \"a/root.wasm\"\nhome = \"h\"".to_string(), "a name is"),
            ("[app.one]\npackage = \"a/root\"\nhome = \"h\"".to_string(), ".wasm"),
            ("[restarts]\ngive_up_after = 0".to_string(), "give_up_after"),
        ] {
            let e = read(&text).err().unwrap_or_else(|| panic!("no mistake in {text}"));
            assert!(e.contains(says), "{text}: {e}");
        }
    }
}
