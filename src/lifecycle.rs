//! Server lifecycle management for the steel minecraft server.
use std::sync::Arc;

use ratatui::{style::Stylize, text::Text};
use steel::SteelServer;
use steel_core::{
    player::{player_data::PersistentPlayerData, player_data_storage::GlobalPlayerData},
    server::Server,
};
#[cfg(feature = "plugin")]
use steel_host::Plugin;
use tokio_util::task::TaskTracker;

use crate::logger::LOGGER;

#[cfg(feature = "plugin")]
/// Initialize plugins before constructing the server.
pub fn init_plugins() -> Vec<Arc<Plugin>> {
    crate::plugin::init_plugin("plugins")
}

/// Start the steel minecraft server
pub async fn run_server(
    mut steel: SteelServer,
    #[cfg(feature = "plugin")] plugins: Vec<Arc<Plugin>>,
) -> Result<(), String> {
    let server = steel.server.clone();

    if !server.prepare_spawn_area().await {
        shutdown_worlds(&server).await;
        return Ok(());
    }

    let task_tracker = TaskTracker::new();

    #[cfg(feature = "plugin")]
    {
        for handle in &plugins {
            tracing::info!(plugin = %handle.name(), "Enabling plugin");
            if let Err(err) = handle.enable() {
                tracing::error!("error when enabling {}: {err}", handle.name());
            }
        }
    }

    steel.start(task_tracker.clone()).await;

    tracing::info!("Waiting for pending tasks...");

    task_tracker.close();
    task_tracker.wait().await;

    shutdown_worlds(&server).await;

    #[cfg(feature = "plugin")]
    {
        for handle in plugins {
            tracing::info!(plugin = %handle.name(), "Disabling plugin");
            if let Err(err) = handle.disable() {
                tracing::error!("error when disabling {}: {err}", handle.name());
            }
        }
    }

    tracing::info!("Server stopped");
    LOGGER.lock().push(Text::raw(""));
    LOGGER
        .lock()
        .push("Press Ctrl+C again to exit.".white().bold().into());
    Ok(())
}

async fn shutdown_worlds(server: &Arc<Server>) {
    if let Err(error) = server.flush_known_players().await {
        tracing::error!("Failed to flush known player cache during shutdown: {error}");
    }

    for world in server.worlds.values() {
        world.chunk_map.stop_generation_refill_loop();
        world.chunk_map.task_tracker.close();
        world.chunk_map.task_tracker.wait().await;
    }

    let mut players_to_save = Vec::new();
    for player in server.get_players() {
        let domain = player.get_world().domain().to_owned();
        let data = PersistentPlayerData::from_player(&player);
        player.store_ender_pearls_with_player();
        players_to_save.push((player, domain, data));
    }

    // Save all dirty chunks before shutdown
    tracing::info!("Saving world data...");
    let command_data = server.save_command_data().await;
    match command_data.scoreboards {
        Ok(saved) => tracing::info!("Saved {saved} domain scoreboards"),
        Err(error) => tracing::error!("Failed to save domain scoreboards: {error}"),
    }
    match command_data.storage {
        Ok(saved) => tracing::info!("Saved {saved} domain command storages"),
        Err(error) => tracing::error!("Failed to save domain command storage: {error}"),
    }
    let mut total_saved = 0;
    for world in server.worlds.values() {
        world.cleanup(&mut total_saved).await;
    }
    tracing::info!("Saved {total_saved} chunks");

    // Save all player data before shutdown
    tracing::info!("Saving player data...");
    let mut saved = 0;
    for (player, domain, data) in players_to_save {
        let uuid = player.gameprofile.id();
        match server
            .player_data_storage
            .save_domain_data(&domain, uuid, &data)
            .await
        {
            Ok(()) => {
                saved += 1;
            }
            Err(e) => {
                tracing::error!("Failed to save player {uuid} domain data during shutdown: {e}");
            }
        }
        if let Err(e) = server
            .player_data_storage
            .save_global(
                uuid,
                &GlobalPlayerData {
                    last_active_domain: domain,
                },
            )
            .await
        {
            tracing::error!("Failed to save player {uuid} global data during shutdown: {e}");
        }
    }
    tracing::info!("Saved {saved} players");
}
