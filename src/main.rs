//! Main entry point for the Steel Minecraft server with a TUI.

use std::num::NonZero;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use steel::config::SteelConfig;
use steel::{SteelServer, config};
use steel_core::command::CommandRegistry;
use steel_tui::SteelApp;
use steel_tui::init_logger;
use steel_tui::lifecycle::run_server;
use tokio::runtime::{self, Runtime};
use tokio_util::sync::CancellationToken;

#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[allow(clippy::unwrap_used)]
fn main() {
    let steel_config = match config::load_or_create(Path::new("config/config.toml")) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("Failed to load configuration: {error}");
            return;
        }
    };

    let main_worker_threads = configured_worker_threads(steel_config.server.threads.main_runtime);
    let chunk_worker_threads = configured_worker_threads(steel_config.server.threads.chunk_runtime);

    let chunk_runtime = Arc::new(
        runtime::Builder::new_multi_thread()
            .worker_threads(chunk_worker_threads)
            .thread_name("chunk-worker")
            .enable_all()
            .build()
            .unwrap(),
    );

    let main_runtime = runtime::Builder::new_multi_thread()
        .worker_threads(main_worker_threads)
        .thread_name("main-worker")
        .enable_all()
        .build()
        .unwrap();

    main_runtime.block_on(main_async(chunk_runtime.clone(), steel_config));

    drop(main_runtime);
    drop(chunk_runtime);
}

fn configured_worker_threads(configured_threads: Option<usize>) -> usize {
    worker_threads_for_available(configured_threads, available_worker_threads())
}

fn available_worker_threads() -> usize {
    thread::available_parallelism().map_or(4, NonZero::get)
}

fn worker_threads_for_available(
    configured_threads: Option<usize>,
    available_threads: usize,
) -> usize {
    let available_threads = available_threads.max(1);
    if let Some(configured_threads) = configured_threads.filter(|&threads| threads > 0) {
        return configured_threads.min(available_threads);
    }

    ((available_threads / 2).max(2)).min(available_threads)
}

async fn main_async(chunk_runtime: Arc<Runtime>, steel_config: SteelConfig) {
    let cancel_token = CancellationToken::new();

    let _g = init_logger(&steel_config);

    let server_token = cancel_token.child_token();

    #[cfg(feature = "plugin")]
    let plugins = steel_tui::lifecycle::init_plugins();

    #[cfg(feature = "plugin")]
    let registry = {
        tracing::info!(plugin_count = plugins.len(), "Registering plugin commands");
        let mut registry = CommandRegistry::new();
        for plugin in &plugins {
            for command in plugin.register_commands().into_iter().flatten() {
                if let Err(err) = registry.register(command) {
                    tracing::error!(
                        plugin = %plugin.name(),
                        error = %err,
                        "Failed to register plugin command"
                    );
                }
            }
        }
        registry
    };
    #[cfg(not(feature = "plugin"))]
    let registry = CommandRegistry::new();

    let steel_server =
        SteelServer::new_with_commands(chunk_runtime, server_token.clone(), steel_config, registry)
            .await
            .expect("failed to create steel server");

    let mut steel_app = SteelApp::new(
        steel_server.server.clone(),
        cancel_token.clone(),
        server_token,
    );
    let app_handle = tokio::spawn(async move {
        steel_app.run().await.expect("error while running server");
    });

    run_server(
        steel_server,
        #[cfg(feature = "plugin")]
        plugins,
    )
    .await
    .expect("failed to start server");

    app_handle.await.expect("error while awaiting app");
}
