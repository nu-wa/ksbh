use ::std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use pingora::server::ShutdownWatch;

use ksbh_core::{
    modules::wasm::ModuleRuntime,
    runtime::{RuntimeState, RuntimeUpdate},
};

use crate::runtime_health::{Component, ComponentState, RuntimeHealth};

const RESTART_DELAY: Duration = Duration::from_secs(5);

/// Tracks which Component each module file provides, so removing a file removes its type.
pub struct ModuleWatch {
    modules: Arc<ModuleRuntime>,
    state: Arc<RuntimeState>,
    loaded: Mutex<HashMap<PathBuf, String>>,
}

impl ModuleWatch {
    async fn load(&self, path: &Path) {
        if path.extension().and_then(|extension| extension.to_str()) != Some("wasm") {
            return;
        }

        // The HTTP to HTTPS redirect is built in now. A copy of the old module that an upgrade
        // left in the directory has nothing to offer and cannot load, so it is left alone.
        if path.file_name().and_then(|name| name.to_str()) == Some("http_to_https.wasm") {
            tracing::debug!(path = ?path, "ignoring the retired http-to-https module");
            return;
        }

        let compiled = match self.modules.load_module(path).await {
            Ok(compiled) => compiled,
            Err(error) => {
                tracing::error!(path = ?path, "module rejected, keeping the previous component: {error}");
                return;
            }
        };

        let mod_type = compiled.metadata.mod_type.clone();
        let previous = match self.loaded.lock() {
            Ok(mut loaded) => loaded.insert(path.to_path_buf(), mod_type.clone()),
            Err(_) => None,
        };

        if let Some(old_type) = previous.filter(|old_type| *old_type != mod_type) {
            self.release(old_type).await;
        }

        if let Err(error) = self
            .state
            .apply(vec![RuntimeUpdate::ReplaceComponent(Arc::new(compiled))])
            .await
        {
            tracing::error!(path = ?path, "failed to publish module: {error}");
        }
    }

    async fn unload(&self, path: &Path) {
        let removed = match self.loaded.lock() {
            Ok(mut loaded) => loaded.remove(path),
            Err(_) => None,
        };

        if let Some(mod_type) = removed {
            self.release(mod_type).await;
        }
    }

    /// Called when a file no longer provides `mod_type`. Another file that does takes over,
    /// otherwise the type is removed.
    async fn release(&self, mod_type: String) {
        let other = self.loaded.lock().ok().and_then(|loaded| {
            loaded
                .iter()
                .find(|(_, provided)| **provided == mod_type)
                .map(|(path, _)| path.clone())
        });

        let update = match other {
            None => RuntimeUpdate::RemoveComponent { mod_type },
            Some(path) => match self.modules.load_module(&path).await {
                Ok(compiled) => RuntimeUpdate::ReplaceComponent(Arc::new(compiled)),
                Err(error) => {
                    tracing::error!(path = ?path, "module rejected, keeping the previous component: {error}");
                    return;
                }
            },
        };
        if let Err(error) = self.state.apply(vec![update]).await {
            tracing::error!("failed to release a module type: {error}");
        }
    }
}

/// Loads every module in `directory`, then applies changes to it until shutdown.
async fn watch(
    directory: &Path,
    modules: &ModuleWatch,
    health: &RuntimeHealth,
    shutdown: &mut ShutdownWatch,
) -> Result<(), notify::Error> {
    for entry in walkdir::WalkDir::new(directory).into_iter().flatten() {
        if entry.file_type().is_file() {
            modules.load(entry.path()).await;
        }
    }
    health.set(Component::Modules, ComponentState::Ready);

    let (sender, mut events) = tokio::sync::mpsc::channel(2500);
    let mut watcher = <notify::RecommendedWatcher as notify::Watcher>::new(
        move |event| {
            if let Err(error) = sender.blocking_send(event) {
                tracing::debug!("module watcher event dropped: {error}");
            }
        },
        notify::Config::default(),
    )?;
    notify::Watcher::watch(&mut watcher, directory, notify::RecursiveMode::Recursive)?;

    loop {
        tokio::select! {
            Some(event) = events.recv() => match event {
                Ok(event) => {
                    for path in &event.paths {
                        match event.kind {
                            notify::EventKind::Create(_)
                            | notify::EventKind::Modify(notify::event::ModifyKind::Data(_)) => {
                                modules.load(path).await;
                            }
                            notify::EventKind::Remove(_) => modules.unload(path).await,
                            _ => {}
                        }
                    }
                }
                Err(error) => tracing::error!("module watcher error: {error}"),
            },
            _ = shutdown.changed() => return Ok(()),
        }
    }
}

/// Watches the modules directory until shutdown, restarting the watcher after failures.
pub async fn run(
    directory: PathBuf,
    modules: Arc<ModuleRuntime>,
    state: Arc<RuntimeState>,
    health: Arc<RuntimeHealth>,
    mut shutdown: ShutdownWatch,
) {
    let modules = ModuleWatch {
        modules,
        state,
        loaded: Mutex::new(HashMap::new()),
    };

    loop {
        match watch(&directory, &modules, &health, &mut shutdown).await {
            Ok(()) => return,
            Err(error) => tracing::error!("module watcher stopped: {error}; restarting"),
        }

        tokio::select! {
            _ = shutdown.changed() => return,
            _ = tokio::time::sleep(RESTART_DELAY) => {}
        }
    }
}
