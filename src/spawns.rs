//! What each app may spawn: its own packages, by its own names.
//!
//! Theater makes a child's handlers from its spawner's. So the keeper has a runtime handler that
//! serves the apps' roots, each by its app's name; each root is given another in its place, with its
//! app's packages and no others; and all the app's actors, however far down, get theirs from that.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ntwk_host::theater;
use serde::{Deserialize, Serialize};
use theater::actor::ActorHandle;
use theater::config::actor_manifest::HandlerConfig;
use theater::config::permissions::{HandlerPermission, RuntimePermissions};
use theater::handler::{Handler, HandlerContext, HandlerEventReceiver, SharedActorInstance};
use theater::pack_bridge::{HostImports, InterfaceImpl, TypeHash};
use theater::shutdown::ShutdownReceiver;
use theater_handler_runtime::{RuntimeHandler, RuntimeHostConfig};

use crate::list::App;

/// A root's runtime block, as the list makes it: whose packages it may spawn
#[derive(Serialize, Deserialize)]
pub struct Of {
    pub app: String,
}

/// The keeper's runtime handler
pub struct Spawns {
    /// with the roots, by app
    keeper: Box<dyn Handler>,
    /// each app's, with its packages
    apps: Arc<BTreeMap<String, RuntimeHandler>>,
}

impl Spawns {
    pub fn new(apps: &[App], permissions: RuntimePermissions) -> Spawns {
        let none = || RuntimeHandler::new(RuntimeHostConfig {}, Some(permissions.clone()));
        Spawns {
            keeper: Box::new(apps.iter().fold(none(), |r, a| r.with_built_in(&a.name, a.root.clone()))),
            apps: Arc::new(apps.iter().map(|a| (a.name.clone(), a.packages.iter().fold(none(), |r, (name, wasm)| r.with_built_in(name, wasm.clone())))).collect()),
        }
    }

    fn of(&self, config: &HandlerConfig) -> Result<&RuntimeHandler, String> {
        let of: Of = config.parse().map_err(|e| e.to_string())?;
        self.apps.get(&of.app).ok_or_else(|| format!("no app {} on the list", of.app))
    }
}

impl Handler for Spawns {
    /// With no block, the keeper's own (Theater copies its handlers so). A root always has one: the
    /// list gives it its app's, or denies it the handler
    fn create_instance(&self, config: Option<&HandlerConfig>) -> Box<dyn Handler> {
        match config.map(|c| self.of(c)) {
            Some(Ok(app)) => app.create_instance(None),
            // refused already, by check_child_config: nothing to spawn
            Some(Err(_)) => Box::new(RuntimeHandler::new(RuntimeHostConfig {}, None)),
            None => Box::new(Spawns { keeper: self.keeper.create_instance(None), apps: self.apps.clone() }),
        }
    }

    fn check_child_config(&self, config: &HandlerConfig) -> Result<(), String> {
        self.of(config).map(|_| ())
    }

    // the rest is the runtime handler's

    fn set_permissions(&mut self, permissions: Option<&HandlerPermission>) {
        self.keeper.set_permissions(permissions)
    }

    fn setup(&mut self, handle: ActorHandle, instance: SharedActorInstance, shutdown: ShutdownReceiver, events: HandlerEventReceiver) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
        self.keeper.setup(handle, instance, shutdown, events)
    }

    fn register_host_functions(&mut self, imports: &mut HostImports, ctx: &mut HandlerContext) -> anyhow::Result<()> {
        self.keeper.register_host_functions(imports, ctx)
    }

    fn name(&self) -> &str {
        self.keeper.name()
    }

    fn imports(&self) -> Option<Vec<String>> {
        self.keeper.imports()
    }

    fn exports(&self) -> Option<Vec<String>> {
        self.keeper.exports()
    }

    fn interface_hashes(&self) -> Vec<(String, TypeHash)> {
        self.keeper.interface_hashes()
    }

    fn interfaces(&self) -> Vec<InterfaceImpl> {
        self.keeper.interfaces()
    }
}
