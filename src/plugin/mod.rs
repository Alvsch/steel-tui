use std::{path::PathBuf, sync::Arc};

use steel_host::{Plugin, WasmHost, discover_plugins};

pub fn init_plugin(path: impl Into<PathBuf>) -> Vec<Arc<Plugin>> {
    let path = path.into();
    if let Err(err) = std::fs::create_dir_all(&path) {
        tracing::error!(
            path = %path.display(),
            error = %err,
            "Failed to create plugin directory"
        );
        return vec![];
    }

    tracing::info!(path = %path.display(), "Discovering plugins");
    let discovered = match discover_plugins(&path) {
        Ok(discovered) => discovered,
        Err(err) => {
            tracing::error!(
                path = %path.display(),
                error = %err,
                "Failed to discover plugins"
            );
            return vec![];
        }
    };
    let host = match WasmHost::new(path) {
        Ok(host) => host,
        Err(err) => {
            tracing::error!(error = %err, "Failed to create plugin host");
            return vec![];
        }
    };

    tracing::info!(plugin_count = discovered.len(), "Loading plugins");
    let mut plugins = vec![];
    for plugin in discovered {
        let plugin_name = plugin.meta.name.clone();
        match host.load_plugin(plugin) {
            Ok(handle) => plugins.push(handle),
            Err(err) => tracing::error!(
                plugin = %plugin_name,
                error = %err,
                "Failed to load plugin"
            ),
        }
    }

    steel_core::plugin_api::install_host(Arc::new(host));
    plugins
}
