//! Main entry point for the Steel Minecraft server with a TUI.
use std::num::NonZero;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use steel::config::{LogTimeFormat, SteelConfig};
use steel::{SteelServer, config};
use steel_tui::lifecycle::run_server;
use steel_tui::{Logger, SteelApp, TuiLoggerWriter};
use steel_utils::logger::STEEL_LOGGER;
use steel_utils::text::DisplayResolutor;
use text_components::fmt::set_display_resolutor;
use tokio::runtime::{Builder, Runtime};
use tokio_util::sync::CancellationToken;
use tracing_subscriber::fmt::time;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};

#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn init_logger(config: &SteelConfig) {
    let env_filter = EnvFilter::builder()
        .with_default_directive(tracing::Level::INFO.into())
        .from_env_lossy();

    let log = config
        .log
        .as_ref()
        .expect("missing LogConfig in SteelConfig");

    let fmt_layer = fmt::layer()
        .with_ansi_sanitization(false)
        .with_writer(TuiLoggerWriter)
        .with_target(log.module_path);

    set_display_resolutor(&DisplayResolutor);
    match log.time {
        LogTimeFormat::None => {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(fmt_layer.without_time())
                .init();
        }
        LogTimeFormat::Date => {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(fmt_layer.with_timer(time::ChronoUtc::new("%T:%3f".to_string())))
                .init();
        }
        LogTimeFormat::Uptime => {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(fmt_layer.with_timer(time::uptime()))
                .init();
        }
    }

    STEEL_LOGGER
        .set(Arc::new(Logger))
        .map_err(|_| ())
        .expect("logger already initialized");
}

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
        Builder::new_multi_thread()
            .worker_threads(chunk_worker_threads)
            .thread_name("chunk-worker")
            .enable_all()
            .build()
            .unwrap(),
    );

    let main_runtime = Builder::new_multi_thread()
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

    init_logger(&steel_config);

    let server_token = cancel_token.child_token();
    let steel_server = SteelServer::new(chunk_runtime, server_token.clone(), steel_config)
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

    run_server(steel_server)
        .await
        .expect("failed to start server");

    app_handle.await.expect("error while awaiting app");
}
