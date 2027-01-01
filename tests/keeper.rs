//! A keeper with ntwk-agents' app as a runner, from examples/keep.toml: its agents are in real tmux,
//! on a socket of the test's own, and are started with ntwk-agents' own one-shot commands. All
//! they'd share with yours (homes, keys, the peers folder, the keeper's folder) is in a folder of the
//! test's. `nix develop .#test` says where the app and the commands are.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use keeper::{Keeper, Options, Status};
use ntwk_host::theater::id::TheaterId;
use serde_json::Value;

/// A tmux server of the test's own: gone, with its socket file, however the test ends
struct Server(String);

impl Drop for Server {
    fn drop(&mut self) {
        let path = Command::new("tmux").args(["-L", &self.0, "display-message", "-p", "#{socket_path}"]).output();
        let _ = Command::new("tmux").args(["-L", &self.0, "kill-server"]).output();
        if let Ok(out) = path {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if path.ends_with(&self.0) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// A process that's stopped however the test ends
struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct World {
    dir: tempfile::TempDir,
    socket: String,
    _server: Server,
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("no ${name}: run the tests in nix develop .#test"))
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).trim().to_string()
}

/// A repo for an agent to work on
fn a_repo(at: &Path) {
    std::fs::create_dir(at).unwrap();
    for args in [&["init", "-q"][..], &["-c", "user.name=test", "-c", "user.email=test@example.com", "commit", "-q", "--allow-empty", "-m", "first"]] {
        assert!(Command::new("git").arg("-C").arg(at).args(args).status().unwrap().success());
    }
}

/// Put a claude first in this process's PATH that only stays: no test starts a real one. An agent gets the PATH of the
/// tmux client that starts it, so the keeper's, which runs in this process
fn stand_in_claude() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let bin = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude"), "#!/bin/sh\nexec sleep 300\n").unwrap();
        std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));
    });
}

impl World {
    /// `more` goes after the example's list
    fn new(test: &str, more: &str) -> World {
        stand_in_claude();
        let dir = tempfile::tempdir().unwrap();
        let socket = format!("keeper-test-{}-{test}", std::process::id());
        let server = Server(socket.clone());
        assert!(Command::new("tmux").args(["-L", &socket, "new-session", "-d", "-s", "decoy", "sleep", "600"]).status().unwrap().success());
        let w = World { dir, socket, _server: server };
        let mut list = include_str!("../examples/keep.toml").to_string();
        for (from, to) in [
            ("~/.local/share/keeper/packages/agents/agents-app.wasm".to_string(), format!("{}/agents-app.wasm", env("NTWK_AGENTS_APP"))),
            ("~/.local/share/ntwk-agents/runner".to_string(), w.at("agents").to_string_lossy().into_owned()),
            (r#""{hostname}", "", """#.to_string(), format!(r#""test", "{}", """#, w.socket)),
        ] {
            assert_eq!(list.matches(&format!("{from}{}", if from.starts_with('~') { "\"" } else { "" })).count(), 1, "{from}");
            list = list.replace(&from, &to);
        }
        list = list.replace("{your-home}", &w.dir.path().to_string_lossy());
        assert!(!list.lines().any(|l| !l.starts_with('#') && l.contains('~')), "nothing of yours: {list}");
        std::fs::write(w.at("keep.toml"), format!("{list}\n{more}")).unwrap();
        w
    }

    fn at(&self, p: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(p)
    }

    async fn keeper(&self) -> Keeper {
        self.try_keeper().await.unwrap()
    }

    async fn try_keeper(&self) -> Result<Keeper, String> {
        Keeper::run(Options { home: self.at("keeper"), list: self.at("keep.toml"), keys: self.at("keys"), peers: self.at("peers") }).await
    }

    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args).env("KEEPER_HOME", self.at("keeper")).env("NTWK_AGENTS_HOME", self.at("front")).env("NTWK_KEYS", self.at("keys")).env("NTWK_PEERS", self.at("peers"));
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    async fn cmd(&self, program: &str, args: &[&str]) -> Output {
        let mut c = self.command(program, args);
        tokio::task::spawn_blocking(move || c.output().unwrap()).await.unwrap()
    }

    /// One of the keeper's commands, that should succeed: its stdout
    async fn ask(&self, args: &[&str]) -> String {
        let o = self.cmd(env!("CARGO_BIN_EXE_keeper"), args).await;
        assert!(o.status.success(), "keeper {args:?}: {o:?}");
        out(&o)
    }

    /// One of ntwk-agents'
    async fn agents(&self, args: &[&str]) -> String {
        let o = self.cmd(&env("NTWK_AGENTS"), args).await;
        assert!(o.status.success(), "ntwk-agents {args:?}: {o:?}");
        out(&o)
    }

    fn has(&self, session: &str) -> bool {
        Command::new("tmux").args(["-L", &self.socket, "has-session", "-t", &format!("={session}")]).stderr(Stdio::null()).status().unwrap().success()
    }

    /// The addresses listed among the agents apps
    fn listed(&self) -> Vec<String> {
        let Ok(all) = std::fs::read_dir(self.at("peers/agents")) else { return Vec::new() };
        all.map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect()
    }

    /// Wait for what's listed to be this many
    async fn until_listed(&self, n: usize) {
        for _ in 0..200 {
            if self.listed().len() == n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("listed: {:?}, not {n}", self.listed());
    }
}

/// Wait for an app to be as wanted
async fn until(k: &Keeper, app: &str, what: &str, want: impl Fn(&Status) -> bool) -> Status {
    let mut last = None;
    for _ in 0..600 {
        let a = k.actor().ls().await.unwrap().into_iter().find(|a| a.name == app).unwrap();
        if want(&a) {
            return a;
        }
        last = Some(a);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{app} never {what}: {last:?}; {:#?}", k.actor().events(app).await);
}

async fn up(k: &Keeper, app: &str) -> Status {
    until(k, app, "up", |a| a.state == "up").await
}

async fn kill(k: &Keeper, id: &str) {
    k.actor().kill(TheaterId::parse(id).unwrap()).await.unwrap();
}

async fn names(k: &Keeper) -> Vec<String> {
    let mut all: Vec<String> = k.actor().actors().await.unwrap().into_iter().map(|(_, n)| n).collect();
    all.sort();
    all
}

/// Wait until these are the actors there are: nothing's left over, or twice
async fn until_names(k: &Keeper, want: &[&str]) {
    for _ in 0..100 {
        if names(k).await == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(names(k).await, want);
}

const ALL: [&str; 5] = ["agent-core", "agent-runner", "agents-app", "keeper", "ntwk-node"];
const QUICKLY: &str = "[restarts]\nfirst_wait_seconds = 0.1\ngive_up_after = 3";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_outlives_its_runners_root_which_comes_back() {
    let w = World::new("agent", "");
    let k = w.keeper().await;
    let first = up(&k, "agents").await;
    assert_eq!(first.restarts, 0);
    w.until_listed(1).await;

    let runners: Value = serde_json::from_str(&w.agents(&["runners", "--json"]).await).unwrap();
    assert_eq!(runners.as_array().map(|r| r.len()), Some(1));
    assert_eq!(runners[0]["name"], "test");
    let repo = w.at("work");
    a_repo(&repo);
    let line = w.agents(&["work", "--host", "--name", "sleeper", repo.to_str().unwrap()]).await;
    let session = line.strip_prefix("tmux attach -t ").unwrap();
    assert!(w.has(session));

    kill(&k, &first.root).await;
    let second = until(&k, "agents", "back", |a| a.state == "up" && a.root != first.root).await;
    assert_eq!(second.restarts, 1);
    assert!(second.why.contains("killed"), "{second:?}");
    until_names(&k, &ALL).await;
    w.until_listed(1).await;

    // the runner started again has the same agent, and stops it
    let ls: Value = serde_json::from_str(&w.agents(&["ls", "--json"]).await).unwrap();
    assert_eq!((&ls[0]["name"], &ls[0]["status"], &ls[0]["session"]), (&"sleeper".into(), &"running".into(), &session.into()));
    assert!(w.has(session));

    // and it says so itself, as one that ntwk-agents runs does
    let o = w.command(&env("NTWK_AGENTS"), &["runner", "status", "--json"]).env("NTWK_AGENTS_HOME", w.at("agents")).output().unwrap();
    let status: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {o:?}"));
    assert_eq!((&status["name"], &status["up"], &status["failing"], &status["agents"][0]["name"]), (&"test".into(), &true.into(), &false.into(), &"sleeper".into()), "{status}");
    assert!(status["started"].is_u64(), "{status}");
    assert_eq!(w.agents(&["stop", "sleeper"]).await, "ended: stopped; workspace removed");
    assert!(!w.has(session));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_commands() {
    let w = World::new("commands", "");
    let o = w.cmd(env!("CARGO_BIN_EXE_keeper"), &["ls"]).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("no keeper is running"), "{o:?}");

    let k = w.keeper().await;
    let first = up(&k, "agents").await;
    let table = w.ask(&["ls"]).await;
    let row: Vec<&str> = table.lines().nth(1).unwrap().split_whitespace().collect();
    assert_eq!((row[0], row[1], row[3]), ("agents", "up", "0"), "{table}");

    assert_eq!(w.ask(&["restart", "agents"]).await, "agents is up");
    let ls: Value = serde_json::from_str(&w.ask(&["ls", "--json"]).await).unwrap();
    assert_eq!((&ls[0]["state"], &ls[0]["restarts"]), (&"up".into(), &1.into()));
    assert_ne!(ls[0]["root"], first.root.as_str());
    until_names(&k, &ALL).await;

    // the first root's life and the second's, and what the keeper did between
    // until a counted call has come more than once: a busy machine may take a while to tick twice,
    // and a call that came once is listed, not counted
    for _ in 0..40 {
        let events: Value = serde_json::from_str(&w.ask(&["events", "agents", "--json"]).await).unwrap();
        if events.as_array().unwrap().iter().any(|e| e["times"].as_u64() > Some(1)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let events = w.ask(&["events", "agents"]).await;
    for what in ["ntwk:agents/app.setup-runner(", "theater:simple/runtime.spawn(", "ended: stopped", "keeper    asked to restart it", "keeper    up", "ntwk:agents/peers: calls from the keeper's host, answered"] {
        assert!(events.contains(what), "{what}: {events}");
    }
    assert!(!events.contains("peers.tick"), "those are counted, not listed: {events}");
    let events: Value = serde_json::from_str(&w.ask(&["events", "agents", "--json"]).await).unwrap();
    assert!(events.as_array().unwrap().iter().any(|e| e["times"].as_u64() > Some(1)), "{events}");

    for args in [["restart", "nobody"], ["events", "nobody"]] {
        let o = w.cmd(env!("CARGO_BIN_EXE_keeper"), &args).await;
        assert_eq!(o.status.code(), Some(1));
        assert!(err(&o).contains("no app nobody on the list"), "{o:?}");
    }
    assert_eq!(w.cmd(env!("CARGO_BIN_EXE_keeper"), &["what"]).await.status.code(), Some(2));
}

/// A root stopped in the middle of a peer call may still answer it, and the keeper hears that among
/// the next root's events. The host's calls are seconds apart: here they're made one after another,
/// so that each restart comes during one
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_call_a_restart_cuts_into_isnt_listed() {
    let w = World::new("cut", "");
    let k = w.keeper().await;
    for n in 0..5 {
        let root = up(&k, "agents").await.root;
        let handle = k.actor().handle(TheaterId::parse(&root).unwrap()).await.unwrap();
        let (tell, mut ticked) = tokio::sync::watch::channel(0);
        let calls = tokio::spawn(async move {
            while ntwk_host::call(&handle, "ntwk:agents/peers.tick", vec![]).await.is_ok() {
                tell.send_modify(|n| *n += 1);
            }
        });
        tokio::time::timeout(Duration::from_secs(30), ticked.wait_for(|n| *n >= 10)).await.expect("it ticks").unwrap();
        k.actor().restart("agents").await.unwrap();
        tokio::time::timeout(Duration::from_secs(30), calls).await.expect("its root is gone").unwrap();
        // once the old root's end is there, so is all that came before it
        let mut events = Vec::new();
        for _ in 0..200 {
            events = k.actor().events("agents").await.unwrap();
            if events.iter().any(|e| e.actor == root && e.what.starts_with("ended:")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(events.iter().any(|e| e.actor == root && e.what.starts_with("ended:")), "restart {n}: {events:#?}");
        assert!(!events.iter().any(|e| e.what.contains("peers.tick")), "restart {n}: counted, not listed: {events:#?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn too_many_quick_deaths_and_it_stops_until_asked() {
    let w = World::new("loop", QUICKLY);
    let k = w.keeper().await;
    let mut root = String::new();
    for n in 0..3 {
        let a = until(&k, "agents", "up again", |a| a.state == "up" && a.root != root).await;
        assert_eq!(a.restarts, n);
        root = a.root;
        kill(&k, &root).await;
    }
    until(&k, "agents", "given up on", |a| a.state == "given-up").await;
    until_names(&k, &["keeper"]).await;
    w.until_listed(0).await;
    // longer than any wait there'd be
    tokio::time::sleep(Duration::from_secs(1)).await;
    let table = w.ask(&["ls"]).await;
    assert!(table.contains("given up") && table.contains("killed"), "{table}");
    let events = w.ask(&["events", "agents"]).await;
    assert!(events.contains("3 quick deaths in a row, so not starting it again: keeper restart agents"), "{events}");

    w.ask(&["restart", "agents"]).await;
    // asked again, it has its tries again
    kill(&k, &up(&k, "agents").await.root).await;
    let a = until(&k, "agents", "back", |a| a.state == "up" && a.restarts == 4).await;
    assert!(!a.root.is_empty());
    until_names(&k, &ALL).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_app_that_doesnt_start_doesnt_keep_another_down() {
    let broken = format!(
        "[app.broken]\npackage = \"{}/agents-app.wasm\"\nhome = \"broken\"\nsetup = {{ call = \"ntwk:agents/app.no-such\" }}\nhandler = [{}]\n{QUICKLY}",
        env("NTWK_AGENTS_APP"),
        ["self", "rpc", "runtime", "lifecycle", "filesystem"].map(|h| format!("{{ type = \"{h}\" }}")).join(", ")
    );
    let w = World::new("broken", &broken);
    let k = w.keeper().await;
    let b = until(&k, "broken", "given up on", |a| a.state == "given-up").await;
    assert_eq!(b.restarts, 2);
    assert!(b.why.contains("didn't start: its setup:"), "{b:?}");
    let o = w.cmd(env!("CARGO_BIN_EXE_keeper"), &["restart", "broken"]).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("its setup:"), "{o:?}");
    assert_eq!(up(&k, "agents").await.restarts, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_root_that_gives_up_on_its_core_is_started_afresh() {
    let w = World::new("core", "[restarts]\nfirst_wait_seconds = 0.1");
    let k = w.keeper().await;
    let first = up(&k, "agents").await;
    let root = k.actor().handle(TheaterId::parse(&first.root).unwrap()).await.unwrap();
    // the root answers once it's done starting them
    let core = || async {
        match ntwk_host::call(&root, "ntwk:agents/app.core", vec![]).await {
            Ok(ntwk_host::theater::pack_bridge::Value::String(id)) => id,
            _ => String::new(),
        }
    };
    let mut was = String::new();
    for n in 0..6 {
        // the root restarts it, five times
        let mut now = core().await;
        for _ in 0..200 {
            if !now.is_empty() && now != was {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            now = core().await;
        }
        assert!(!now.is_empty() && now != was, "core {n}");
        kill(&k, &now).await;
        was = now;
    }
    let second = until(&k, "agents", "back", |a| a.state == "up" && a.root != first.root).await;
    assert_eq!(second.restarts, 1);
    assert!(second.why.contains("panicked") && second.why.contains("not again"), "{second:?}");
    until_names(&k, &ALL).await;
    // the root was told of each core's end, in bytes: those are counted, not shown
    let events = k.actor().events("agents").await.unwrap();
    let told: Vec<_> = events.iter().filter(|e| e.what.contains("handle-actor-event(")).collect();
    assert!(!told.is_empty() && told.iter().all(|e| e.what.contains(" bytes>")), "{events:#?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_keeper_and_one_runner_to_a_home() {
    let w = World::new("lock", "");
    // a runner started by hand has it
    std::fs::create_dir(w.at("agents")).unwrap();
    let held = std::fs::File::create(w.at("agents/lock")).unwrap();
    held.try_lock().unwrap();
    let k = w.keeper().await;
    let a = until(&k, "agents", "waiting", |a| a.state == "waiting" && !a.why.is_empty()).await;
    assert!(a.why.contains("in use by another process"), "{a:?}");
    let o = w.cmd(env!("CARGO_BIN_EXE_keeper"), &["restart", "agents"]).await;
    assert!(err(&o).contains("in use"), "{o:?}");
    assert!(w.listed().is_empty());

    let e = w.try_keeper().await.err().expect("one's running");
    assert!(e.contains("a keeper is running already"), "{e}");

    // and when that stops, it's the keeper's
    drop(held);
    up(&k, "agents").await;
    let mine = std::fs::File::options().write(true).open(w.at("agents/lock")).unwrap();
    assert!(mine.try_lock().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_binary_stops_cleanly_and_a_killed_one_leaves_no_stale_peer() {
    let w = World::new("binary", "");
    let list = w.at("keep.toml");
    let run = || Kill(w.command(env!("CARGO_BIN_EXE_keeper"), &["run", "--list", list.to_str().unwrap()]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());

    let mut one = run();
    w.until_listed(1).await;
    let at = w.listed();
    assert!(w.ask(&["ls"]).await.contains("up"));
    one.0.kill().unwrap();
    one.0.wait().unwrap();
    assert_eq!(w.listed(), at, "it had no time to take it off the list");

    let mut two = run();
    for _ in 0..200 {
        if w.cmd(env!("CARGO_BIN_EXE_keeper"), &["ls"]).await.status.success() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let runners: Value = serde_json::from_str(&w.agents(&["runners", "--json"]).await).unwrap();
    assert_eq!(runners.as_array().map(|r| r.len()), Some(1));
    assert_eq!(w.listed(), at, "the same address");

    assert!(Command::new("kill").arg(two.0.id().to_string()).status().unwrap().success());
    assert!(two.0.wait().unwrap().success());
    assert!(w.listed().is_empty() && !w.at("keeper/sock").exists());
}

/// The example's grant covers what ntwk's node asks for: an app can't spawn it with less
#[test]
fn the_example_grants_what_a_node_needs() {
    let keys = |blocks: &toml::Value| -> Vec<String> {
        let block = blocks.as_array().unwrap().iter().find(|h| h["type"].as_str() == Some("keys")).expect("a keys block");
        block["keys"].as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_string()).collect()
    };
    let node: toml::Value = toml::from_str(ntwk_host::NODE_MANIFEST).unwrap();
    let example: toml::Value = toml::from_str(include_str!("../examples/keep.toml")).unwrap();
    let granted = keys(&example["app"]["agents"]["handler"]);
    for asked in keys(&node["handler"]) {
        assert!(granted.contains(&asked), "{asked}: {granted:?}");
    }
}

/// ntwk's node, of the revision this is built with, as an app of its own: it makes its key through
/// the keeper's grant, and has the same one when it's started again
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_has_the_same_key_when_its_started_again() {
    let w = World::new("node", "");
    let list = format!(
        r#"
        [app.node]
        package = "{}/ntwk-node.wasm"
        home = "node"
        handler = [
            {{ type = "self" }},
            {{ type = "message-server" }},
            {{ type = "filesystem", path = "{{home}}" }},
            {{ type = "keys", keys = ["ntwk-node-*"] }},
        ]
        {QUICKLY}"#,
        env("NTWK_WASMS")
    );
    std::fs::write(w.at("keep.toml"), list).unwrap();
    let k = w.keeper().await;
    let key = |root: String| {
        let actor = k.actor().clone();
        async move {
            let node = actor.handle(TheaterId::parse(&root).unwrap()).await.unwrap();
            format!("{:?}", ntwk_host::call(&node, "ntwk:core/ntwk-node.key", vec![]).await.expect("it has a key"))
        }
    };
    let first = up(&k, "node").await;
    let was = key(first.root.clone()).await;
    assert!(was.contains("ntwk-node-") && was.contains("ed25519:"), "{was}");

    kill(&k, &first.root).await;
    let second = until(&k, "node", "back", |a| a.state == "up" && a.root != first.root).await;
    assert_eq!(key(second.root).await, was);
}

/// Two apps, each with a `root.wasm` and a `node.wasm` of its own beside it, in different bytes. The
/// keeper actor is both roots: it spawns whatever manifest it's told to, and says why it couldn't
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_apps_spawns_are_its_own() {
    let w = World::new("own", "");
    let keeper = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/actor/target/wasm32-unknown-unknown/release/keeper_actor.wasm")).unwrap();
    let node = std::fs::read(format!("{}/ntwk-node.wasm", env("NTWK_WASMS"))).unwrap();
    // the same actor in other bytes: a custom section, "x", on the end
    let other = [&keeper[..], &[0, 2, 1, b'x']].concat();
    for (at, wasm) in [("one/root", &keeper), ("one/node", &keeper), ("one/ones", &keeper), ("two/root", &other), ("two/node", &node)] {
        let at = w.at(&format!("{at}.wasm"));
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, wasm).unwrap();
    }
    let app = |name: &str, spawns: &str| {
        format!(
            r#"
            [app.{name}]
            package = "{name}/root.wasm"
            spawns = [{spawns}]
            home = "homes/{name}"
            handler = [
                {{ type = "self" }}, {{ type = "rpc" }}, {{ type = "runtime" }}, {{ type = "lifecycle" }}, {{ type = "timer" }},
                {{ type = "message-server" }}, {{ type = "filesystem", path = "{{home}}" }}, {{ type = "keys", keys = ["ntwk-node-*"] }},
            ]
            [app.{name}.permission_policy.runtime]
            type = "restrict"
            config = {{ inspect = true, mutate = true, children = true, built_in_only = true }}
            "#
        )
    };
    std::fs::write(w.at("keep.toml"), format!("{}{}", app("one", r#""node", "ones""#), app("two", r#""node""#))).unwrap();
    let k = w.keeper().await;
    let (one, two) = (up(&k, "one").await.root, up(&k, "two").await.root);

    // each has its own node
    let ones = spawn(&k, &one, "node", "").await.unwrap();
    let twos = spawn(&k, &two, "node", "").await.unwrap();
    assert!(answers(&k, &ones, "keeper:keeper/apps.ls").await && !answers(&k, &ones, "ntwk:core/ntwk-node.key").await);
    assert!(answers(&k, &twos, "ntwk:core/ntwk-node.key").await && !answers(&k, &twos, "keeper:keeper/apps.ls").await);

    // what's only one's, one may spawn, and so may what one spawned; two may not, whatever it says
    spawn(&k, &one, "ones", "").await.unwrap();
    spawn(&k, &ones, "ones", "").await.unwrap();
    for (from, package, more) in [(&two, "ones", ""), (&two, "ones", "app = \"one\""), (&two, "one", ""), (&ones, "two", ""), (&one, "one", "")] {
        let e = spawn(&k, from, package, more).await.unwrap_err();
        assert!(e.contains(&format!("{package:?} isn't one")), "{package} {more}: {e}");
    }
}

/// Have a keeper actor spawn a package: the new actor's id, or why not. `more` goes in the runtime
/// block it gives it
async fn spawn(k: &Keeper, from: &str, package: &str, more: &str) -> Result<String, String> {
    use ntwk_host::theater::pack_bridge::{Value, ValueType};
    let rec = |name: &str, fields: Vec<(&str, Value)>| Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() };
    let s = |x: &str| Value::String(x.to_string());
    let list = |of: ValueType, items| Value::List { elem_type: of, items };
    let manifest = format!(
        r#"
        name = "child"
        version = "0.1.0"
        package = "{package}"
        [[handler]]
        type = "runtime"
        {more}
        [[handler]]
        type = "keys"
        keys = ["ntwk-node-*"]
        [permission_policy.runtime]
        type = "restrict"
        config = {{ inspect = true, mutate = true, children = true, built_in_only = true }}
        "#
    );
    let app = rec("app", vec![("name", s("child")), ("manifest", s(&manifest)), ("setup", s("")), ("args", list(ValueType::String, vec![])), ("peers", s(""))]);
    let limits = rec("limits", vec![("quick-ms", Value::U64(0)), ("give-up-after", Value::U32(1)), ("first-wait-ms", Value::U64(0)), ("most-wait-ms", Value::U64(0))]);
    let handle = k.actor().handle(TheaterId::parse(from).unwrap()).await.unwrap();
    ntwk_host::call(&handle, "keeper:keeper/apps.setup", vec![list(ValueType::Record("app".to_string()), vec![app]), limits]).await.unwrap();
    ntwk_host::call(&handle, "keeper:keeper/apps.start", vec![s("child")]).await.unwrap();
    let Value::List { items, .. } = ntwk_host::call(&handle, "keeper:keeper/apps.ls", vec![]).await.unwrap() else { panic!("not a list") };
    let text = |name: &str| match &items[0] {
        Value::Record { fields, .. } => match fields.iter().find(|(n, _)| n == name) {
            Some((_, Value::String(x))) => x.clone(),
            other => panic!("{name}: {other:?}"),
        },
        other => panic!("{other:?}"),
    };
    if text("state") == "up" {
        Ok(text("root"))
    } else {
        Err(text("why"))
    }
}

/// Whether an actor has this export
async fn answers(k: &Keeper, id: &str, f: &str) -> bool {
    let handle = k.actor().handle(TheaterId::parse(id).unwrap()).await.unwrap();
    match ntwk_host::call(&handle, f, vec![]).await {
        Ok(_) => true,
        // the keeper actor's own answer, before its setup
        Err(e) => e == "not set up",
    }
}
