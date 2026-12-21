/// BotBun: chart-rule agents on Hyperliquid perps (paper first).
pub mod hl;

// --- The app frame ----------------------------------------------------------
// What BotBun keeps from the shell it was copied from:
// the AI connection (local Ollama or a cloud key), the app password, the kill
// switch, the audit ledger, the legal documents, and the windows. The shell's
// token-trading engine and personal-assistant features were removed on
// 2026-12-01 (docs/HISTORY.md).
mod aiauth;
mod cloud;
mod crypto;
pub mod db;
mod guard;
mod halt;
pub mod legal;
mod ledger;
mod migrate;
pub mod ollama;
mod resources;
mod setup;
mod vault;
mod vaultkey;


use ollama::{Ollama, DEFAULT_CHAT_MODEL, EMBED_MODEL};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};
use zeroize::Zeroize;

struct AppState {
    db: Arc<Mutex<Connection>>,
    ollama: Ollama,
    unlocked: Arc<Mutex<Option<String>>>,
    app_data: std::path::PathBuf,
}

#[derive(Serialize)]
struct Status {
    ollama_running: bool,
    chat_model_ready: bool,
    embed_model_ready: bool,
    chat_model: String,
    installed_models: Vec<String>,
}

#[derive(Serialize)]
struct SetupState {
    ollama_installed: bool,
    ollama_running: bool,
    chat_model_ready: bool,
    embed_model_ready: bool,
    voice_installed: bool,
    onboarded: bool,
    recommended_model: String,
    ram_gb: u64,
}


#[derive(Serialize)]
struct AiConfig {
    providers_with_keys: Vec<String>,
    boost_provider: String,
}


#[derive(Serialize)]
struct CloudSettings {
    provider: String,
    model: String,
    key_set: bool,
}

fn chat_model(state: &AppState) -> String {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::get_setting(&conn, "chat_model", DEFAULT_CHAT_MODEL)
}


#[tauri::command]
async fn get_status(state: State<'_, AppState>) -> Result<Status, String> {
    let model = chat_model(&state);
    let running = state.ollama.ensure_running().await.is_ok();
    let installed = if running {
        state.ollama.list_models().await
    } else {
        vec![]
    };
    let has = |name: &str| installed.iter().any(|m| m.starts_with(name));
    Ok(Status {
        ollama_running: running,
        chat_model_ready: has(&model),
        embed_model_ready: has(EMBED_MODEL),
        chat_model: model,
        installed_models: installed,
    })
}

/// Everything the first-run wizard needs to know, in one call.
#[tauri::command]
async fn get_setup_state(state: State<'_, AppState>) -> Result<SetupState, String> {
    let hw = ollama::hardware();
    let ollama_installed = setup::ollama_installed();
    let running = ollama_installed && state.ollama.is_running().await;
    let installed = if running { state.ollama.list_models().await } else { vec![] };
    let model = chat_model(&state);
    let recommended = ollama::recommended_for(hw.ram_gb, hw.vram_gb).to_string();
    let onboarded = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::get_setting(&conn, "onboarded", "0") == "1"
    };
    Ok(SetupState {
        ollama_installed,
        ollama_running: running,
        chat_model_ready: installed.iter().any(|m| m.starts_with(&model)),
        embed_model_ready: installed.iter().any(|m| m.starts_with(EMBED_MODEL)),
        voice_installed: setup::whisper_installed(&state.app_data),
        onboarded,
        recommended_model: recommended,
        ram_gb: hw.ram_gb,
    })
}

/// Finish setup without installing a local model.
///
/// A local model is optional here rather than assumed. The model's whole job
/// is turning a sentence into a strategy policy, and a cloud key does that
/// better than a 3b model on a laptop. Forcing a multi-gigabyte download on someone
/// who has already decided to use ChatGPT is a wall, not a wizard — so this
/// exists, and the wizard offers it.
///
/// Nothing is disabled by taking this path. Ollama can still be installed later
/// from Settings, and the local option reappears the moment a model is present.
#[tauri::command]
fn skip_onboarding(state: State<'_, AppState>) -> Result<(), String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_setting(&conn, "onboarded", "1").map_err(|e| e.to_string())
}

/// Run the whole first-run install: engine → models → voice. Each step is
/// skipped if already present, so this is safe to re-run after a failure.
#[tauri::command]
async fn run_first_setup(
    app: AppHandle,
    state: State<'_, AppState>,
    model: String,
    with_voice: bool,
) -> Result<(), String> {
    setup::install_ollama(&app).await?;
    state.ollama.ensure_running().await?;

    let installed = state.ollama.list_models().await;
    if !installed.iter().any(|m| m.starts_with(EMBED_MODEL)) {
        app.emit("setup-progress", json!({ "step": "model", "detail": "Preparing memory", "done_bytes": 0, "total_bytes": 0 })).ok();
        state.ollama.pull(EMBED_MODEL, &app).await?;
    }
    if !installed.iter().any(|m| m.starts_with(&model)) {
        state.ollama.pull(&model, &app).await?;
    }
    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::set_setting(&conn, "chat_model", &model).ok();
    }
    if with_voice && !setup::whisper_installed(&state.app_data) {
        // Voice is optional — a failure here must not block onboarding.
        if let Err(e) = setup::install_whisper(&app, &state.app_data).await {
            eprintln!("[botbun] voice install failed: {e}");
            app.emit("setup-progress", json!({
                "step": "voice", "detail": format!("Voice couldn't install ({e}) — you can retry in Settings"),
                "done_bytes": 0, "total_bytes": 0
            })).ok();
        }
    }
    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::set_setting(&conn, "onboarded", "1").ok();
    }
    app.emit("setup-done", ()).ok();
    Ok(())
}

/// Retry just the voice install (Settings button).
#[tauri::command]
async fn install_voice(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    setup::install_whisper(&app, &state.app_data).await
}

#[tauri::command]
async fn setup_models(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.ollama.ensure_running().await?;
    let model = chat_model(&state);
    let installed = state.ollama.list_models().await;
    if !installed.iter().any(|m| m.starts_with(EMBED_MODEL)) {
        state.ollama.pull(EMBED_MODEL, &app).await?;
    }
    if !installed.iter().any(|m| m.starts_with(&model)) {
        state.ollama.pull(&model, &app).await?;
    }
    Ok(())
}

#[derive(Serialize)]
struct ModelCatalog {
    hardware: ollama::Hardware,
    models: Vec<CatalogEntry>,
    current: String,
}

#[derive(Serialize)]
struct CatalogEntry {
    name: String,
    tier: String,
    blurb: String,
    download_gb: f32,
    needs_ram_gb: u64,
    coding: bool,
    installed: bool,
    /// "good" = comfortable, "tight" = will run but slow, "too_big" = don't.
    fit: String,
    recommended: bool,
}

/// The model catalog, annotated for THIS machine's RAM.
#[tauri::command]
async fn get_model_catalog(state: State<'_, AppState>) -> Result<ModelCatalog, String> {
    let hw = ollama::hardware();
    let installed = if state.ollama.is_running().await {
        state.ollama.list_models().await
    } else {
        vec![]
    };
    let current = chat_model(&state);

    // Recommend the largest model this machine handles comfortably.
    let best = ollama::recommended_for(hw.ram_gb, hw.vram_gb);

    let models = ollama::CATALOG
        .iter()
        .map(|m| {
            let fit = ollama::fit_for(m.needs_ram_gb, hw.ram_gb);
            CatalogEntry {
                name: m.name.to_string(),
                tier: m.tier.to_string(),
                blurb: m.blurb.to_string(),
                download_gb: m.download_gb,
                needs_ram_gb: m.needs_ram_gb,
                coding: m.coding,
                installed: installed.iter().any(|i| i.starts_with(m.name)),
                fit: fit.to_string(),
                recommended: m.name == best,
            }
        })
        .collect();

    Ok(ModelCatalog { hardware: hw, models, current })
}

#[tauri::command]
async fn download_model(app: AppHandle, state: State<'_, AppState>, model: String) -> Result<(), String> {
    state.ollama.ensure_running().await?;
    state.ollama.pull(&model, &app).await
}

#[tauri::command]
async fn delete_model(state: State<'_, AppState>, model: String) -> Result<(), String> {
    let current = chat_model(&state);
    if current == model {
        return Err("That's the model BotBun is using — switch to another one first.".into());
    }
    state.ollama.delete_model(&model).await
}

#[tauri::command]
async fn set_chat_model(state: State<'_, AppState>, model: String) -> Result<(), String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_setting(&conn, "chat_model", &model).map_err(|e| e.to_string())
}


/// UI pre-check: warn the user if a message contains critical data before it
/// is ever sent to the model or stored. Returns a reason, or null if safe.
#[tauri::command]
fn check_sensitive(text: String) -> Option<String> {
    guard::critical_reason(&text)
}


/// Expand back to the full app: hide the others, show and focus the main window.
#[tauri::command]
fn show_main(app: AppHandle) -> Result<(), String> {
    for label in ["dock"] {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.hide();
        }
    }
    let main = app
        .get_webview_window("main")
        .ok_or("main window missing")?;
    main.show().map_err(|e| e.to_string())?;
    // A minimised window shows as minimised; asking for it means wanting it.
    let _ = main.unminimize();
    let _ = main.set_focus();
    Ok(())
}

/// Width of the rail when open, and of the sliver it folds down to.
/// The stylesheet has said 380 all along; the window opened at 300, so the
/// layout overflowed instead of reflowing and rows printed on top of each
/// other. The rows have grown since — a contract address, liquidity, market
/// cap, a 24h change and three buttons — and 300 was tight before any of that.
const DOCK_WIDTH: f64 = 380.0;
const TAB_WIDTH: f64 = 30.0;
const TAB_HEIGHT: f64 = 92.0;

/// Where the user last put the rail, if they have moved it.
///
/// Stored as `x,y,w,h` in physical pixels. Absent means they have never
/// dragged it and the right edge is still what they want.
fn saved_dock_geometry(app: &AppHandle) -> Option<(i32, i32, u32, u32)> {
    // `try_state`, because this is reached from `on_page_load`, and a webview
    // can finish loading before `setup` has managed the state. `state()`
    // panics in that window, and a panic on the main thread of a release
    // build is an immediate abort: the process dies with 0xC0000409 and no
    // window ever appears, which is indistinguishable from the app simply
    // failing to start. It cost two evenings of blaming the antivirus.
    //
    // Having no state yet means having no saved geometry to read, which is
    // exactly what `None` already means here. The rail opens in its default
    // position — the same as a first run — instead of not opening.
    let state = app.try_state::<AppState>()?;
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    if db::get_setting(&conn, "dock_pinned", "1") == "1" {
        return None;
    }
    let raw = db::get_setting(&conn, "dock_geom", "");
    let mut it = raw.split(',');
    let x = it.next()?.trim().parse().ok()?;
    let y = it.next()?.trim().parse().ok()?;
    let w: u32 = it.next()?.trim().parse().ok()?;
    let h: u32 = it.next()?.trim().parse().ok()?;
    // A zero-sized window is not somewhere the user put it; it is a bad read.
    if w < 60 || h < 60 {
        return None;
    }
    Some((x, y, w, h))
}

/// Which side of the screen the rail lives on.
///
/// Both `show_dock` and `collapse_dock` hardcoded the right edge, so a rail
/// dragged to the left came back on the right the next time anything showed
/// it, and the folded sliver always reappeared on the right whatever the user
/// had done. On a screen where the work is on the right — a browser's own
/// sidebar, a chat panel — that is the wrong side and there was no way to say
/// so.
///
/// Inferred rather than configured. Somebody who wants the rail on the left
/// drags it there, and the edge it is nearest to is the edge they meant; a
/// setting for it would be a second way to say the same thing and a chance for
/// the two to disagree.
pub fn nearer_edge(x: i32, w: u32, screen_w: u32) -> &'static str {
    let centre = x + (w / 2) as i32;
    if centre * 2 < screen_w as i32 {
        "left"
    } else {
        "right"
    }
}

/// Where a docked rail of this width sits on this screen.
pub fn edge_x(edge: &str, w: u32, screen_w: u32) -> i32 {
    if edge == "left" {
        0
    } else {
        screen_w.saturating_sub(w) as i32
    }
}

/// Fit a window onto the screen it is on.
///
/// Pure, so the arithmetic that decides whether a close button is reachable
/// can be tested without a display attached.
///
/// The right and bottom edges are corrected before the left and top, because a
/// window wider than the screen must show its left edge — pushing it off the
/// left to satisfy the right would hide the drag handle and the wallet as well
/// as the buttons, which is worse than the problem.
pub fn fit_to_screen(
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    screen_w: u32,
    screen_h: u32,
) -> (i32, i32, u32, u32) {
    let w = w.min(screen_w);
    let h = h.min(screen_h);
    let x = x.min(screen_w as i32 - w as i32).max(0);
    let y = y.min(screen_h as i32 - h as i32).max(0);
    (x, y, w, h)
}

/// The edge this rail belongs on, defaulting to the right.
fn dock_edge(app: &AppHandle) -> String {
    // Reached from `on_page_load` before `manage` on a fast webview. See
    // `saved_dock_geometry`: the default side is right, and a rail on the
    // right is a far better outcome than no rail at all.
    let Some(state) = app.try_state::<AppState>() else {
        return "right".to_string();
    };
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::get_setting(&conn, "dock_edge", "right")
}

/// Remember where the rail has been dragged or resized to.
///
/// Called by the rail itself as the window is moved. Recording it also unpins
/// it: having taken hold of the window and put it somewhere, the user has said
/// where they want it, and nothing should quietly move it back.
#[tauri::command]
fn save_dock_geom(
    app: AppHandle,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
) -> Result<(), String> {
    use tauri::PhysicalPosition;

    // Corrected before it is stored, not only when it is read back.
    //
    // Clamping on restore alone left the window wrong for the whole session it
    // was dragged in: this rail sat at x=1414 with a width of 522 on a
    // 1920-wide screen, so sixteen pixels of it — including the close button —
    // were past the edge and unclickable until the app was restarted. Nudging
    // a window slightly off the edge is easy and looks harmless, so the fix
    // belongs where the position is recorded.
    let (cx, cy, cw, ch) = {
        let dock = app.get_webview_window("dock");
        match dock.as_ref().and_then(|d| d.primary_monitor().ok().flatten()) {
            Some(m) => {
                let s = m.size();
                fit_to_screen(x, y, w, h, s.width, s.height)
            }
            None => (x, y, w, h),
        }
    };

    // And put it where it was corrected to, so the user sees the button they
    // were about to lose rather than finding it back tomorrow.
    if (cx, cy) != (x, y) {
        if let Some(dock) = app.get_webview_window("dock") {
            let _ = dock.set_position(PhysicalPosition::new(cx, cy));
        }
    }

    // Which side it was dragged towards, so folding it and docking it later
    // both land where the user last put it rather than always on the right.
    let edge = {
        let dock = app.get_webview_window("dock");
        match dock.as_ref().and_then(|d| d.primary_monitor().ok().flatten()) {
            Some(m) => nearer_edge(cx, cw, m.size().width).to_string(),
            None => "right".to_string(),
        }
    };

    let state: State<'_, AppState> = app.state();
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());

    // The edge is recorded whatever the size, because moving the folded sliver
    // to the other side of the screen is exactly how somebody says which side
    // they want — it is the only part of the rail visible at the time.
    db::set_setting(&conn, "dock_edge", &edge).map_err(|e| e.to_string())?;

    // The size is not. A sliver is thirty pixels wide, and storing that as the
    // rail's geometry would restore the rail itself at thirty pixels: the drag
    // that was meant to move it would have shrunk it to nothing, and the way
    // back is a window too narrow to hold the button that widens it.
    //
    // Setup is the same mistake at the other end. While it is on screen the
    // window is a thousand pixels wide, and recording that as the rail's
    // geometry restores a thousand-pixel window with a three-hundred-and-
    // eighty-pixel rail in it — and the rest of it transparent, because this
    // window is, so what comes back is mostly a hole in the desktop with a
    // strip of app down one side.
    let in_setup = db::get_setting(&conn, "dock_in_setup", "0") == "1";
    if cw >= TAB_WIDTH as u32 * 2 && !in_setup {
        db::set_setting(&conn, "dock_geom", &format!("{cx},{cy},{cw},{ch}"))
            .map_err(|e| e.to_string())?;
        db::set_setting(&conn, "dock_pinned", "0").map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Put the rail back on the right edge and keep it there.
#[tauri::command]
fn pin_dock(app: AppHandle) -> Result<(), String> {
    {
        let state = app.state::<AppState>();
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::set_setting(&conn, "dock_pinned", "1").map_err(|e| e.to_string())?;
    }
    show_dock(app, None)
}

/// Put the rail away.
///
/// Genuinely hidden, not folded to a sliver. The sliver exists because the
/// dock sets `skipTaskbar`, so a hidden rail leaves no taskbar button and only
/// a tray icon Windows files under the overflow arrow — which is
/// indistinguishable from a crash. That reasoning is sound and it is still why
/// the close button was missing, but the conclusion was wrong: the answer to
/// "they will not find it again" is to say where it went, not to refuse to
/// close it.
#[tauri::command]
fn hide_dock(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_notification::NotificationExt;

    let dock = app.get_webview_window("dock").ok_or("dock window missing")?;
    dock.hide().map_err(|e| e.to_string())?;

    // Once. After the first time they know, and a notification every time they
    // close a window is its own annoyance.
    let told = {
        let state = app.state::<AppState>();
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let told = db::get_setting(&conn, "told_where_the_rail_went", "0") == "1";
        if !told {
            let _ = db::set_setting(&conn, "told_where_the_rail_went", "1");
        }
        told
    };
    if !told {
        let _ = app
            .notification()
            .builder()
            .title("BotBun is still running")
            .body("Trades and reconciliation carry on. Open it from the tray icon, or quit from there.")
            .show();
    }
    Ok(())
}

/// Dock BotBun to the right edge of the screen, full height, always on top —
/// so it sits beside your work instead of covering it.
///
/// Unless the user has moved it. This used to force the right edge on every
/// call — at startup, from the tray, and every time the sliver was opened —
/// so dragging the window worked for exactly as long as it took anything to
/// show it again. A window that returns to where it was put is the whole of
/// what "movable" means.
/// Whether the rail has been put on screen yet this launch.
///
/// The window is shown when its page has loaded, and by a timer if that never
/// happens. Both paths end here so that whichever wins, the other does
/// nothing — being shown twice would move a window the user may already have
/// dragged somewhere.
static RAIL_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Put the rail on screen, once.
/// The first window a launch shows: the full window, maximised. Once only,
/// whether the page load or the fallback timer gets there first.
fn show_main_once(app: &AppHandle) {
    use std::sync::atomic::Ordering;
    if RAIL_SHOWN.swap(true, Ordering::SeqCst) {
        return;
    }
    if show_main(app.clone()).is_ok() {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.maximize();
        }
    } else {
        let _ = show_dock(app.clone(), None);
    }
}


#[tauri::command]
fn show_dock(app: AppHandle, width: Option<f64>) -> Result<(), String> {
    use tauri::{PhysicalPosition, PhysicalSize};
    for label in ["main"] {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.hide();
        }
    }
    let dock = app.get_webview_window("dock").ok_or("dock window missing")?;

    if let Some((x, y, w, h)) = saved_dock_geometry(&app) {
        // Clamped to the screen it is being put back on.
        //
        // A saved position is not necessarily a reachable one. Dragging a
        // window a little past the right edge is easy and looks harmless, and
        // the position recorded then puts the close button off the display the
        // next time it opens — this rail was restored at x=1414 with a width
        // of 522 on a 1920-wide screen, so sixteen pixels of it, including the
        // last button, were beyond the edge and unclickable.
        //
        // Monitors also change. A geometry recorded on a second screen that is
        // no longer attached would otherwise restore to nowhere at all.
        let (x, y, w, h) = match dock.primary_monitor().ok().flatten() {
            Some(m) => {
                let s = m.size();
                fit_to_screen(x, y, w, h, s.width, s.height)
            }
            None => (x, y, w, h),
        };
        let _ = dock.set_size(PhysicalSize::new(w, h));
        let _ = dock.set_position(PhysicalPosition::new(x, y));
        dock.show().map_err(|e| e.to_string())?;
        let _ = dock.set_always_on_top(true);
        let _ = dock.set_focus();
        return Ok(());
    }

    if let Ok(Some(monitor)) = dock.primary_monitor() {
        let size = monitor.size();
        let scale = monitor.scale_factor();
        let w = ((width.unwrap_or(DOCK_WIDTH)) * scale) as u32;
        // Leave room for the taskbar rather than sitting under it.
        let margin_bottom = (48.0 * scale) as u32;
        let h = size.height.saturating_sub(margin_bottom);
        let edge = dock_edge(&app);
        let _ = dock.set_size(PhysicalSize::new(w, h));
        let _ = dock.set_position(PhysicalPosition::new(edge_x(&edge, w, size.width), 0));
    }
    dock.show().map_err(|e| e.to_string())?;
    let _ = dock.set_always_on_top(true);
    let _ = dock.set_focus();
    Ok(())
}

/// Open the rail out to a window worth filling in a form in, and put it back.
///
/// Setup is the one thing this app does that is not glanceable. Six steps, a
/// key to write down, three limits to think about — asked in a column three
/// hundred and eighty pixels wide, against the edge of the screen, because
/// that is the shape the rail is for afterwards. The rail is right for
/// watching a position and wrong for the half hour before there is one.
///
/// Centred rather than docked, and deliberately: a form pinned to the edge
/// reads as something that will be taken away again, which is the wrong
/// impression for the screen where a private key is shown once.
///
/// `show_dock` puts it back, geometry and edge and all, because that is where
/// the saved placement lives.
#[tauri::command]
fn setup_window(
    app: AppHandle,
    wide: bool,
    // The cover page is two columns; the form is one. 760 is right for a
    // column of questions and wrong for a page that puts a headline beside a
    // picture of the app, which at that width folds into a single column and
    // stops being the thing that was designed.
    cover: Option<bool>,
) -> Result<(), String> {
    use tauri::{PhysicalPosition, PhysicalSize};
    {
        // Recorded so that the geometry writer knows to leave the rail's saved
        // size alone while setup is resizing the window underneath it.
        let state: State<'_, AppState> = app.state();
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let _ = db::set_setting(&conn, "dock_in_setup", if wide { "1" } else { "0" });
    }
    if !wide {
        return show_dock(app, None);
    }
    let dock = app.get_webview_window("dock").ok_or("dock window missing")?;
    if let Ok(Some(monitor)) = dock.primary_monitor() {
        let screen = monitor.size();
        let scale = monitor.scale_factor();
        // Wide enough for the form to breathe, and short of filling the screen
        // — this is a step in using the app, not the app.
        // The card's own width plus the rim around it, not a round number.
        //
        // 1100 against a 1040 card left sixty pixels of window with nothing in
        // it, which on an undecorated window is sixty pixels of black border.
        // The wizard's card is capped at 1040 and the cover's at 1460.
        let want_w = if cover.unwrap_or(false) { 1240.0 } else { 1040.0 };
        let want_h = if cover.unwrap_or(false) { 900.0 } else { 880.0 };
        let w = ((want_w * scale) as u32).min(screen.width.saturating_sub(80));
        let h = ((want_h * scale) as u32).min(screen.height.saturating_sub(120));
        let _ = dock.set_size(PhysicalSize::new(w, h));
        let _ = dock.set_position(PhysicalPosition::new(
            ((screen.width.saturating_sub(w)) / 2) as i32,
            ((screen.height.saturating_sub(h)) / 2) as i32,
        ));
    }
    // Not on top of everything while setup runs.
    //
    // The rail is always-on-top because a price you glance at is useless behind
    // another window. Setup is the opposite: it takes a while, it is not
    // urgent, and it asks you to go and find a password manager — which you
    // cannot do while it floats over every window you open.
    let _ = dock.set_always_on_top(false);
    dock.show().map_err(|e| e.to_string())?;
    let _ = dock.set_focus();
    Ok(())
}

/// Put setup out of the way without losing where it had got to.
#[tauri::command]
fn setup_minimise(app: AppHandle) -> Result<(), String> {
    let dock = app.get_webview_window("dock").ok_or("dock window missing")?;
    // Minimised rather than hidden: the dock sets `skipTaskbar`, so hiding it
    // leaves nothing to click to bring it back, which during setup would read
    // as having lost everything typed so far.
    let _ = dock.set_skip_taskbar(false);
    dock.minimize().map_err(|e| e.to_string())
}

/// Fold the rail down to a sliver on the screen edge — still there, still
/// breathing, taking almost nothing.
#[tauri::command]
fn collapse_dock(app: AppHandle) -> Result<(), String> {
    use tauri::{PhysicalPosition, PhysicalSize};
    let dock = app.get_webview_window("dock").ok_or("dock window missing")?;
    if let Ok(Some(monitor)) = dock.primary_monitor() {
        let size = monitor.size();
        let scale = monitor.scale_factor();
        let w = (TAB_WIDTH * scale) as u32;
        let h = (TAB_HEIGHT * scale) as u32;
        // The same edge the rail was on. It folded to the right whatever the
        // user had done, so a rail moved to the left jumped across the screen
        // the moment it was minimised.
        let edge = dock_edge(&app);
        let _ = dock.set_size(PhysicalSize::new(w, h));
        let _ = dock.set_position(PhysicalPosition::new(
            edge_x(&edge, w, size.width),
            ((size.height.saturating_sub(h)) / 2) as i32,
        ));
    }
    dock.show().map_err(|e| e.to_string())?;
    let _ = dock.set_always_on_top(true);
    Ok(())
}


/// Replay the first-run flow. Keeps memories and models — only the wizard
/// re-runs, so it's safe to use just to change your AI's name.
#[tauri::command]
fn replay_onboarding(state: State<'_, AppState>) -> Result<(), String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_setting(&conn, "onboarded", "0").map_err(|e| e.to_string())
}


/// Which providers have keys, so the chat model picker can offer them.
#[tauri::command]
fn get_ai_config(state: State<'_, AppState>) -> AiConfig {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    AiConfig {
        providers_with_keys: db::providers_with_keys(&conn),
        boost_provider: db::get_setting(&conn, "cloud_provider", ""),
    }
}

#[tauri::command]
fn set_ai_key(
    state: State<'_, AppState>,
    provider: String,
    api_key: String,
    model: String,
) -> Result<(), String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_ai_key(&conn, &provider, &api_key, &model).map_err(|e| e.to_string())
}

#[tauri::command]
fn remove_ai_key(state: State<'_, AppState>, provider: String) -> Result<(), String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    conn.execute("DELETE FROM ai_keys WHERE provider = ?1", [provider])
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn get_cloud_settings(state: State<'_, AppState>) -> CloudSettings {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    CloudSettings {
        provider: db::get_setting(&conn, "cloud_provider", ""),
        model: db::get_setting(&conn, "cloud_model", ""),
        key_set: !db::get_setting(&conn, "cloud_api_key", "").is_empty(),
    }
}

#[tauri::command]
fn set_cloud_settings(
    state: State<'_, AppState>,
    provider: String,
    api_key: String,
    model: String,
) -> Result<(), String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_setting(&conn, "cloud_provider", &provider).map_err(|e| e.to_string())?;
    db::set_setting(&conn, "cloud_model", &model).map_err(|e| e.to_string())?;
    if !api_key.is_empty() {
        db::set_setting(&conn, "cloud_api_key", &api_key).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[derive(Serialize)]
struct AuditEntry {
    provider: String,
    sent_text: String,
    ts: String,
}

#[tauri::command]
fn list_outbound_audit(state: State<'_, AppState>) -> Vec<AuditEntry> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    let mut stmt = match conn
        .prepare("SELECT provider, sent_text, ts FROM audit_outbound ORDER BY id DESC LIMIT 200")
    {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    stmt.query_map([], |r| {
        Ok(AuditEntry {
            provider: r.get(0)?,
            sent_text: r.get(1)?,
            ts: r.get(2)?,
        })
    })
    .map(|rows| rows.filter_map(|r| r.ok()).collect())
    .unwrap_or_default()
}


// ---------- tray + autostart ----------

/// When Quit was last pressed with stops armed.
///
/// A tray menu has no room for a dialog and no way to disable an item, so the
/// confirmation is the second press. Ten seconds is long enough to read the
/// notification and short enough that a Quit tomorrow is not treated as the
/// answer to a question asked today.
static QUIT_ASKED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);


/// Build the tray icon so BotBun is always reachable, even with no window open.
fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let open = MenuItem::with_id(app, "open", "Open BotBun", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Quit BotBun", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &sep, &quit])?;

    // `unwrap` here panicked inside `setup`, which is the same outcome as
    // returning an error and harder to read: the app came up with no state and
    // said so in Tauri's words rather than its own.
    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| tauri::Error::AssetNotFound("window icon".into()))?;
    TrayIconBuilder::with_id("botbun-tray")
        .icon(icon)
        .tooltip("BotBun — your private AI")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            // The rail, not the workspace.
            //
            // This opened the full window, which in this version is the older
            // application the rail grew out of — and worse, a second webview
            // running its own copy of setup. Somebody on step three who lost
            // the window and clicked the tray got a fresh setup at step one,
            // drawn over a workspace, while their real progress sat in the
            // window that had just been hidden.
            // BotBun: the tray opens the main window, never the old rail.
            "open" => {
                let _ = show_main(app.clone());
            }
            // The full window. It no longer runs setup of its own - it sends
            // anyone without a wallet back to the rail - so the reason above
            // for not opening it from the tray no longer applies.
            "market" => {
                let _ = show_main(app.clone());
            }
            // Quitting is the one action that silently disarms every stop.
            // Closing the rail hides it and keeps watching; this does not, and
            // the difference is invisible from a tray menu. So it says so, and
            // the second click within ten seconds is the confirmation.
            "quit" => {
                use tauri_plugin_notification::NotificationExt;
                let armed = {
                    let state: tauri::State<'_, AppState> = app.state();
                    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                    legacy_exits_armed(&conn)
                };
                // BotBun: open paper trades are only watched while the app
                // runs, so they count as armed too. (Live trades keep their
                // stops on Hyperliquid either way.)
                let armed = armed + app
                    .try_state::<hl::HlState>()
                    .and_then(|h| h.db.lock().ok().map(|c| hl::paper::positions(&c, None).len()))
                    .unwrap_or(0);
                let now = std::time::Instant::now();
                let asked = QUIT_ASKED.lock().map(|g| *g).unwrap_or(None);
                let recently = asked.is_some_and(|t: std::time::Instant| now.duration_since(t).as_secs() < 10);

                if armed > 0 && !recently {
                    if let Ok(mut g) = QUIT_ASKED.lock() {
                        *g = Some(now);
                    }
                    let _ = app
                        .notification()
                        .builder()
                        .title(format!("{armed} open trade{} being watched", if armed == 1 { "" } else { "s" }))
                        .body("Quitting stops the paper stop-loss and target checks. Live trades keep their stops on Hyperliquid. Choose Quit again within 10 seconds to confirm.")
                        .show();
                } else {
                    app.exit(0);
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            // Left click brings BotBun back — the expected Windows behaviour.
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = show_main(tray.app_handle().clone());
            }
        })
        .build(app)?;
    Ok(())
}

/// Live memory pressure, so the UI can warn before things get bad.
#[tauri::command]
fn memory_status() -> resources::Memory {
    resources::check()
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> bool {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
fn set_autostart(app: AppHandle, on: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;
    let al = app.autolaunch();
    if on {
        al.enable().map_err(|e| e.to_string())
    } else {
        al.disable().map_err(|e| e.to_string())
    }
}


/// How far through setup this installation got.
///
/// Recorded rather than guessed. It used to be inferred from "is there a
/// wallet", which is true from step two onwards — so quitting anywhere after
/// creating the wallet came back as a finished setup, and the app opened on a
/// screen the user had never reached.
///
/// `steps` is every step that was seen through to its end, in the order they
/// were finished. Setup resumes at the first one missing from it, so closing
/// the app in the middle costs the step in progress and nothing before it.
#[derive(Serialize)]
struct Onboarding {
    done: bool,
    steps: Vec<String>,
}

#[tauri::command]
fn trader_onboarding(state: State<'_, AppState>) -> Onboarding {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    Onboarding {
        done: db::get_setting(&conn, "onboarding_done", "0") == "1",
        steps: read_steps(&conn),
    }
}

/// Parse the stored list. Comma-separated because it is five short words, and a
/// settings table that holds JSON is a settings table nobody can read by eye.
fn read_steps(conn: &Connection) -> Vec<String> {
    db::get_setting(conn, "onboarding_steps", "")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Append one finished step, keeping the order and never repeating one.
///
/// Repeating matters: somebody who goes back and redoes the password step
/// would otherwise write it twice, and a list that grows on every visit stops
/// being a record of what is done and becomes a log of clicks.
fn note_step(conn: &Connection, step: &str) -> Result<Vec<String>, String> {
    let step = step.trim();
    if step.is_empty() {
        return Err("No step.".into());
    }
    let mut steps = read_steps(conn);
    if !steps.iter().any(|s| s == step) {
        steps.push(step.to_string());
    }
    db::set_setting(conn, "onboarding_steps", &steps.join(","))
        .map_err(|e| e.to_string())?;
    Ok(steps)
}

/// Record that one step is behind the user. Called as each screen is left.
#[tauri::command]
fn trader_onboarding_step(
    state: State<'_, AppState>,
    step: String,
) -> Result<Vec<String>, String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    note_step(&conn, &step)
}

/// Mark onboarding finished. Called once, when the last step is left.
#[tauri::command]
fn trader_onboarding_done(state: State<'_, AppState>) -> Result<(), String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_setting(&conn, "onboarding_done", "1").map_err(|e| e.to_string())
}

/// Decide the flag once, at the first start that has it missing.
///
/// Someone who was already using the app has a wallet and a password and has
/// never seen this wizard; sending them through it would be a regression for a
/// bookkeeping change. They are recognised by having both, which is exactly the
/// state the last step leaves behind, and recorded as done. Everyone else —
/// including a genuinely fresh install, where neither exists — is recorded as
/// not done and starts at step one.
fn settle_onboarding(conn: &Connection) {
    if !db::get_setting(conn, "onboarding_done", "").is_empty() {
        return;
    }
    let _ = vault::ensure_schema(conn);
    let existing = vault::is_set(conn)
        && !vaultkey::stored_address(conn).unwrap_or_default().is_empty();
    let _ = db::set_setting(conn, "onboarding_done", if existing { "1" } else { "0" });
    if existing {
        // Finished, by a version that had no steps to record. Saying so keeps
        // the progress bar honest if they ever open setup again.
        let _ = db::set_setting(
            conn,
            "onboarding_steps",
            "password,wallet,rpc,limits,ai",
        );
    }
}


// --- the kill switch ------------------------------------------------------
//
// A file, so it works when the app does not. See halt.rs.

#[tauri::command]
fn trader_halt_status(state: State<'_, AppState>) -> halt::Status {
    halt::status(&state.app_data)
}

#[tauri::command]
fn trader_halt(state: State<'_, AppState>, reason: String) -> Result<(), String> {
    halt::trip(&state.app_data, "user", &reason)?;
    let _ = ledger::append(
        &state.app_data,
        "halt",
        json!({ "by": "user", "reason": reason }),
        chrono::Utc::now().timestamp(),
    );
    Ok(())
}

#[tauri::command]
fn trader_resume(state: State<'_, AppState>, password: String) -> Result<(), String> {
    // The same gate as Mission control's resume: clearing the kill switch
    // lets every Live agent trade again.
    require_password(&state, &password)?;
    halt::clear(&state.app_data)?;
    let _ = ledger::append(
        &state.app_data,
        "resume",
        json!({ "by": "user" }),
        chrono::Utc::now().timestamp(),
    );
    Ok(())
}

// --- the tamper-evident log ----------------------------------------------

#[tauri::command]
fn trader_ledger_verify(state: State<'_, AppState>) -> ledger::Integrity {
    ledger::verify(&state.app_data)
}

#[tauri::command]
fn trader_ledger_recent(state: State<'_, AppState>, limit: Option<usize>) -> Vec<ledger::Record> {
    ledger::recent(&state.app_data, limit.unwrap_or(50))
}


/// Authorise this device with OpenRouter — no key to paste.
///
/// The one provider of the three that offers this. OpenAI and Anthropic
/// authenticate with keys and publish no OAuth flow a third-party desktop app
/// can use, so for those the honest path remains a key from their console.
/// OpenRouter reaches Claude and GPT through one authorisation, which is why
/// it is the button rather than a fourth key box.
///
/// The key it returns is verified before it is stored, the same as a pasted
/// one — an authorisation that succeeds and a key that works are two facts.
#[tauri::command]
async fn trader_connect_openrouter(
    state: State<'_, AppState>,
    model: Option<String>,
) -> Result<String, String> {
    let model = model.unwrap_or_default();
    let key = aiauth::openrouter().await?;

    // Which free model exists is a question for OpenRouter, not for a constant
    // in this file. The one that was written down here stopped being free, and
    // the app reported a refused key for an account that was fine.
    let model = if model.is_empty() {
        cloud::free_openrouter_model(&key).await.unwrap_or_default()
    } else {
        model
    };
    let msg = cloud::verify("openrouter", &key, &model).await?;
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_ai_key(&conn, "openrouter", &key, &model).map_err(|e| e.to_string())?;
    Ok(msg)
}

/// Change which model a connected provider uses.
///
/// Verified against the stored key first: a model name that account cannot
/// afford, or does not exist, should fail here rather than at the moment
/// someone asks a question.
#[tauri::command]
async fn trader_set_ai_model(
    state: State<'_, AppState>,
    provider: String,
    model: String,
) -> Result<String, String> {
    let key = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::get_ai_key(&conn, &provider)
            .map(|(key, _)| key)
            .ok_or_else(|| format!("{provider} is not connected."))?
    };
    let msg = cloud::verify(&provider, &key, &model).await?;
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_ai_key(&conn, &provider, &key, &model).map_err(|e| e.to_string())?;
    Ok(msg)
}

/// Models this provider offers, for the picker.
#[tauri::command]
fn trader_ai_models(provider: String) -> Vec<(String, String)> {
    cloud::models(&provider)
        .iter()
        .map(|(id, blurb)| (id.to_string(), blurb.to_string()))
        .collect()
}

/// Connect a cloud provider, only if the key actually works.
///
/// `set_ai_key` stores whatever it is given, so a typo became a provider that
/// reported itself connected and failed at the moment of a trade. This makes
/// one cheap call first and stores nothing if it is refused.
#[tauri::command]
async fn trader_connect_ai(
    state: State<'_, AppState>,
    provider: String,
    api_key: String,
    model: String,
) -> Result<String, String> {
    let msg = cloud::verify(&provider, &api_key, &model).await?;
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_ai_key(&conn, &provider, &api_key, &model).map_err(|e| e.to_string())?;
    // A key the person just connected is the AI they want answering: make it
    // the active one, so nothing falls back to a local model instead.
    db::set_setting(&conn, "cloud_provider", &provider).map_err(|e| e.to_string())?;
    db::set_setting(&conn, "ai_local_chosen", "0").map_err(|e| e.to_string())?;
    Ok(msg)
}

/// The documents, with the hash of each as it will be shown.
#[tauri::command]
fn legal_documents() -> Vec<legal::Document> {
    legal::documents()
}

/// Whether the versions on this build have been accepted on this machine.
#[tauri::command]
fn legal_state(state: State<'_, AppState>) -> legal::Acceptance {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    legal::state(&conn)
}

/// Every acceptance recorded on this machine, newest first.
///
/// Shown to the user rather than only kept. A consent record they cannot read
/// is one they have to take on trust, which is the opposite of the point.
#[tauri::command]
fn legal_history(state: State<'_, AppState>) -> Vec<legal::Entry> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    legal::history(&conn)
}

/// Record the acceptance.
///
/// The versions and hashes come from this build, not from the caller. A
/// front end that could name the version it was agreeing to could name one
/// the user never saw, and the record exists precisely to be trustworthy
/// about that.
#[tauri::command]
fn legal_accept(state: State<'_, AppState>) -> Result<(), String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    legal::accept(&conn, chrono::Utc::now().timestamp())?;
    // Recorded as a step too, so the two records cannot disagree about whether
    // the terms screen has been dealt with. Without this, somebody who
    // accepted through the standalone screen still has no "terms" in their
    // step list, and anything that reads that list concludes their setup is
    // unfinished.
    let _ = note_step(&conn, "terms");
    let _ = ledger::append(
        &state.app_data,
        "legal_accepted",
        json!({
            "terms": legal::TERMS_VERSION,
            "privacy": legal::PRIVACY_VERSION,
            "terms_sha256": legal::digest(legal::TERMS),
            "privacy_sha256": legal::digest(legal::PRIVACY),
        }),
        chrono::Utc::now().timestamp(),
    );
    Ok(())
}

/// Declining ends the session rather than dropping the user into the app.
///
/// Nothing is created and nothing is written: there is no wallet, no password
/// and no acceptance record, so the next launch starts from the cover exactly
/// as this one did.
#[tauri::command]
fn legal_decline(app: AppHandle) {
    app.exit(0);
}

/// Shrink the setup window to the step that is on screen.
///
/// The window was one size for every step, chosen for the tallest. The
/// connection step is a title, two options and a button — about 380 pixels of
/// content in an 880 pixel window, sitting in the middle of five hundred
/// pixels of black. The card was not the problem; the box around it was.
///
/// Takes CSS pixels and applies the monitor's scale itself, because the
/// caller measures in the units it lays out in and has no business knowing
/// about device pixels.
#[tauri::command]
fn setup_fit(app: AppHandle, width: Option<f64>, height: f64) -> Result<(), String> {
    use tauri::{PhysicalPosition, PhysicalSize};
    let dock = app.get_webview_window("dock").ok_or("dock window missing")?;
    let Ok(Some(monitor)) = dock.primary_monitor() else {
        return Ok(());
    };
    let screen = monitor.size();
    let scale = monitor.scale_factor();

    let want = ((height * scale) as u32)
        .clamp(
            (420.0 * scale) as u32,
            screen.height.saturating_sub((120.0 * scale) as u32),
        );
    let Ok(current) = dock.outer_size() else {
        return Ok(());
    };
    // A declared width, never a measured one. The card is `width: 100%` under
    // a cap, so a window sized to what the card currently measures would make
    // the card narrower, which would measure smaller, which would shrink the
    // window again — all the way down. Each screen names its own cap instead.
    let want_w = width
        .map(|w| {
            ((w * scale) as u32).clamp(
                (420.0 * scale) as u32,
                screen.width.saturating_sub((80.0 * scale) as u32),
            )
        })
        .unwrap_or(current.width);

    // A window resize reflows the page, which measures again. Without a floor
    // under "changed enough to act on", a one pixel rounding difference is a
    // resize, which is another measurement, which is another resize.
    if current.height.abs_diff(want) < (8.0 * scale) as u32
        && current.width.abs_diff(want_w) < (8.0 * scale) as u32
    {
        return Ok(());
    }

    let _ = dock.set_size(PhysicalSize::new(want_w, want));
    // Kept centred. Growing from a fixed top-left walks the window down and
    // across the screen a step at a time until the buttons are off the edge.
    let x = ((screen.width.saturating_sub(want_w)) / 2) as i32;
    let y = ((screen.height.saturating_sub(want)) / 2) as i32;
    let _ = dock.set_position(PhysicalPosition::new(x, y));
    Ok(())
}

/// Where the user actually is in setting this up.
///
/// Derived from real state rather than from a "seen the tour" flag. A flag
/// says someone clicked through; this says whether the app can price a chain,
/// reach a model, and sign a transaction — which is what the steps are for.
#[derive(serde::Serialize)]
struct SetupProgress {
    /// A cloud provider with a key, if any.
    cloud_providers: Vec<String>,
    /// The model the active provider is set to, so it can be changed.
    model: String,
    /// A local model is installed and answering.
    local_ready: bool,
    local_model: String,
    /// The provider that will actually answer, and a sentence saying so.
    ///
    /// "Which AI is working" was genuinely ambiguous: the setting listed four
    /// options and the answer depended on a checkbox in the chat composer.
    /// One selection, reported here, is the fix.
    active_ai: String,
    active_ai_label: String,
}

#[tauri::command]
async fn trader_setup_progress(state: State<'_, AppState>) -> Result<SetupProgress, String> {
    let (cloud_providers, local_model) = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let providers = db::providers_with_keys(&conn);
        let model = db::get_setting(&conn, "chat_model", ollama::DEFAULT_CHAT_MODEL);
        (providers, model)
    };

    // Asked of the process rather than of a setting. A model recorded as
    // installed and a model that answers are different facts, and only the
    // second one is worth anything to someone about to rely on it.
    //
    // Both halves, because either alone lies. Ollama running with nothing
    // pulled offered "Local — qwen3:4b" as though it would answer, and the
    // first question got a download instead of a reply.
    let local_ready = state.ollama.is_running().await
        && state.ollama.list_models().await.iter().any(|m| m.starts_with(&local_model));

    // Chosen provider first; if none is chosen, any with a key; else local.
    let chosen = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::get_setting(&conn, "cloud_provider", "")
    };
    let active_ai = if !chosen.is_empty() && cloud_providers.contains(&chosen) {
        chosen
    } else {
        String::new()
    };
    let active_ai_label = if active_ai.is_empty() {
        if local_ready {
            format!("{local_model}, on this machine")
        } else {
            "none — nothing can answer yet".into()
        }
    } else {
        let model = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            db::get_ai_key(&conn, &active_ai).map(|(_, m)| m).unwrap_or_default()
        };
        let model = if model.is_empty() { cloud::default_model(&active_ai).to_string() } else { model };
        format!("{} · {model}", cloud::label(&active_ai))
    };

    let model = if active_ai.is_empty() {
        local_model.clone()
    } else {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let m = db::get_ai_key(&conn, &active_ai).map(|(_, m)| m).unwrap_or_default();
        if m.is_empty() { cloud::default_model(&active_ai).to_string() } else { m }
    };

    Ok(SetupProgress {
        cloud_providers,
        model,
        local_ready,
        local_model,
        active_ai,
        active_ai_label,
    })
}


/// Look for a new version, and say what was found.
///
/// Every update is verified against the public key baked into this build
/// before a byte of it runs. That is the part worth having: an update channel
/// nobody can forge matters more than an installer Windows recognises, because
/// a forged update runs with everything this app can reach — including the
/// wallet.
///
/// Deliberate rather than automatic. An app that reaches out on every launch is
/// an app that phones home on every launch.
#[tauri::command]
async fn trader_check_update(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| e.to_string())?;
    match updater.check().await {
        Ok(Some(update)) => Ok(Some(update.version)),
        Ok(None) => Ok(None),
        Err(e) => Err(format!("Could not check for updates: {e}")),
    }
}

/// Download the newer version, verify it, install it and restart.
///
/// Checks again rather than trusting a version the screen remembered, so what
/// gets installed is whatever the release host offers now, and it is only
/// installed if its signature matches the key built into this app. Asked for
/// by the user, never started by the app.
#[tauri::command]
async fn trader_install_update(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| e.to_string())?;
    let update = updater
        .check()
        .await
        .map_err(|e| format!("Could not check for updates: {e}"))?
        .ok_or_else(|| "BotBun is already up to date.".to_string())?;
    let _ = ledger::append(
        &state.app_data,
        "update_install",
        json!({ "from": update.current_version, "to": update.version }),
        chrono::Utc::now().timestamp(),
    );
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| format!("The update could not be installed: {e}"))?;
    app.restart();
}

/// Is anything trading on its own right now?
///
/// This decides whether the wallet may be locked when the window is put away,
/// and it is the reason the idle lock is gone. A locked wallet cannot sign, so
/// a sweep that finds a stop breached calls the signer, is told the wallet is
/// locked, and the level is spent on nothing. An app that lives minimised in a
/// tray would have done that to every stop the user set.
///
/// So: armed exits or a running strategy means the key stays in memory, and
/// the spend limits are what bound it. Nothing armed means there is nothing to
/// sign for, and putting the window away locks it.
fn something_is_armed(conn: &Connection) -> bool {
    if engine_needs_the_book(conn) {
        return true;
    }
    legacy_exits_armed(conn) > 0
}

/// Stop-loss / target rows left by the removed token-trading engine (table
/// `exits` in botbun.db). Nothing watches them any more, but they still count
/// as "armed" so the lock-on-leaving and quit checks behave exactly as before
/// on installs that have any. A missing table is none.
fn legacy_exits_armed(conn: &Connection) -> usize {
    conn.query_row("SELECT COUNT(*) FROM exits", [], |r| r.get::<_, i64>(0))
        .map(|n| n.max(0) as usize)
        .unwrap_or(0)
}

/// Lock the wallet because the window was put away, if that is safe to do.
///
/// Refused while onboarding is unfinished: setup asks for the password at step
/// one and needs it again at the limits step, and a lock in between throws the
/// user back to a prompt with everything they typed gone. That happened, and it
/// read as the app restarting itself.
fn lock_on_leaving(app: &AppHandle) {
    let state: State<'_, AppState> = app.state();
    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        if db::get_setting(&conn, "onboarding_done", "0") != "1" {
            return;
        }
        if something_is_armed(&conn) {
            return;
        }
    }
    let mut u = state.unlocked.lock().unwrap_or_else(|e| e.into_inner());
    if u.is_some() {
        if let Some(k) = u.as_mut() {
            k.zeroize();
        }
        *u = None;
        let _ = app.emit("trader-locked", ());
    }
}

// ---------------------------------------------------------------- auto-lock

/// When someone last used a window (unix seconds): moving the mouse, typing,
/// scrolling. Reported by the windows (`trader_user_here`), at most every 30 s.
static LAST_ACTIVITY: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
/// Minutes idle before the wallet locks itself; 0 is off.
const AUTO_LOCK_MINUTES: &str = "auto_lock_minutes";
/// Stay unlocked while a Live strategy or a stop-loss still needs to sign.
const AUTO_LOCK_KEEP_ARMED: &str = "auto_lock_keep_armed";
const AUTO_LOCK_DEFAULT: u32 = 15;

fn touch_activity() {
    LAST_ACTIVITY.store(chrono::Utc::now().timestamp(), std::sync::atomic::Ordering::Relaxed);
}

#[tauri::command]
fn trader_user_here() {
    touch_activity();
}

#[derive(Serialize)]
struct AutoLock {
    minutes: u32,
    keep_armed: bool,
}

fn auto_lock_of(conn: &Connection) -> AutoLock {
    AutoLock {
        minutes: db::get_setting(conn, AUTO_LOCK_MINUTES, &AUTO_LOCK_DEFAULT.to_string()).parse().unwrap_or(AUTO_LOCK_DEFAULT),
        keep_armed: db::get_setting(conn, AUTO_LOCK_KEEP_ARMED, "1") == "1",
    }
}

#[tauri::command]
fn trader_auto_lock(state: State<'_, AppState>) -> AutoLock {
    auto_lock_of(&state.db.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Set the idle auto-lock. Loosening it (off, longer, or staying unlocked for
/// a running strategy) takes the password; tightening never does.
#[tauri::command]
fn trader_set_auto_lock(state: State<'_, AppState>, minutes: u32, keep_armed: bool, password: String) -> Result<AutoLock, String> {
    let minutes = minutes.min(24 * 60);
    let cur = trader_auto_lock(state.clone());
    let looser = (minutes == 0 && cur.minutes != 0)
        || (minutes > cur.minutes && cur.minutes != 0)
        || (keep_armed && !cur.keep_armed);
    if looser {
        require_password(&state, &password)?;
    }
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_setting(&conn, AUTO_LOCK_MINUTES, &minutes.to_string()).map_err(|e| e.to_string())?;
    db::set_setting(&conn, AUTO_LOCK_KEEP_ARMED, if keep_armed { "1" } else { "0" }).map_err(|e| e.to_string())?;
    let _ = ledger::append(
        &state.app_data,
        "auto_lock",
        json!({ "minutes": minutes, "keep_armed": keep_armed }),
        chrono::Utc::now().timestamp(),
    );
    Ok(auto_lock_of(&conn))
}

/// Lock the wallet once nobody has used a window for the set minutes. The
/// key leaves memory, so another program on this machine has nothing to read
/// out of it while the user is away. With "stay unlocked while armed" on, a
/// Live strategy or a stop that still has to sign keeps it open.
/// The app password lock and its idle auto-lock stay on in BotBun (the
/// user, 2026-11-28); agents on Hyperliquid keep running while it is locked.
const BOTBUN_NO_VAULT_LOCK: bool = false;

fn auto_lock_tick(app: &AppHandle) {
    if BOTBUN_NO_VAULT_LOCK {
        return;
    }
    let state: State<'_, AppState> = app.state();
    let now = chrono::Utc::now().timestamp();
    let (cfg, configured, onboarded, armed) = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        (
            auto_lock_of(&conn),
            vault::is_set(&conn),
            db::get_setting(&conn, "onboarding_done", "0") == "1",
            something_is_armed(&conn),
        )
    };
    if !configured || !onboarded || cfg.minutes == 0 {
        return;
    }
    let last = LAST_ACTIVITY.load(std::sync::atomic::Ordering::Relaxed);
    if last == 0 {
        touch_activity();
        return;
    }
    if now - last < i64::from(cfg.minutes) * 60 || (cfg.keep_armed && armed) {
        return;
    }
    let mut u = state.unlocked.lock().unwrap_or_else(|e| e.into_inner());
    if u.is_some() {
        if let Some(k) = u.as_mut() {
            k.zeroize();
        }
        *u = None;
        drop(u);
        let _ = app.emit("trader-locked", ());
        let _ = ledger::append(&state.app_data, "auto_locked", json!({ "idle_minutes": cfg.minutes }), now);
    }
}

#[derive(Serialize)]
struct LockState {
    /// Whether a password has ever been set.
    configured: bool,
    unlocked: bool,
}

#[tauri::command]
fn trader_lock_state(state: State<'_, AppState>) -> LockState {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    let _ = vault::ensure_schema(&conn);
    LockState {
        configured: vault::is_set(&conn),
        unlocked: state.unlocked.lock().unwrap_or_else(|e| e.into_inner()).is_some(),
    }
}

/// Set or change the password that guards the wallet.
///
/// Re-wraps the existing key rather than making a new one, so setting a
/// password does not change the address anyone has already funded. Changing it
/// needs the old one — otherwise the password is a lock whose key is being
/// inside the house.
#[tauri::command]
fn trader_set_password(
    state: State<'_, AppState>,
    current: Option<String>,
    password: String,
) -> Result<String, String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    vault::ensure_schema(&conn).map_err(|e| e.to_string())?;

    let secret = if vault::is_set(&conn) {
        let current = current.unwrap_or_default();
        vault::unwrap_secret(&current, &vault::load(&conn)?)?
    } else if !vaultkey::exists(&conn) {
        // BotBun: no token wallet on this install, so the password locks
        // the app itself. It wraps a random secret whose only job is to prove
        // the password on unlock (the user, 2026-12-01).
        let mut b = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
        let s = hex::encode(b);
        b.zeroize();
        s
    } else {
        // First time: the key is still under DPAPI alone.
        vaultkey::dpapi_hex(&conn)?
    };

    let wrapped_address = vaultkey::signer_from_hex(&secret)?.address().to_string();
    let blob = vault::wrap(&password, secret)?;
    vault::store(&conn, &blob).map_err(|e| e.to_string())?;
    // Now the vault is the only copy - but only once it is certain the vault
    // holds this wallet's key, or the address people fund would be one no
    // key here can sign for.
    if vaultkey::stored_address(&conn).is_some_and(|a| a.eq_ignore_ascii_case(&wrapped_address)) {
        vaultkey::drop_dpapi_copy(&conn)?;
    }
    let _ = ledger::append(
        &state.app_data,
        "password_set",
        json!({ "changed": true }),
        chrono::Utc::now().timestamp(),
    );

    // Setting a password does not leave the wallet open. Whoever set it can
    // type it, and an unlocked session that arrives for free is a session
    // nobody chose to open.
    *state.unlocked.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok("Password set.".into())
}

#[tauri::command]
fn trader_unlock(state: State<'_, AppState>, password: String) -> Result<(), String> {
    let key = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        vault::unwrap_secret(&password, &vault::load(&conn)?)?
    };
    // Checked before it is held: a key that cannot make a signer is not one.
    let unlocked_address = vaultkey::signer_from_hex(&key)?.address().to_string();
    // A password set before the vault became the only copy left the DPAPI one
    // behind. Removed here, on proof that the vault holds this wallet's key.
    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        if vaultkey::stored_address(&conn).is_some_and(|a| a.eq_ignore_ascii_case(&unlocked_address)) {
            let _ = vaultkey::drop_dpapi_copy(&conn);
        }
    }
    *state.unlocked.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
    touch_activity();
    Ok(())
}

#[tauri::command]
fn trader_lock(state: State<'_, AppState>) {
    let mut u = state.unlocked.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = u.as_mut() {
        k.zeroize();
    }
    *u = None;
}


/// Proof of intent for a setting that loosens a safety control.
fn require_password(state: &AppState, password: &str) -> Result<(), String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    if !vault::is_set(&conn) {
        return Ok(());
    }
    vault::verify(&conn, password)
}

/// Start of an error that asks the window for the app password. `src/invoke.ts`
/// sees it, shows the password box with the rest of the text, and sends the
/// same command again with `appPassword`.
pub(crate) const NEED_PASSWORD: &str = "BOTBUN_PASSWORD:";

/// The password gate for Hyperliquid actions that put more money at risk
/// (mainnet go-live, raising mainnet limits or leverage, a new trading key, a
/// different account, lifting the kill switch). No password set = nothing to
/// ask, as with `require_password`. The phone link runs its own approval and
/// does not come through here.
pub(crate) fn hl_require_password(app: &AppHandle, password: Option<&str>, why: &str) -> Result<(), String> {
    let state: State<'_, AppState> = app.state();
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    if !vault::is_set(&conn) {
        return Ok(());
    }
    match password.filter(|p| !p.is_empty()) {
        None => Err(format!("{NEED_PASSWORD}{why}")),
        Some(p) => vault::verify(&conn, p).map_err(|_| format!("{NEED_PASSWORD}That password is not right. {why}")),
    }
}

/// Hyperliquid actions from the screens are refused while the app is locked.
/// The lock screen hides the buttons; this makes the lock hold in the backend
/// too. Agents (the sweep) do not come through here and keep trading, and
/// closing trades or cancelling orders never asks.
pub(crate) fn hl_require_unlocked(app: &AppHandle) -> Result<(), String> {
    let state: State<'_, AppState> = app.state();
    let set = vault::is_set(&state.db.lock().unwrap_or_else(|e| e.into_inner()));
    if set && state.unlocked.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        return Err("BotBun is locked. Unlock it with your password first.".into());
    }
    Ok(())
}

#[derive(Serialize)]
struct Activity {
    ts: i64,
    /// Which sort of thing happened, for the icon and the colour.
    kind: String,
    /// The line itself, already phrased.
    what: String,
    /// The supporting figure, where there is one.
    detail: String,
    /// The explorer link, for the entries that touched the chain.
    tx: Option<String>,
}


/// What the app was told to do, as opposed to what the wallet did.
///
/// Settings changes, arming and disarming, the password. All worth keeping —
/// the ledger records them for exactly that reason — but they are not wallet
/// activity, and putting them there hid the trades among them.
#[tauri::command]
/// One ledger record, as a sentence.
///
/// There were two of these: one for the History panel and one for the block of
/// facts the local model reads. Both had a catch-all that printed the record's
/// kind — so a stop-loss that sold a position appeared as the bare word "exit"
/// in the panel, and reached the model the same way, leaving it unable to
/// answer why a position had closed. The same fault twice in two places is the
/// argument for there being one place.
///
/// Returns the headline and the detail. Detail may be empty; the headline may
/// not be, because a row that says nothing is worse than no row.
fn describe_event(kind: &str, p: &serde_json::Value) -> (String, String) {
    let usd = |v: f64| format!("${v:.2}");
    match kind {
        "live_trade" => (
            format!(
                "{} {} {:.6}",
                p["side"].as_str().unwrap_or("traded"),
                p["symbol"].as_str().unwrap_or(""),
                p["qty"].as_f64().unwrap_or(0.0)
            ),
            p["tx"].as_str().unwrap_or("").to_string(),
        ),
        "withdraw" | "sweep" => (
            format!(
                "sent {} to {}",
                p["amount"].as_f64().unwrap_or(0.0),
                p["to"].as_str().unwrap_or("")
            ),
            String::new(),
        ),
        "live_trading" => (
            if p["enabled"].as_bool().unwrap_or(false) {
                "Live trading armed"
            } else {
                "Live trading switched off"
            }
            .to_string(),
            p["chain"].as_str().unwrap_or("").to_string(),
        ),
        "caps" => (
            "Spend limits changed".into(),
            format!(
                "{} a trade, {} a day, {} a week",
                usd(p["per_trade_usd"].as_f64().unwrap_or(0.0)),
                usd(p["daily_usd"].as_f64().unwrap_or(0.0)),
                usd(p["weekly_usd"].as_f64().unwrap_or(0.0))
            ),
        ),
        // This was appearing as the bare word "prefs", which is the name of a
        // database row and not a sentence.
        "prefs" => (
            "Trading preferences changed".into(),
            format!(
                "{:.2}% slippage, confirmation {}",
                p["slippage_bps"].as_f64().unwrap_or(0.0) / 100.0,
                if p["one_click"].as_bool().unwrap_or(false) { "off" } else { "on" }
            ),
        ),
        "password_set" => ("Wallet password set".into(), String::new()),
        "halt" => ("Trading halted".into(), p["reason"].as_str().unwrap_or("").to_string()),
        "refusal" => (
            format!("Refused {}", p["symbol"].as_str().unwrap_or("a trade")),
            p["reason"].as_str().unwrap_or("").to_string(),
        ),
        "exit_set" => {
            let stop = p["stop_pct"].as_f64().unwrap_or(0.0);
            let target = p["target_pct"].as_f64().unwrap_or(0.0);
            (
                "Exit levels set".into(),
                match (stop > 0.0, target > 0.0) {
                    (true, true) => format!("sell at -{stop}% or +{target}%"),
                    (true, false) => format!("sell at -{stop}%"),
                    (false, true) => format!("sell at +{target}%"),
                    (false, false) => "no levels".into(),
                },
            )
        }
        "exit_cleared" => ("Exit levels removed".into(), String::new()),
        "exit" => {
            let sym = p["symbol"].as_str().unwrap_or("a position");
            let level = p["level"].as_str().unwrap_or("a level");
            let change = p["change_pct"].as_f64().unwrap_or(0.0);
            // Whether it actually sold is the whole of what this row is for. A
            // stop that fired and did not fill is not a stop that worked, and
            // the difference is the difference between holding and not.
            (
                if p["filled"].as_bool().unwrap_or(false) {
                    format!("Sold {sym} on {level}")
                } else {
                    format!("{sym} {level} fired but did not fill")
                },
                format!(
                    "{change:+.2}% against entry, at ${}",
                    p["mark"].as_f64().unwrap_or(0.0)
                ),
            )
        }
        other => (other.replace('_', " "), String::new()),
    }
}

/// Everything that happened, newest first.
///
/// This filtered out the on-chain kinds — trades, withdrawals, sweeps — on the
/// grounds that the portfolio's Activity tab covers those and the two answer
/// different questions. That split is still true of the two screens, but it
/// made this one useless as the thing the bell opens: a stop-loss firing
/// appeared with no sale beneath it, so the record showed a decision and not
/// its consequence, which is the half anyone actually wants to see.
///
/// A trade keeps its transaction hash so the row can be opened on the
/// explorer; a setting has none, and that is how the two are told apart.
#[tauri::command]
fn trader_app_history(state: State<'_, AppState>, limit: Option<usize>) -> Vec<Activity> {
    const ON_CHAIN: [&str; 4] = ["live_trade", "withdraw", "sweep", "manual"];

    ledger::recent(&state.app_data, 300)
        .into_iter()
        .take(limit.unwrap_or(60))
        .map(|r| {
            let on_chain = ON_CHAIN.contains(&r.kind.as_str());
            let (what, detail) = describe_event(&r.kind, &r.payload);
            let tx = r.payload["tx"].as_str().map(|s| s.to_string());
            Activity {
                ts: r.ts,
                kind: if on_chain { "chain".into() } else { "setting".into() },
                what,
                // The hash is the detail for a trade and reads as noise in a
                // list; it belongs on the link, not in the sentence.
                detail: if on_chain { String::new() } else { detail },
                tx,
            }
        })
        .collect()
}


/// Does the engine need the book even though nobody is watching?
///
/// The strategy sweep keeps running while the window is minimised, and it
/// decides whether to exit from these positions. Suspending reconciliation
/// purely on visibility would leave it acting on a book that has stopped being
/// corrected — the exact failure the background pass exists to prevent. So
/// "nobody is looking" is only permission to stop when nothing is trading
/// either.
fn engine_needs_the_book(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM strategies WHERE running = 1",
        [],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
        > 0
}


/// Install the local model, from wherever the user is standing.
///
/// The one AI option with no key at all: nothing is pasted, nothing is stored,
/// and so nothing can leak. That makes it the option worth making easy — a
/// panel that reports "Local — not installed" and offers no way to change it
/// is a dead end at the exact moment someone has decided they want it.
///
/// Only the chat model is pulled. An embedding model is deliberately not
/// fetched alongside it: nothing on the trading path retrieves documents, and
/// pulling one doubles the download for a file that is never opened.
///
/// Safe to call when things are already in place — each step checks first, so
/// this is also the "try again" button after a download fails halfway.
#[tauri::command]
async fn trader_install_local_ai(
    app: AppHandle,
    state: State<'_, AppState>,
    // Which one to install. Omitted means the one already chosen, which is
    // what the plain "install local AI" button has always meant.
    model: Option<String>,
    // Remove whatever was answering before, once the new one is ready.
    // Only ever after: see below.
    remove_old: Option<bool>,
) -> Result<String, String> {
    let previous = chat_model(&state);
    let chosen = model.as_deref().filter(|m| !m.is_empty()).unwrap_or(&previous).to_string();

    let Some(entry) = ollama::CATALOG.iter().find(|m| m.name == chosen) else {
        return Err(format!("{chosen} is not a model this app knows how to install."));
    };

    setup::install_ollama(&app).await?;
    state.ollama.ensure_running().await?;

    let installed = state.ollama.list_models().await;
    let have = |name: &str| installed.iter().any(|m| m.starts_with(name));

    // Already downloaded: switching is free and instant, and nothing is
    // removed. Keeping both costs disk and nothing else, and it means changing
    // your mind back does not mean downloading again.
    if have(&chosen) {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::set_setting(&conn, "chat_model", &chosen).map_err(|e| e.to_string())?;
        return Ok(if chosen == previous {
            format!("{chosen} is ready.")
        } else {
            format!("{chosen} is answering now. {previous} is still installed.")
        });
    }

    // Checked before the download rather than discovered four gigabytes in,
    // where the failure arrives as a write error and reads like a bug. The old
    // model is still on disk at this point and is counted as taking its space,
    // because it is: it is not removed until the new one works.
    let free = ollama::hardware().free_disk_gb;
    if (entry.download_gb.ceil() as u64) > free {
        return Err(format!(
            "{chosen} needs {:.1} GB and {} has only {free} GB free. Pick a \
             smaller model, clear some space, or put the models on another \
             drive — \"Change where models are stored\", just below.",
            entry.download_gb,
            ollama::model_store().display()
        ));
    }

    // `chat_model` is deliberately NOT moved to the new model here. Until the
    // download finishes there is nothing at the other end of that name, and an
    // app pointed at a model that does not exist has no AI at all — which is a
    // strange thing to do to someone who had a working one a moment ago.
    //
    // Progress arrives as `pull-progress` events; a multi-gigabyte download
    // with no sign of movement reads as a hang.
    //
    // Stopping is not failing. It comes back through the same `Result`, so
    // without this the user's own cancel is shown to them in red as though
    // something had gone wrong.
    if let Err(e) = state.ollama.pull(&chosen, &app).await {
        if e == ollama::PULL_CANCELLED {
            return Ok(if have(&previous) {
                format!(
                    "Download stopped. {previous} is still answering, and what was \
                     already fetched is kept — installing again picks up where this left off."
                )
            } else {
                "Download stopped. What was already fetched is kept, so installing \
                 again picks up where this left off."
                    .into()
            });
        }
        return Err(e);
    }

    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::set_setting(&conn, "chat_model", &chosen).map_err(|e| e.to_string())?;
    }

    // Now, and only now. The old one answered every question up to this line.
    //
    // Gated on the catalogue as well as the flag: `chat_model` can name
    // something the user pulled themselves, and reclaiming disk is not a good
    // enough reason to delete a model this app did not put there.
    if remove_old.unwrap_or(false)
        && previous != chosen
        && have(&previous)
        && ollama::CATALOG.iter().any(|m| m.name == previous)
    {
        return Ok(match state.ollama.delete_model(&previous).await {
            Ok(()) => format!("{chosen} is answering now, and {previous} has been removed."),
            // Not an error. The thing that was asked for happened.
            Err(_) => format!("{chosen} is answering now. {previous} could not be removed."),
        });
    }

    Ok(format!("{chosen} is ready. It answers on this machine, with no key."))
}

#[derive(Serialize)]
struct Drive {
    /// "C:\\" on Windows, "/" elsewhere.
    root: String,
    label: String,
    free_gb: u64,
    total_gb: u64,
    /// Where models would go on this drive.
    suggested: String,
    current: bool,
}

#[derive(Serialize)]
struct ModelStore {
    /// Where Ollama is being told to keep weights.
    dir: String,
    /// How much is there now.
    size_gb: f32,
    /// True when `OLLAMA_MODELS` is set but the weights are somewhere else —
    /// which happens when something started Ollama before the variable existed.
    mismatched: bool,
    /// Where they actually are, when that differs.
    actual_dir: String,
    drives: Vec<Drive>,
}

/// Where the downloaded models live, and where else they could.
///
/// Asked for because a 240 GB drive at ninety percent full is a bad place to
/// put five gigabytes of weights, and the machine had two emptier drives
/// sitting beside it.
#[tauri::command]
fn trader_model_store() -> Result<ModelStore, String> {
    use sysinfo::Disks;

    let dir = ollama::model_store();
    let default_dir = {
        let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
        std::path::PathBuf::from(home).join(".ollama").join("models")
    };

    // Configured one way, holding weights another. Worth saying out loud: the
    // symptom is a drive filling up that the settings insist is not in use.
    let here = ollama::dir_size(&dir);
    let there = if dir == default_dir { 0 } else { ollama::dir_size(&default_dir) };
    let mismatched = here == 0 && there > 0;

    let disks = Disks::new_with_refreshed_list();
    let mut drives: Vec<Drive> = Vec::new();
    for d in disks.list() {
        let root = d.mount_point().to_string_lossy().to_string();
        if drives.iter().any(|x| x.root == root) {
            continue;
        }
        let suggested = d.mount_point().join("ollama").join("models");
        drives.push(Drive {
            current: dir.starts_with(d.mount_point()),
            root,
            label: d.name().to_string_lossy().to_string(),
            free_gb: d.available_space() / 1_073_741_824,
            total_gb: d.total_space() / 1_073_741_824,
            suggested: suggested.to_string_lossy().to_string(),
        });
    }
    drives.sort_by(|a, b| b.free_gb.cmp(&a.free_gb));

    Ok(ModelStore {
        dir: dir.to_string_lossy().to_string(),
        size_gb: (if mismatched { there } else { here }) as f32 / 1_073_741_824.0,
        mismatched,
        actual_dir: if mismatched { default_dir.to_string_lossy().to_string() } else { String::new() },
        drives,
    })
}

/// Put the models somewhere else.
///
/// Three things have to agree or the change does not stick: the variable this
/// process passes when it starts the server, the one Windows hands to the tray
/// app at login, and where the files actually are. Setting only the first is
/// why the machine this was written on had `OLLAMA_MODELS` pointing at one
/// drive and seven gigabytes of weights on another.
#[tauri::command]
async fn trader_set_model_store(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: String,
    // Carry the existing weights across. Without this they are not deleted —
    // they are simply no longer found, which reads as having lost them.
    move_existing: bool,
) -> Result<String, String> {
    let dir = dir.trim();
    if dir.is_empty() {
        return Err("Choose a folder for the models.".into());
    }
    let target = std::path::PathBuf::from(dir);
    let from = ollama::model_store();
    if target == from {
        return Ok("The models are already there.".into());
    }

    std::fs::create_dir_all(&target)
        .map_err(|e| format!("Could not create {}: {e}", target.display()))?;
    // Writable in fact, not merely in theory — a folder on a drive that is
    // read-only or full fails at the first byte of a download otherwise.
    let probe = target.join(".botbun-write-test");
    std::fs::write(&probe, b"x").map_err(|e| format!("Cannot write to {}: {e}", target.display()))?;
    let _ = std::fs::remove_file(&probe);

    let moving = move_existing && from.exists() && ollama::dir_size(&from) > 0;

    // Stopped first. Files cannot be moved out from under a running server,
    // and the new location only takes effect when it next starts.
    state.ollama.stop_local().await?;

    if moving {
        app.emit("setup-progress", serde_json::json!({ "detail": "Moving models..." })).ok();
        let (f, tgt) = (from.clone(), target.clone());
        tauri::async_runtime::spawn_blocking(move || move_dir(&f, &tgt))
            .await
            .map_err(|e| e.to_string())??;
    }

    // For this process, and for every process the user starts hereafter —
    // including the tray app at login, which is what actually starts Ollama
    // most of the time.
    std::env::set_var("OLLAMA_MODELS", &target);
    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::set_setting(&conn, "ollama_models_dir", &target.to_string_lossy())
            .map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("setx")
            .args(["OLLAMA_MODELS", &target.to_string_lossy()])
            .creation_flags(0x08000000)
            .output();
    }

    state.ollama.ensure_running().await?;

    Ok(if moving {
        format!("Models now live in {}, and what was downloaded moved with them.", target.display())
    } else {
        format!(
            "Models will be downloaded to {}. Anything already downloaded stayed where it was.",
            target.display()
        )
    })
}

/// Move a directory tree across drives.
///
/// `rename` handles the same-volume case in one step and fails across volumes,
/// which is the case that matters here — the point of moving is usually to
/// reach a different disk. Copy then remove, and only remove a file once its
/// copy is on the other side.
fn move_dir(from: &std::path::Path, to: &std::path::Path) -> Result<(), String> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_dir(from, to)?;
    // Best effort: the copy is what matters, and refusing to report success
    // because a stale source directory lingers would be unhelpful.
    let _ = std::fs::remove_dir_all(from);
    Ok(())
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let src = entry.path();
        let dst = to.join(entry.file_name());
        match entry.file_type() {
            Ok(ft) if ft.is_dir() => copy_dir(&src, &dst)?,
            Ok(_) => {
                std::fs::copy(&src, &dst)
                    .map_err(|e| format!("Could not copy {}: {e}", src.display()))?;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

/// Remove a model that is not the one answering.
#[tauri::command]
async fn trader_remove_local_model(
    state: State<'_, AppState>,
    model: String,
) -> Result<String, String> {
    if chat_model(&state) == model {
        return Err(format!("{model} is the one answering — switch to another first."));
    }
    state.ollama.delete_model(&model).await?;
    Ok(format!("{model} removed."))
}

/// Stop a model download in progress.
#[tauri::command]
fn trader_cancel_install(state: State<'_, AppState>) -> Result<String, String> {
    state.ollama.cancel_pull();
    Ok("Stopping...".into())
}

/// One model, as the rail needs to show it.
#[derive(Serialize)]
struct LocalModel {
    name: String,
    tier: String,
    blurb: String,
    download_gb: f32,
    needs_ram_gb: u64,
    installed: bool,
    /// "good", "tight" or "too_big" on *this* machine.
    fit: String,
    /// The largest that fits comfortably here.
    recommended: bool,
    /// Whether the whole model sits on the GPU. The speed answer.
    on_gpu: bool,
    /// The one currently set to answer.
    current: bool,
}

#[derive(Serialize)]
struct LocalModels {
    ram_gb: u64,
    free_disk_gb: u64,
    cpu_name: String,
    /// 0 when there is no GPU we can use, and the rail says so.
    vram_gb: u64,
    gpu_name: String,
    models: Vec<LocalModel>,
}

/// Which open models this machine can actually run.
///
/// The catalogue and the hardware check have both existed since before this
/// app was a trading app, and neither was ever shown in the rail — so the only
/// local option on offer was a single hardcoded name, with no indication that
/// anything else existed or that the machine could take more. The point of a
/// local model is not depending on anyone's API, and that is worth very little
/// if the user cannot see which ones are within reach.
#[tauri::command]
async fn trader_local_models(state: State<'_, AppState>) -> Result<LocalModels, String> {
    let hw = ollama::hardware();
    let installed =
        if state.ollama.is_running().await { state.ollama.list_models().await } else { vec![] };
    let current = chat_model(&state);
    let best = ollama::recommended_for(hw.ram_gb, hw.vram_gb);

    Ok(LocalModels {
        ram_gb: hw.ram_gb,
        free_disk_gb: hw.free_disk_gb,
        vram_gb: hw.vram_gb,
        gpu_name: hw.gpu_name.clone(),
        cpu_name: hw.cpu_name,
        models: ollama::CATALOG
            .iter()
            .filter(|m| !m.coding)
            .map(|m| {
                let fit = ollama::fit_for(m.needs_ram_gb, hw.ram_gb);
                LocalModel {
                    name: m.name.to_string(),
                    tier: m.tier.to_string(),
                    blurb: m.blurb.to_string(),
                    download_gb: m.download_gb,
                    needs_ram_gb: m.needs_ram_gb,
                    installed: installed.iter().any(|i| i.starts_with(m.name)),
                    fit: fit.to_string(),
                    // Not merely "the one `recommended_for` named".
                    //
                    // That function ends in `unwrap_or(smallest)`, so on a
                    // machine where nothing fits it returns the smallest model
                    // anyway — and the rail then labelled that row "best fit
                    // here" directly beside "too big for this machine". Both
                    // were being read off the same struct, and they cannot
                    // both be true. A fallback is not a recommendation.
                    recommended: m.name == best && fit != "too_big",
                    on_gpu: ollama::runs_on_gpu(m.vram_gb, hw.vram_gb),
                    current: current == m.name,
                }
            })
            .collect(),
    })
}


/// Choose which AI answers. Empty means the local model.
#[tauri::command]
fn trader_set_active_ai(state: State<'_, AppState>, provider: String) -> Result<String, String> {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    db::set_setting(&conn, "cloud_provider", &provider).map_err(|e| e.to_string())?;
    // Remember that local was chosen on purpose: otherwise a saved API key wins.
    db::set_setting(&conn, "ai_local_chosen", if provider.is_empty() { "1" } else { "0" }).map_err(|e| e.to_string())?;
    Ok(if provider.is_empty() {
        "Using the local model.".into()
    } else {
        format!("Using {}.", cloud::label(&provider))
    })
}


/// The kill switch: trips the halt file, which every trade path checks.
/// Kept with its old name; BotBun's own screens use `hl_halt`. The shell's
/// agent board it also stopped was removed on 2026-12-01, so it is recorded in
/// the ledger instead.
#[tauri::command]
fn team_stop_all(state: State<'_, AppState>) -> Result<(), String> {
    halt::trip(&state.app_data, "user", "Automated trading stopped on Mission control")?;
    let _ = ledger::append(
        &state.app_data,
        "halt",
        json!({ "by": "user", "reason": "Automated trading stopped on Mission control" }),
        chrono::Utc::now().timestamp(),
    );
    Ok(())
}

/// Undo the kill switch. Takes the password when one is set: resuming lets
/// trading happen again, which is loosening a safety control.
#[tauri::command]
fn team_resume_all(state: State<'_, AppState>, password: String) -> Result<(), String> {
    require_password(&state, &password)?;
    halt::clear(&state.app_data)?;
    let _ = ledger::append(
        &state.app_data,
        "resume",
        json!({ "by": "user" }),
        chrono::Utc::now().timestamp(),
    );
    Ok(())
}


#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Before anything opens the database: an upgrade from a build that used
    // the old identifier brings its data along.
    migrate::run();
    tauri::Builder::default()
        // First, so a second launch is turned away before it can build windows
        // or touch the database.
        //
        // Clicking the desktop icon used to start another copy of the app. Two
        // copies share one SQLite file and one wallet, and both run the exit
        // sweep — so a stop-loss crossing is seen twice and sold twice, the
        // second sale going out against a book that has already closed the
        // position. Each copy is behaving correctly on its own reading; there
        // is simply no reading under which two of them are safe.
        .on_page_load(|window, payload| {
            // The full window, once its own page is up: BotBun opens
            // on Mission control, not the rail. The rail is one click away.
            if window.label() == "main"
                && payload.event() == tauri::webview::PageLoadEvent::Finished
            {
                show_main_once(window.app_handle());
            }
        })
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            // A second launch means "show me the app", not "run another one".
            // The full window by default; `--rail` asks for the rail instead.
            if argv.iter().any(|a| a == "--rail") {
                let _ = show_dock(app.clone(), None);
            } else {
                let _ = show_main(app.clone());
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimised"]),
        ))
        // Closing a window never kills BotBun — background reconciliation,
        // reminders and the sleep pass keep running. What it must also never do
        // is leave nothing on screen.
        //
        // It used to hide whichever window was closed. The dock sets
        // `skipTaskbar`, so closing the rail left a running app with no window,
        // no taskbar button, and only a tray icon that Windows files away under
        // the overflow arrow. From the user's side that is indistinguishable
        // from the app having crashed.
        //
        // So closing folds the rail to its sliver on the right edge instead:
        // still there, still reachable, taking thirty pixels. Quitting is the
        // tray's job, and it says so.
        .on_window_event(|window, event| {
            // Minimising counts as leaving. Tauri has no minimise event, so the
            // resize that accompanies it is where the state is read.
            if let tauri::WindowEvent::Resized(_) = event {
                if !window.label().starts_with("web-") && window.is_minimized().unwrap_or(false) {
                    lock_on_leaving(window.app_handle());
                }
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // A page the user opened is an ordinary window: closing it
                // closes it, and nothing else happens.
                //
                // These fell into the catch-all below, which hid the window and
                // then folded the rail to its sliver — so closing a DexScreener
                // chart put the whole app away. With `skipTaskbar` set on the
                // rail there is nothing left on screen at that point, which is
                // indistinguishable from the app having quit, and that is
                // exactly what it was reported as.
                if window.label().starts_with("web-") {
                    return;
                }
                api.prevent_close();
                let app = window.app_handle().clone();
                match window.label() {
                    // BotBun: closing the main window minimises it to the
                    // taskbar. Agents, stop-losses and live reconciliation keep
                    // running; the taskbar button brings it back and the tray's
                    // "Quit BotBun" really quits. No rail or sliver appears.
                    "main" => {
                        let _ = window.minimize();
                        lock_on_leaving(&app);
                    }
                    // The old rail (still used if anything opens it): closing it
                    // hides it and brings the main window back.
                    _ => {
                        let _ = window.hide();
                        let _ = show_main(app);
                    }
                }
            }
        })
        .setup(|app| {
            let dir = app.path().app_data_dir().expect("no app data dir");
            if let Err(e) = hl::init(app.handle(), dir.clone()) {
                eprintln!("BotBun engine did not start: {e}");
            }
            hl::phone::init(app.handle());
            let conn = db::open(&dir).expect("failed to open database");
            // Earlier builds blanked the Windows-only key copy without
            // wiping the bytes. Once, rewrite the file so they are gone.
            if db::get_setting(&conn, "db_scrubbed_v1", "0") != "1" {
                vaultkey::scrub(&conn);
                let _ = db::set_setting(&conn, "db_scrubbed_v1", "1");
            }
            // Decided here, before any window can ask, so the answer is the
            // same on every start rather than a race with the first render.
            settle_onboarding(&conn);
            // Cleared on every start. It is a flag about what is on screen
            // right now, and nothing is on screen yet — left set by a crash
            // during setup, it would silently stop the rail ever remembering
            // where it was put again.
            let _ = db::set_setting(&conn, "dock_in_setup", "0");
            let db = Arc::new(Mutex::new(conn));
            let ollama = Ollama::new();
            let unlocked: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

            // Managed before anything is spawned and before any window can
            // have finished loading: `on_page_load` can fire while this
            // closure is still working, and `state()` panics rather than waits.
            app.manage(AppState {
                db: db.clone(),
                ollama: ollama.clone(),
                unlocked: unlocked.clone(),
                app_data: dir.clone(),
            });

            // The idle auto-lock, checked every 20 seconds.
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                        auto_lock_tick(&handle);
                    }
                });
            }

            // The tray, and it is allowed to fail: an error here must not stop
            // `setup` (the state above is already registered).
            if let Err(e) = build_tray(app) {
                eprintln!("[botbun] no tray icon this session: {e}");
            }

            // Seal any AI key saved before encryption existed — users should
            // not have to re-enter keys to stop being exposed.
            {
                let conn = db.lock().unwrap_or_else(|e| e.into_inner());
                let upgraded = db::upgrade_plaintext_keys(&conn);
                if upgraded > 0 {
                    eprintln!(
                        "[botbun] encrypted {upgraded} API key(s) that were stored as plain text"
                    );
                }
            }

            // The main window shows itself once its page has loaded
            // (`on_page_load`). If that never fires, show it anyway.
            {
                let h = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(8)).await;
                    show_main_once(&h);
                });
            }

            // The local AI: start Ollama shortly after launch, as the app
            // always has (this used to happen on the way to the assistant's
            // memory pass, removed on 2026-12-01). AI-trader agents and the
            // second opinion ask it without starting it themselves.
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                let _ = ollama.ensure_running().await;
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            hl::commands::hl_markets,
            hl::commands::hl_candles,
            hl::commands::hl_check,
            hl::commands::hl_save_agent,
            hl::commands::hl_list_agents,
            hl::commands::hl_set_running,
            hl::commands::hl_delete_agent,
            hl::commands::hl_close_group,
            hl::commands::hl_fills,
            hl::commands::hl_status,
            hl::commands::hl_sources,
            hl::commands::hl_events_all,
            hl::commands::hl_halt,
            hl::commands::hl_live,
            hl::commands::hl_set_check_every,
            hl::commands::hl_set_max_open,
            hl::commands::hl_ai_sources,
            hl::commands::hl_ai_pick_now,
            hl::commands::hl_ai_test,
            hl::commands::hl_ai_log,
            hl::commands::hl_scan_stats,
            hl::commands::hl_scans,
            hl::commands::hl_set_live,
            hl::commands::hl_live_trades,
            hl::commands::hl_live_trade_close,
            hl::commands::hl_live_limits,
            hl::commands::hl_set_live_limits,
            hl::commands::hl_ai_draft,
            hl::commands::hl_limits,
            hl::commands::hl_set_limits,
            hl::commands::hl_live_status,
            hl::commands::hl_live_saved,
            hl::phone::hl_phone_status,
            hl::phone::hl_phone_set_on,
            hl::phone::hl_phone_pair_start,
            hl::phone::hl_phone_pair_cancel,
            hl::phone::hl_phone_answer,
            hl::phone::hl_phone_revoke,
            hl::phone::hl_phone_set_keep_awake,
            hl::phone::hl_phone_log,
            hl::commands::hl_eligibility,
            hl::commands::hl_eligibility_confirm,
            hl::commands::hl_eligibility_withdraw,
            hl::commands::hl_live_set_account,
            hl::commands::hl_live_create_agent,
            hl::commands::hl_live_import_agent,
            hl::commands::hl_live_forget_agent,
            hl::commands::hl_live_markets,
            hl::commands::hl_live_order,
            hl::commands::hl_live_close,
            hl::commands::hl_live_cancel,
            hl::commands::hl_trade_markets,
            hl::commands::hl_spot_balances,
            hl::commands::hl_trade_place,
            hl::commands::hl_trade_cancel,
            hl::commands::hl_twap_cancel,
            hl::commands::hl_hand_max_leverage,
            hl::commands::hl_set_hand_max_leverage,
            hl::commands::hl_live_limits_saved,
            hl::commands::hl_agent_wallet_renew,
            hl::commands::hl_live_usage,
            hl::commands::hl_live_connect_approve,
            hl::commands::hl_builder_status,
            hl::commands::hl_live_recheck,
            hl::commands::hl_builder_approve,
            hl::commands::hl_chart,
            trader_user_here,
            trader_auto_lock,
            trader_set_auto_lock,
            trader_halt_status,
            trader_halt,
            trader_resume,
            trader_ledger_verify,
            trader_ledger_recent,
            trader_setup_progress,
            trader_set_active_ai,
            trader_install_local_ai,
            trader_local_models,
            trader_cancel_install,
            trader_remove_local_model,
            trader_model_store,
            trader_set_model_store,
            trader_app_history,
            trader_lock_state,
            trader_check_update,
            trader_install_update,
            trader_set_password,
            trader_unlock,
            trader_lock,
            trader_ai_models,
            trader_connect_openrouter,
            trader_set_ai_model,
            trader_connect_ai,
            team_stop_all,
            team_resume_all,
            setup_window,
            setup_fit,
            legal_documents,
            legal_state,
            legal_history,
            legal_accept,
            legal_decline,
            setup_minimise,
            trader_onboarding,
            trader_onboarding_step,
            trader_onboarding_done,
            get_status,
            get_setup_state,
            run_first_setup,
            skip_onboarding,
            install_voice,
            setup_models,
            set_chat_model,
            get_model_catalog,
            download_model,
            delete_model,
            get_ai_config,
            set_ai_key,
            remove_ai_key,
            check_sensitive,
            show_main,
            show_dock,
            collapse_dock,
            save_dock_geom,
            pin_dock,
            hide_dock,
            get_autostart,
            set_autostart,
            memory_status,
            replay_onboarding,
            get_cloud_settings,
            set_cloud_settings,
            list_outbound_audit,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}


#[cfg(test)]
mod window_tests {
    use super::fit_to_screen;

    /// The measured case: a rail dragged to x=1414 at 522 wide on a 1920
    /// screen put its right sixteen pixels — and the close button — past the
    /// edge, where nothing can click them.
    #[test]
    fn a_window_nudged_past_the_right_edge_is_pulled_back_on() {
        assert_eq!(fit_to_screen(1414, 0, 522, 1040, 1920, 1080), (1398, 0, 522, 1040));
    }

    #[test]
    fn a_window_already_on_screen_is_left_alone() {
        assert_eq!(fit_to_screen(100, 50, 380, 800, 1920, 1080), (100, 50, 380, 800));
    }

    /// A geometry recorded on a monitor that is no longer attached restores to
    /// coordinates that do not exist.
    #[test]
    fn a_window_on_a_screen_that_is_gone_comes_home() {
        assert_eq!(fit_to_screen(3200, 0, 380, 800, 1920, 1080), (1540, 0, 380, 800));
        assert_eq!(fit_to_screen(-400, -200, 380, 800, 1920, 1080), (0, 0, 380, 800));
    }

    /// Wider than the screen must show its top left. Satisfying the right edge
    /// first would push the drag handle and the wallet off the left, which is
    /// worse than the problem being fixed.
    #[test]
    fn a_window_larger_than_the_screen_shows_its_top_left() {
        assert_eq!(fit_to_screen(500, 500, 4000, 4000, 1920, 1080), (0, 0, 1920, 1080));
    }

    /// Flush against an edge is on screen, not off it.
    #[test]
    fn the_edges_themselves_are_allowed() {
        assert_eq!(fit_to_screen(1540, 280, 380, 800, 1920, 1080), (1540, 280, 380, 800));
        assert_eq!(fit_to_screen(0, 0, 1920, 1080, 1920, 1080), (0, 0, 1920, 1080));
    }
}

#[cfg(test)]
mod edge_tests {
    use super::{edge_x, nearer_edge};

    /// The edge is inferred from where the window was dragged, so somebody who
    /// wants the rail on the left just puts it there.
    #[test]
    fn the_side_it_was_dragged_to_is_the_side_it_belongs_on() {
        assert_eq!(nearer_edge(0, 380, 1920), "left");
        assert_eq!(nearer_edge(1540, 380, 1920), "right");
        assert_eq!(nearer_edge(200, 380, 1920), "left");
        assert_eq!(nearer_edge(1200, 380, 1920), "right");
    }

    /// Measured on the window's centre, not its left corner: a wide rail at
    /// x=800 on a 1920 screen has its middle past halfway and belongs right.
    #[test]
    fn the_centre_decides_not_the_corner() {
        assert_eq!(nearer_edge(800, 400, 1920), "right");
        assert_eq!(nearer_edge(500, 400, 1920), "left");
    }

    /// Dead centre goes right, which is where it has always been. A tie has to
    /// break somewhere and the familiar side is the kinder default.
    #[test]
    fn a_tie_keeps_the_side_it_has_always_had() {
        assert_eq!(nearer_edge(760, 400, 1920), "right");
    }

    #[test]
    fn docking_puts_it_flush_against_the_chosen_edge() {
        assert_eq!(edge_x("left", 380, 1920), 0);
        assert_eq!(edge_x("right", 380, 1920), 1540);
        // The folded sliver, which is the case that jumped across the screen.
        assert_eq!(edge_x("left", 30, 1920), 0);
        assert_eq!(edge_x("right", 30, 1920), 1890);
    }

    /// A window wider than the screen has nowhere to be flush; it must not
    /// produce a negative coordinate.
    #[test]
    fn a_window_wider_than_the_screen_starts_at_zero() {
        assert_eq!(edge_x("right", 4000, 1920), 0);
    }
}

#[cfg(test)]
mod onboarding_record_tests {
    use super::*;

    /// A database with enough schema for the decision to be made.
    fn blank() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .unwrap();
        vaultkey::ensure_schema(&c).unwrap();
        c
    }

    /// A wallet on disk, which is what step two leaves behind.
    fn with_a_wallet(c: &Connection) {
        c.execute(
            "INSERT INTO gas_wallet (id, address, sealed_key, created_at)
             VALUES (1, '0xabc', 'x', '')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn a_fresh_install_starts_at_step_one() {
        let c = blank();
        settle_onboarding(&c);
        assert_eq!(db::get_setting(&c, "onboarding_done", "missing"), "0");
    }

    #[test]
    fn a_wallet_without_a_password_is_a_setup_left_halfway() {
        // The exact state that used to send people past the wizard: the wallet
        // is made at step two, so its existence proves nothing about the rest.
        let c = blank();
        with_a_wallet(&c);
        settle_onboarding(&c);
        assert_eq!(db::get_setting(&c, "onboarding_done", "missing"), "0");
    }

    #[test]
    fn someone_already_set_up_is_not_sent_back_through_it() {
        let c = blank();
        vault::ensure_schema(&c).unwrap();
        with_a_wallet(&c);
        vault::store(&c, &vault::wrap("a-password-1", "ff".repeat(32)).unwrap()).unwrap();
        settle_onboarding(&c);
        assert_eq!(db::get_setting(&c, "onboarding_done", "missing"), "1");
    }

    #[test]
    fn the_record_is_written_once_and_never_revised() {
        // Finishing setup writes "1". A later start must not look at the world
        // again and talk itself out of it.
        let c = blank();
        db::set_setting(&c, "onboarding_done", "1").unwrap();
        settle_onboarding(&c);
        assert_eq!(db::get_setting(&c, "onboarding_done", "missing"), "1");

        let c = blank();
        db::set_setting(&c, "onboarding_done", "0").unwrap();
        vault::ensure_schema(&c).unwrap();
        with_a_wallet(&c);
        vault::store(&c, &vault::wrap("a-password-1", "ff".repeat(32)).unwrap()).unwrap();
        settle_onboarding(&c);
        assert_eq!(db::get_setting(&c, "onboarding_done", "missing"), "0");
    }

    #[test]
    fn steps_are_kept_in_the_order_they_were_finished() {
        let c = blank();
        assert!(read_steps(&c).is_empty());
        note_step(&c, "password").unwrap();
        note_step(&c, "wallet").unwrap();
        assert_eq!(read_steps(&c), vec!["password", "wallet"]);
    }

    #[test]
    fn going_back_over_a_step_does_not_record_it_twice() {
        // Otherwise the list stops being what is done and becomes a click log.
        let c = blank();
        note_step(&c, "password").unwrap();
        note_step(&c, "wallet").unwrap();
        note_step(&c, "password").unwrap();
        assert_eq!(read_steps(&c), vec!["password", "wallet"]);
    }

    #[test]
    fn an_interrupted_setup_remembers_what_was_already_done() {
        // Quitting at the connection step: the two before it survive, and the
        // resume point is the first one missing from the list.
        let c = blank();
        note_step(&c, "password").unwrap();
        note_step(&c, "wallet").unwrap();

        let order = ["password", "wallet", "rpc", "limits", "ai"];
        let done = read_steps(&c);
        let at = order.iter().find(|s| !done.iter().any(|d| d == *s));
        assert_eq!(at, Some(&"rpc"));
    }

    #[test]
    fn a_step_skipped_earlier_is_still_the_resume_point() {
        // Skipping is not finishing. Somebody who jumped the password and quit
        // at the limits step comes back to the password, because it is the
        // first thing still undone — not to the end, which is where inferring
        // from "is there a wallet" used to put them.
        let c = blank();
        note_step(&c, "wallet").unwrap();
        note_step(&c, "rpc").unwrap();

        let order = ["password", "wallet", "rpc", "limits", "ai"];
        let done = read_steps(&c);
        let at = order.iter().find(|s| !done.iter().any(|d| d == *s));
        assert_eq!(at, Some(&"password"));
    }

    #[test]
    fn an_empty_step_is_refused_rather_than_stored() {
        let c = blank();
        assert!(note_step(&c, "  ").is_err());
        assert!(read_steps(&c).is_empty());
    }

    #[test]
    fn an_existing_user_is_recorded_as_having_done_every_step() {
        let c = blank();
        vault::ensure_schema(&c).unwrap();
        with_a_wallet(&c);
        vault::store(&c, &vault::wrap("a-password-1", "ff".repeat(32)).unwrap()).unwrap();
        settle_onboarding(&c);
        assert_eq!(read_steps(&c).len(), 5);
    }

    #[test]
    fn an_armed_stop_keeps_the_key_in_memory() {
        // Locking on minimise would otherwise disarm every level the user set:
        // the sweep would reach the signer, be told the wallet is locked, and
        // spend the level on nothing.
        // (The token engine that wrote `exits` rows is gone; rows left on an
        // install still count, so the table is made here the way it was.)
        let c = blank();
        assert!(!something_is_armed(&c));
        c.execute_batch(
            "CREATE TABLE exits (token TEXT PRIMARY KEY, stop_pct REAL NOT NULL DEFAULT 0,
             target_pct REAL NOT NULL DEFAULT 0, created INTEGER NOT NULL);
             INSERT INTO exits (token, stop_pct, target_pct, created) VALUES ('0xdead', 10.0, 0.0, 0);",
        )
        .unwrap();
        assert!(something_is_armed(&c));
    }
}


