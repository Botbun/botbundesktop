//! BotBun: chart-rule agents on Hyperliquid perps, paper first.
//!
//! Self-contained: its own market data client, its own database file and its
//! own background loop. The rest of the app only registers its commands and
//! starts it.

pub mod ai;
pub mod api;
pub mod commands;
pub mod eval;
pub mod paper;
pub mod policy;
pub mod sign;
pub mod live;
pub mod livebot;
pub mod draft;
pub mod bridge;
pub mod backoff;
pub mod trade;
pub mod phone;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

/// How often the engine looks at prices (stop-loss, targets). Rules run on
/// each agent's own schedule (`check_every_min`).
pub const SWEEP_SECS: u64 = 20;

pub struct HlState {
    pub api: Arc<api::Client>,
    pub db: paper::Db,
    pub app_data: PathBuf,
    pub latest: Arc<paper::Latest>,
    pub sweeps: Arc<std::sync::atomic::AtomicU64>,
    pub last_sweep: Arc<std::sync::atomic::AtomicI64>,
}

/// Open the database, register the state and start the engine loop.
pub fn init(app: &AppHandle, app_data: PathBuf) -> Result<(), String> {
    let conn = paper::open_db(&app_data).map_err(|e| format!("could not open hyperliquid.db: {e}"))?;
    let state = HlState {
        api: Arc::new(api::Client::new()),
        db: Arc::new(Mutex::new(conn)),
        app_data: app_data.clone(),
        latest: Arc::new(Mutex::new(HashMap::new())),
        sweeps: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        last_sweep: Arc::new(std::sync::atomic::AtomicI64::new(0)),
    };
    let (api, db, latest, sweeps, last_sweep) = (state.api.clone(), state.db.clone(), state.latest.clone(), state.sweeps.clone(), state.last_sweep.clone());
    app.manage(state);
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let funding_hour = Mutex::new(0i64);
        let last_entry = Mutex::new(HashMap::new());
        let last_check = Mutex::new(HashMap::new());
        loop {
            paper::sweep(&api, &db, &app_data, &funding_hour, &last_entry, &latest, &last_check).await;
            sweeps.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            last_sweep.store(api::now_ms(), std::sync::atomic::Ordering::Relaxed);
            let _ = handle.emit("hl-sweep", api::now_ms());
            tokio::time::sleep(std::time::Duration::from_secs(SWEEP_SECS)).await;
        }
    });
    Ok(())
}
