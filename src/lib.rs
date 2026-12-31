//! keeper, from a host: one Theater runtime with the keeper actor (actor/) in it, which keeps the
//! apps on a list up.
//!
//! [`Keeper::run`] reads the list (list.rs), starts the runtime and the actor, and does what takes
//! this side of it: it locks each app's home, which the app's own host does when there is one; lists
//! where each app syncs in the peers folder, for as long as its root is up; and answers the one-shot
//! commands on a socket (socket.rs).

pub mod list;
pub mod socket;

use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use list::{App, List};
use ntwk_host::theater;
use serde::{Deserialize, Serialize};
use theater::actor::ActorHandle;
use theater::config::actor_manifest::{FileSystemHandlerConfig, HandlerConfig, HttpClientHandlerConfig, ManifestConfig};
use theater::config::inheritance::{HandlerInheritance, HandlerPermissionPolicy};
use theater::config::permissions::RuntimePermissions;
use theater::handler::HandlerRegistry;
use theater::id::TheaterId;
use theater::messages::{default_init_state, TheaterCommand};
use theater::pack_bridge::{Value, ValueType};
use theater::utils::ResourceCache;
use theater_handler_filesystem::FileSystemHandler;
use theater_handler_http_client::HttpClientHandler;
use theater_handler_keys::{KeysHandler, KeysHandlerConfig};
use theater_handler_lifecycle::LifecycleHandler;
use theater_handler_message_server::{MessageRouter, MessageServerHandler};
use theater_handler_process::ProcessHandler;
use theater_handler_random::{RandomHandler, RandomHandlerConfig};
use theater_handler_rpc::RpcHandler;
use theater_handler_runtime::{RuntimeHandler, RuntimeHostConfig};
use theater_handler_self::{SelfHandler, SelfHostConfig};
use theater_handler_tcp::{TcpHandler, TcpHandlerConfig};
use theater_handler_timer::{TimerHandler, TimerHandlerConfig};
use tokio::sync::{mpsc, oneshot, watch};

/// The keeper actor, built from actor/
const KEEPER_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/actor/target/wasm32-unknown-unknown/release/keeper_actor.wasm"));

/// What the keeper may do in its runtime: see every actor, stop any, and spawn only the packages on
/// the list. An app's own grant is narrowed from this, so none can drop `built_in_only`
const TREE: RuntimePermissions = RuntimePermissions { inspect: true, mutate: true, children: true, built_in_only: true };

/// How often to look for a new root to follow
const FOLLOW: Duration = Duration::from_millis(500);
/// How often to try a home that's in use
const RETRY: Duration = Duration::from_secs(2);

/// `$HOME`
pub fn your_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// What to run
pub struct Options {
    /// the keeper's folder: its lock, its socket, and where each app syncs. One keeper's at a time
    pub home: PathBuf,
    pub list: PathBuf,
    /// your keys ([`ntwk_host::default_keys`])
    pub keys: PathBuf,
    /// where apps find each other ([`ntwk_syncer::default_peers_dir`])
    pub peers: PathBuf,
}

/// An app, as `keeper ls` has it: actor/keeper.pact's status
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub name: String,
    /// up, down (it'll be started again), given-up (not until asked) or waiting (for its home)
    pub state: String,
    /// when it came to be so, ms since 1970
    pub since: u64,
    /// times it's been started again
    pub restarts: u32,
    /// its root actor, while up
    pub root: String,
    /// why it's not up; or while it's up, why it was last down
    pub why: String,
}

/// Something that happened to an app's root, or that the keeper did about it (`actor` is empty)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub at: u64,
    pub actor: String,
    pub what: String,
    pub times: u32,
}

/// Lock a folder: a keeper's, or an app's home (as ntwk-agents does). None: another process has it.
/// The lock goes with the file, however the process ends
fn lock(home: &Path) -> Result<Option<File>, String> {
    let path = home.join("lock");
    let file = File::options().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// Where an app syncs: where it did last time, if that's free, so that a keeper that was killed, and
/// left it listed among the peers, doesn't leave them an address with no one at it
fn address(home: &Path, app: &str) -> Result<String, String> {
    let file = home.join(format!("{app}.sync"));
    if let Ok(last) = std::fs::read_to_string(&file) {
        if std::net::TcpListener::bind(last.trim()).is_ok() {
            return Ok(last.trim().to_string());
        }
    }
    let new = ntwk_syncer::free_address()?;
    std::fs::write(&file, &new).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(new)
}

/// A task that ends with its owner
struct Task(tokio::task::JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The keeper, running. Dropping it takes its apps out of the peers folder, and shuts its runtime down
pub struct Keeper {
    actor: Actor,
    ended: watch::Receiver<bool>,
    // in this order: nothing's listed or answered once the runtime is going
    _tasks: Vec<Task>,
    _socket: socket::Socket,
    _lock: File,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        let _ = self.actor.commands.send(TheaterCommand::ShutdownRuntime);
    }
}

impl Keeper {
    pub async fn run(opts: Options) -> Result<Keeper, String> {
        std::fs::create_dir_all(&opts.home).map_err(|e| format!("{}: {e}", opts.home.display()))?;
        // whoever can reach the socket can restart your apps
        std::fs::set_permissions(&opts.home, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("{}: {e}", opts.home.display()))?;
        let lock = lock(&opts.home)?.ok_or_else(|| format!("a keeper is running already, in {}", opts.home.display()))?;
        let list = List::read(&opts.list, |app| address(&opts.home, app))?;
        let actor = Actor::start(&list, &opts.keys).await?;
        let socket = socket::Socket::open(&opts.home.join("sock"), actor.clone())?;
        let (tell, ended) = watch::channel(false);
        let mut tasks: Vec<Task> = list.apps.iter().map(|a| Task(tokio::spawn(hold(actor.clone(), a.clone())))).collect();
        tasks.push(Task(tokio::spawn(follow(actor.clone(), list.apps, opts.peers, tell))));
        Ok(Keeper { actor, ended, _tasks: tasks, _socket: socket, _lock: lock })
    }

    /// The keeper actor, to ask it things
    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// Wait until the keeper actor is gone, which leaves nothing to keep the apps up
    pub async fn ended(&self) {
        let _ = self.ended.clone().wait_for(|e| *e).await;
    }
}

/// Once an app's home is this process's, have the actor keep it up, and hold the home from then on
async fn hold(actor: Actor, app: App) {
    let mut said = String::new();
    let _home = loop {
        let why = match lock(&app.home) {
            Ok(Some(l)) => break l,
            Ok(None) => format!("{} is in use by another process", app.home.display()),
            Err(e) => e,
        };
        if why != said {
            let _ = actor.call("wait", vec![s(&app.name), s(&why)]).await;
            said = why;
        }
        tokio::time::sleep(RETRY).await;
    };
    if let Err(e) = actor.call("start", vec![s(&app.name)]).await {
        eprintln!("keeper: {}: {e}", app.name);
    }
    std::future::pending::<()>().await
}

/// List each app among its peers and keep it connected, for as long as its root is up: a new root is
/// a new actor to tell of them
async fn follow(actor: Actor, apps: Vec<App>, peers: PathBuf, ended: watch::Sender<bool>) {
    let mut following: HashMap<String, (String, ntwk_syncer::Discovery)> = HashMap::new();
    loop {
        let Ok(all) = actor.ls().await else {
            let _ = ended.send(true);
            return;
        };
        for app in &apps {
            let Some(p) = &app.peers else { continue };
            let root = all.iter().find(|a| a.name == app.name && a.state == "up").map(|a| a.root.as_str()).unwrap_or_default();
            if following.get(&app.name).is_some_and(|(at, _)| at == root) {
                continue;
            }
            // before listing it again: this takes it off the list
            following.remove(&app.name);
            let handle = match TheaterId::parse(root) {
                Ok(id) => actor.handle(id).await,
                Err(_) => continue,
            };
            match handle.and_then(|h| ntwk_syncer::discover(h, &p.interface, app.sync.clone(), Some(peers.join(&p.folder)))) {
                Ok(d) => {
                    following.insert(app.name.clone(), (root.to_string(), d));
                }
                Err(e) => eprintln!("keeper: {}: {e}", app.name),
            }
        }
        tokio::time::sleep(FOLLOW).await;
    }
}

/// The keeper actor, and the runtime it's in
#[derive(Clone)]
pub struct Actor {
    commands: mpsc::UnboundedSender<TheaterCommand>,
    handle: ActorHandle,
}

#[derive(Serialize)]
struct Keys {
    keys: Vec<String>,
}

impl Actor {
    /// Start a runtime with what the list's apps need in it, and the actor, told of them
    async fn start(list: &List, keys: &Path) -> Result<Actor, String> {
        std::fs::create_dir_all(keys).map_err(|e| format!("{}: {e}", keys.display()))?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut registry = HandlerRegistry::new();
        registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None).with_show_logs(true));
        registry.register(RpcHandler::new(tx.clone()));
        registry.register(MessageServerHandler::new(None, MessageRouter::new()));
        registry.register(RandomHandler::new(RandomHandlerConfig::default()));
        registry.register(LifecycleHandler::new(tx.clone()));
        registry.register(TimerHandler::new(TimerHandlerConfig::default()));
        registry.register(FileSystemHandler::new(FileSystemHandlerConfig { path: list.all.files.clone(), new_dir: None, allowed_commands: None }, None));
        registry.register(KeysHandler::new(KeysHandlerConfig { dir: Some(keys.to_path_buf()) }));
        // with no app that has one of these, nowhere and nothing
        registry.register(TcpHandler::new(list.all.tcp.clone().unwrap_or(TcpHandlerConfig { allowed_listen: Some(Vec::new()), allowed_connect: Some(Vec::new()), ..Default::default() })));
        registry.register(ProcessHandler::new(list.all.process.clone().unwrap_or(theater_handler_process::ProcessHandlerConfig { allowed_programs: Some(Vec::new()), inherit_env: false, ..Default::default() })));
        registry.register(HttpClientHandler::new(HttpClientHandlerConfig { allowed_hosts: list.all.http.iter().cloned().collect() }));
        let runtime = list.packages.iter().fold(RuntimeHandler::new(RuntimeHostConfig {}, Some(TREE)), |r, (name, wasm)| r.with_built_in(name, wasm.clone()));
        registry.register(runtime);
        let tx_rt = tx.clone();
        tokio::spawn(async move {
            match theater::theater_runtime::TheaterRuntime::new(tx_rt, rx, registry, Arc::new(ResourceCache::new()), theater_native::TokioSpawn).await {
                Ok(mut rt) => {
                    let _ = rt.run().await;
                }
                Err(e) => eprintln!("keeper: the runtime didn't start: {e}"),
            }
        });

        let manifest = ManifestConfig {
            name: "keeper".to_string(),
            version: "0.1.0".to_string(),
            package: "keeper".to_string(),
            description: None,
            long_description: None,
            initial_state: None,
            static_package: false,
            permission_policy: HandlerPermissionPolicy { runtime: HandlerInheritance::Restrict(TREE), ..Default::default() },
            // the other handlers are as registered above; keys come only from a block
            handlers: vec![HandlerConfig::new("keys", Keys { keys: list.all.keys.iter().cloned().collect() })],
        };
        let (s_tx, s_rx) = oneshot::channel();
        tx.send(TheaterCommand::SpawnActor {
            wasm_bytes: KEEPER_WASM.to_vec(),
            name: Some("keeper".to_string()),
            manifest: Some(manifest),
            init_state: default_init_state(),
            response_tx: s_tx,
            subscription_tx: None,
            parent_id: None,
        })
        .map_err(|e| e.to_string())?;
        let id = s_rx.await.map_err(|e| e.to_string())?.map_err(|e| format!("the keeper actor: {e:?}"))?;
        let actor = Actor { handle: get_handle(&tx, id).await?, commands: tx };

        let mut apps = Vec::new();
        for a in &list.apps {
            let manifest = toml::to_string(&a.manifest).map_err(|e| format!("app {}: {e}", a.name))?;
            let args = Value::List { elem_type: ValueType::String, items: a.args.iter().map(|x| s(x)).collect() };
            let peers = a.peers.as_ref().map(|p| p.interface.as_str()).unwrap_or_default();
            apps.push(rec("app", vec![("name", s(&a.name)), ("manifest", s(&manifest)), ("setup", s(&a.setup)), ("args", args), ("peers", s(peers))]));
        }
        let r = &list.restarts;
        let ms = |seconds: f64| Value::U64((seconds * 1000.0) as u64);
        let limits = rec(
            "limits",
            vec![("quick-ms", ms(r.quick_seconds)), ("give-up-after", Value::U32(r.give_up_after)), ("first-wait-ms", ms(r.first_wait_seconds)), ("most-wait-ms", ms(r.most_wait_seconds))],
        );
        actor.call("setup", vec![Value::List { elem_type: ValueType::Record("app".to_string()), items: apps }, limits]).await?;
        Ok(actor)
    }

    async fn call(&self, f: &str, args: Vec<Value>) -> Result<Value, String> {
        ntwk_host::call(&self.handle, &format!("keeper:keeper/apps.{f}"), args).await
    }

    /// Each app on the list, and how it is
    pub async fn ls(&self) -> Result<Vec<Status>, String> {
        let v = self.call("ls", vec![]).await?;
        Ok(items(&v)
            .iter()
            .map(|a| Status { name: text(a, "name"), state: text(a, "state"), since: number(a, "since"), restarts: number(a, "restarts") as u32, root: text(a, "root"), why: text(a, "why") })
            .collect())
    }

    /// Stop an app if it's up, and start it; what it said if it didn't
    pub async fn restart(&self, app: &str) -> Result<(), String> {
        self.call("restart", vec![s(app)]).await.map(|_| ())
    }

    /// An app's root's recent chain, oldest first, and what the keeper did
    pub async fn events(&self, app: &str) -> Result<Vec<Event>, String> {
        let v = self.call("events", vec![s(app)]).await?;
        Ok(items(&v).iter().map(|e| Event { at: number(e, "at"), actor: text(e, "actor"), what: text(e, "what"), times: number(e, "times") as u32 }).collect())
    }

    /// An actor's handle, by id
    pub async fn handle(&self, id: TheaterId) -> Result<ActorHandle, String> {
        get_handle(&self.commands, id).await
    }

    /// Every actor in the runtime: its id and name
    pub async fn actors(&self) -> Result<Vec<(TheaterId, String)>, String> {
        let (tx, rx) = oneshot::channel();
        self.commands.send(TheaterCommand::GetActors { response_tx: tx }).map_err(|e| e.to_string())?;
        let all = rx.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        Ok(all.into_iter().map(|(id, name, _)| (id, name)).collect())
    }

    /// Kill an actor, behind the keeper's back (a test's way to see it come back)
    pub async fn kill(&self, id: TheaterId) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.commands.send(TheaterCommand::TerminateActor { actor_id: id, response_tx: tx }).map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
    }
}

async fn get_handle(commands: &mpsc::UnboundedSender<TheaterCommand>, id: TheaterId) -> Result<ActorHandle, String> {
    let (tx, rx) = oneshot::channel();
    commands.send(TheaterCommand::GetActorHandle { actor_id: id, response_tx: tx }).map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?.ok_or_else(|| format!("{id}: no such actor"))
}

fn s(x: &str) -> Value {
    Value::String(x.to_string())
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

fn items(v: &Value) -> &[Value] {
    match v {
        Value::List { items, .. } => items,
        _ => &[],
    }
}

fn text(v: &Value, name: &str) -> String {
    match field(v, name) {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn number(v: &Value, name: &str) -> u64 {
    match field(v, name) {
        Some(Value::U64(n)) => *n,
        Some(Value::U32(n)) => *n as u64,
        _ => 0,
    }
}
