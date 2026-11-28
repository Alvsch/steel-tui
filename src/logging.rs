use std::sync::Arc;
use steel::config::{LogConfig, LogTimeFormat, RotationTimeFormat, SteelConfig};
use steel_utils::logger::STEEL_LOGGER;
use steel_utils::text::DisplayResolutor;
use text_components::fmt::set_display_resolutor;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{self, Rotation};
use tracing_subscriber::fmt::{MakeWriter, time};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, Registry, fmt};

use crate::logger::{Logger, TuiLoggerWriter};

type BoxedLayer = Box<dyn Layer<Registry> + Send + Sync>;

fn build_layer<W>(log: &LogConfig, writer: W, is_tui: bool) -> BoxedLayer
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let mut layer = fmt::layer()
        .with_writer(writer)
        .with_target(log.module_path)
        // The file gets the same extra data as the console
        .with_file(log.extra)
        .with_line_number(log.extra);

    if is_tui {
        // The TUI writer handles ANSI itself
        layer = layer.with_ansi_sanitization(false);
    } else {
        layer = layer.with_ansi(false);
    }

    // Each timer changes the layer's type, so box per branch
    match log.time {
        LogTimeFormat::None => layer.without_time().boxed(),
        LogTimeFormat::Date => layer
            .with_timer(time::ChronoUtc::new("%T:%3f".to_string()))
            .boxed(),
        LogTimeFormat::Uptime => layer.with_timer(time::uptime()).boxed(),
    }
}

/// initialize the logger
///
/// # Panics
/// Panics if `LogConfig` is missing in the `SteelConfig`
///
pub fn init_logger(config: &SteelConfig) -> Option<WorkerGuard> {
    let env_filter = EnvFilter::builder()
        .with_default_directive(tracing::Level::INFO.into())
        .from_env_lossy();

    let log = config
        .log
        .as_ref()
        .expect("missing LogConfig in SteelConfig");

    set_display_resolutor(&DisplayResolutor);

    let mut layers: Vec<BoxedLayer> = vec![build_layer(log, TuiLoggerWriter, true)];

    let mut guard = None;
    if log.log_file {
        let rotation = match log.rotation_time {
            RotationTimeFormat::None => Rotation::NEVER,
            RotationTimeFormat::Hourly => Rotation::HOURLY,
            // tracing-appender has no monthly rotation, so this falls back to daily
            RotationTimeFormat::Daily | RotationTimeFormat::Monthly => Rotation::DAILY,
            RotationTimeFormat::Weekly => Rotation::WEEKLY,
        };

        // Creates log_path if it doesn't exist
        let appender = rolling::Builder::new()
            .rotation(rotation)
            .filename_prefix("latest")
            .filename_suffix("log")
            .build(&log.log_path)
            .expect("failed to create log file appender");

        let (writer, g) = tracing_appender::non_blocking(appender);
        layers.push(build_layer(log, writer, false));
        guard = Some(g);
    }

    // The env filter sits on top, so it filters both layers globally
    tracing_subscriber::registry()
        .with(layers)
        .with(env_filter)
        .init();

    STEEL_LOGGER
        .set(Arc::new(Logger))
        .map_err(|_| ())
        .expect("logger already initialized");

    guard
}
