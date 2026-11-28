use std::{path::PathBuf, sync::Arc};

use steel_host::{Plugin, PluginHost, discover_plugins};
use tokio::fs;
use tokio_util::sync::CancellationToken;

pub async fn init_plugin(
    path: impl Into<PathBuf>,
    cancel: CancellationToken,
) -> anyhow::Result<Vec<Arc<Plugin>>> {
    let path = path.into();
    fs::create_dir_all(&path).await?;

    let discovered = discover_plugins(&path).await?;
    let host = PluginHost::new(path)?;

    let mut plugins = vec![];
    for plugin in discovered {
        let handle = host.load_plugin(plugin).await?;
        handle.enable().await?;
        plugins.push(handle);
    }

    let rx = steel_core::plugin_api::init_api();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = cancel.cancelled() => {
                    break
                }
                result = rx.recv_async() => {
                    match result {
                        Ok(event) => {
                            host.dispatch_event(event)
                                .await
                                .expect("cant actually panic");
                        },
                        Err(_) => break,
                    }
                }
            }
        }
    });

    Ok(plugins)
}
