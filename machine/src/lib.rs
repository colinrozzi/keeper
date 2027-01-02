//! A machine's keeper, from its host: one Theater runtime with keeper (actor/) in it.
//!
//! [`Keeper::run`] starts the runtime and spawns keeper with its [`Bootstrap`] as initial state. That's
//! all the host does: following the machine's ntwk, and running what it says to, is the actor's. When
//! the actor ends, so should this process ([`Keeper::ended`]), for the machine to start it again.
//!
//! Under its folder: `keys/`, the machine's keys, which no actor can be granted a file of; and `data/`,
//! keeper's own filesystem grant, with `node/`, `packages/` (by their hash), `files/` (its
//! actors') and `machine` (the line `keeper-machine key` prints).

pub mod cli;
mod show;

use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use keeper_machine_events::Bootstrap;
use ntwk_host::theater;
use serde::Serialize;
use theater::config::actor_manifest::{FileSystemHandlerConfig, HandlerConfig, HttpClientHandlerConfig, ManifestConfig};
use theater::config::inheritance::{HandlerInheritance, HandlerPermissionPolicy};
use theater::config::permissions::RuntimePermissions;
use theater::handler::HandlerRegistry;
use theater::id::TheaterId;
use theater::messages::TheaterCommand;
use theater::pack_bridge::Value;
use theater::utils::ResourceCache;
use theater_handler_filesystem::FileSystemHandler;
use theater_handler_http_client::HttpClientHandler;
use theater_handler_keys::{KeysHandler, KeysHandlerConfig};
use theater_handler_lifecycle::LifecycleHandler;
use theater_handler_message_server::{MessageRouter, MessageServerHandler};
use theater_handler_random::{RandomHandler, RandomHandlerConfig};
use theater_handler_rpc::RpcHandler;
use theater_handler_runtime::{RuntimeHandler, RuntimeHostConfig};
use theater_handler_self::{SelfHandler, SelfHostConfig};
use theater_handler_tcp::{TcpHandler, TcpHandlerConfig};
use theater_handler_timer::{TimerHandler, TimerHandlerConfig};
use tokio::sync::{mpsc, oneshot};

/// keeper, composed of actor/ and ntwk-client, by build.sh
const KEEPER_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/build/keeper.wasm"));
/// What keeper fetches packages with, built from fetcher/
const FETCHER_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/build/keeper-fetcher.wasm"));

/// How often to look whether keeper is still there
const LOOK: Duration = Duration::from_millis(500);

pub struct Options {
    /// its folder. One keeper's at a time
    pub home: PathBuf,
    /// whose commands count, `ed25519:<hex>`
    pub owner: String,
    /// the machine's name: with the owner's key, what its ntwk is
    pub name: String,
    /// where its node listens: on loopback, as what syncs with it comes through a tunnel
    pub listen: String,
    /// where packages may come from
    pub hosts: Vec<String>,
}

/// Lock a folder. None: another process has it. The lock goes with the file, however the process ends
fn lock(home: &Path) -> Result<Option<File>, String> {
    std::fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let path = home.join("lock");
    let file = File::options().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// The line that says which machine this is, which keeper writes as it starts
pub fn machine_line(home: &Path) -> Result<String, String> {
    let path = home.join("data/machine");
    std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}: keeper writes it when it first runs", path.display()))
}

/// keeper, running. Dropping it shuts its runtime down
pub struct Keeper {
    commands: mpsc::UnboundedSender<TheaterCommand>,
    id: TheaterId,
    _lock: File,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        let _ = self.commands.send(TheaterCommand::ShutdownRuntime);
    }
}

#[derive(Serialize)]
struct Keys {
    keys: Vec<String>,
}

impl Keeper {
    pub async fn run(opts: Options) -> Result<Keeper, String> {
        let is_loopback = opts.listen.parse::<std::net::SocketAddr>().is_ok_and(|a| a.ip() == std::net::Ipv4Addr::LOCALHOST);
        if !is_loopback {
            return Err(format!("{} isn't 127.0.0.1:<port>: keeper listens on loopback only", opts.listen));
        }
        let lock = lock(&opts.home)?.ok_or_else(|| format!("a keeper is running already, in {}", opts.home.display()))?;
        let home = opts.home.canonicalize().map_err(|e| format!("{}: {e}", opts.home.display()))?;
        let (keys, data) = (home.join("keys"), home.join("data"));
        for (dir, mode) in [(&home, 0o700), (&keys, 0o700), (&data, 0o700)] {
            std::fs::create_dir_all(dir).and_then(|_| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode))).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let folder = data.to_str().ok_or_else(|| format!("{}: a path that isn't text", data.display()))?.to_string();
        if folder.chars().any(|c| c.is_control()) {
            return Err(format!("{folder:?}: a path of one line, please"));
        }
        let boot = Bootstrap { owner: opts.owner, name: opts.name, listen: opts.listen, folder, hosts: opts.hosts };
        // what's wrong in it is said here, before anything runs
        Bootstrap::read(&boot.write())?;

        let (tx, rx) = mpsc::unbounded_channel();
        // keeper has all of these, and each start's actor what the start grants of self, timer, random,
        // tcp and filesystem. The events crate's HANDLERS lists them all: one that's not there is
        // not denied to an actor
        let may = RuntimePermissions { inspect: true, mutate: true, children: true, built_in_only: false };
        let mut registry = HandlerRegistry::new();
        registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None).with_show_logs(true));
        registry.register(TimerHandler::new(TimerHandlerConfig::default()));
        registry.register(RandomHandler::new(RandomHandlerConfig::default()));
        registry.register(TcpHandler::new(TcpHandlerConfig { allowed_listen: Some(vec!["127.0.0.1".to_string()]), allowed_connect: Some(Vec::new()), ..Default::default() }));
        registry.register(FileSystemHandler::new(FileSystemHandlerConfig { path: Some(data), new_dir: None, allowed_commands: None }, None));
        registry.register(RpcHandler::new(tx.clone()));
        registry.register(KeysHandler::new(KeysHandlerConfig { dir: Some(keys) }));
        registry.register(LifecycleHandler::new(tx.clone()));
        registry.register(MessageServerHandler::new(None, MessageRouter::new()));
        registry.register(HttpClientHandler::new(HttpClientHandlerConfig { allowed_hosts: boot.hosts.clone() }));
        registry.register(
            RuntimeHandler::new(RuntimeHostConfig {}, Some(may.clone()))
                .with_built_in("ntwk-node", Arc::new(ntwk_host::NODE_WASM.to_vec()))
                .with_built_in("ntwk-syncer", Arc::new(ntwk_syncer::SYNCER_WASM.to_vec()))
                .with_built_in("keeper-fetcher", Arc::new(FETCHER_WASM.to_vec())),
        );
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
            version: env!("CARGO_PKG_VERSION").to_string(),
            package: "keeper".to_string(),
            description: None,
            long_description: None,
            initial_state: None,
            static_package: false,
            permission_policy: HandlerPermissionPolicy { runtime: HandlerInheritance::Restrict(may), ..Default::default() },
            // the other handlers are as registered above; keys come only from a block
            handlers: vec![HandlerConfig::new("keys", Keys { keys: vec!["ntwk-node-*".to_string(), "ntwk-me".to_string()] })],
        };
        let (s_tx, s_rx) = oneshot::channel();
        tx.send(TheaterCommand::SpawnActor {
            actor_id: None,
            wasm_bytes: KEEPER_WASM.to_vec(),
            name: Some("keeper".to_string()),
            manifest: Some(manifest),
            init_state: Value::String(boot.write()),
            wait: true,
            response_tx: s_tx,
            subscription_tx: None,
            parent_id: None,
        })
        .map_err(|e| e.to_string())?;
        let id = s_rx.await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:?}"))?;
        Ok(Keeper { commands: tx, id, _lock: lock })
    }

    /// Wait until keeper is gone: it ended, or its node or syncer did, which takes it along
    pub async fn ended(&self) {
        while self.actors().await.is_ok_and(|all| all.iter().any(|(id, _)| *id == self.id)) {
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Every actor in the runtime: its id and name
    pub async fn actors(&self) -> Result<Vec<(TheaterId, String)>, String> {
        let (tx, rx) = oneshot::channel();
        self.commands.send(TheaterCommand::GetActors { response_tx: tx }).map_err(|e| e.to_string())?;
        let all = rx.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        Ok(all.into_iter().map(|(id, name, _)| (id, name)).collect())
    }

    /// Kill an actor, behind keeper's back (a test's way to see it come back)
    pub async fn kill(&self, id: TheaterId) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.commands.send(TheaterCommand::TerminateActor { actor_id: id, response_tx: tx }).map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
    }
}
