use std::{path::PathBuf, sync::Arc};

use steel_host::{Plugin, WasmHost, discover_plugins};

pub fn init_plugin(path: impl Into<PathBuf>) -> anyhow::Result<Vec<Arc<Plugin>>> {
    let path = path.into();
    std::fs::create_dir_all(&path)?;

    let discovered = discover_plugins(&path)?;
    let host = WasmHost::new(path)?;

    let mut plugins = vec![];
    for plugin in discovered {
        let handle = host.load_plugin(plugin)?;
        handle.enable()?;
        plugins.push(handle);
    }

    steel_core::plugin_api::install_host(Arc::new(host));
    Ok(plugins)
}
