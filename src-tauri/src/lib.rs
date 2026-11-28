pub mod db;
pub mod draft;
pub mod gsi;
pub mod invoker;
pub mod meta;
pub mod mode;
pub mod platform;
pub mod settings;
pub mod sync;

use draft::{Layout, Matcher};
use gsi::GameState;
use meta::{Counters, CounterItem, ItemPick, LaneTip, Meta, Pace, Suggestion, TeamItems};
use mode::{Mode, Profiles, Timer};
use platform::{steam, ScreenCapturer};
use rusqlite::Connection;
use serde::Serialize;
use settings::Settings;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, ShortcutState};

struct App {
    settings: Mutex<Settings>,
    db: Mutex<Connection>,
    meta: RwLock<Meta>,
    matcher: RwLock<Matcher>,
    profiles: Profiles,
    layout: Layout,
    counters: Counters,
    capturer: Box<dyn ScreenCapturer>,
    mock_draft: Option<PathBuf>,
    syncing: AtomicBool,
    /// The HUD is a Wayland overlay-layer surface rather than a normal window.
    hud_layer: AtomicBool,
    /// Lines from patches newer than modes.json that mention timings.
    timer_notes: RwLock<Vec<String>>,
    live: Mutex<Live>,
}

#[derive(Default)]
struct Live {
    gs: GameState,
    updated_ms: u64,
    manual_mode: Option<Mode>,
    spell_ready: HashMap<String, i64>,
    slots: Vec<Option<String>>,
    draft_status: String,
    sync_status: String,
    gsi_error: String,
    interactive: bool,
}

type State = Arc<App>;

fn portraits_dir() -> PathBuf {
    settings::data_dir().join("portraits")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[derive(Serialize, Clone)]
struct DraftView {
    view: &'static str,
    allies: Vec<String>,
    enemies: Vec<String>,
    picks: Vec<Suggestion>,
    lane: Vec<LaneTip>,
}

const LANE_STATES: [&str; 4] =
    [gsi::STRATEGY_TIME, "DOTA_GAMERULES_STATE_TEAM_SHOWCASE", "DOTA_GAMERULES_STATE_WAIT_FOR_MAP_TO_LOAD", gsi::PRE_GAME];

#[derive(Serialize, Clone)]
struct Hud {
    updated_ms: u64,
    mode: Mode,
    mode_source: &'static str,
    game_state: String,
    clock: i64,
    hero: Option<String>,
    gold: i64,
    gpm: i64,
    timers: Vec<Timer>,
    strip: Vec<Timer>,
    pace: Vec<Pace>,
    draft: Option<DraftView>,
    counter_items: Vec<CounterItem>,
    team_items: Vec<TeamItems>,
    invoker: Vec<invoker::Spell>,
    stage: String,
    items: Vec<ItemPick>,
    status: String,
    interactive: bool,
    opacity: f64,
}

fn hud(app: &App) -> Hud {
    let opacity = app.settings.lock().unwrap().hud.opacity;
    let live = app.live.lock().unwrap();
    let meta = app.meta.read().unwrap();
    let gs = &live.gs;
    let (mode, mode_source) = match (live.manual_mode, gs.mode_hint) {
        (Some(m), _) => (m, "manual"),
        (None, Some(m)) => (m, "gsi"),
        _ => (Mode::Normal, "default"),
    };
    let profile = app.profiles.get(mode);

    let (ally_range, enemy_range) = if gs.team == "dire" { (5..10, 0..5) } else { (0..5, 5..10) };
    let ids = |r: std::ops::Range<usize>| -> Vec<i64> {
        live.slots.get(r).into_iter().flatten().flatten().filter_map(|n| meta.by_name.get(n).copied()).collect()
    };
    let me = gs.hero.as_ref().and_then(|h| meta.by_name.get(h).copied());
    let mut allies = ids(ally_range);
    allies.extend(me.filter(|m| !allies.contains(m)));
    let enemies = ids(enemy_range);
    let dnames = |ids: &[i64]| -> Vec<String> { ids.iter().filter_map(|i| meta.heroes.get(i)).map(|h| h.dname.clone()).collect() };

    let blind = mode == Mode::Turbo;
    let draft = match gs.game_state.as_str() {
        gsi::HERO_SELECTION => Some(DraftView {
            view: if blind { "blind" } else { "counter" },
            allies: dnames(&allies),
            enemies: dnames(&enemies),
            picks: meta::suggest(&meta, &allies, if blind { &[] } else { &enemies }, mode, blind),
            lane: vec![],
        }),
        s if LANE_STATES.contains(&s) => Some(DraftView {
            view: "lane",
            allies: dnames(&allies),
            enemies: dnames(&enemies),
            picks: vec![],
            lane: meta::lane_tips(&meta, &app.counters, me, &enemies),
        }),
        _ => None,
    };
    let in_game = matches!(gs.game_state.as_str(), gsi::PRE_GAME | gsi::IN_PROGRESS);
    let teammates: Vec<i64> = allies.iter().copied().filter(|a| Some(*a) != me).collect();
    let team_items = if in_game || LANE_STATES.contains(&gs.game_state.as_str()) {
        meta::team_items(&meta, profile, &teammates, gs.clock)
    } else {
        vec![]
    };
    let invoker = if in_game && gs.hero.as_deref() == Some(invoker::HERO) {
        invoker::spells(&live.spell_ready, gs)
    } else {
        vec![]
    };
    let (stage, items) = match me {
        Some(h) if in_game => {
            meta::item_plan(&meta, profile, h, gs)
        }
        _ => (String::new(), vec![]),
    };
    let (timers, strip) = if in_game { mode::timers(profile, gs.clock) } else { (vec![], vec![]) };
    let pace = match me {
        Some(h) if in_game && mode == Mode::Normal => meta::pace(&meta, h, gs),
        _ => vec![],
    };
    let tables_outdated = !app.timer_notes.read().unwrap().is_empty();
    let status = if !live.gsi_error.is_empty() {
        live.gsi_error.clone()
    } else if meta.heroes.is_empty() {
        format!("No hero data yet. {}", live.sync_status)
    } else if draft.is_some() && !live.draft_status.is_empty() {
        live.draft_status.clone()
    } else if tables_outdated && !in_game {
        format!("A patch after {} changed timings; see the LowRank window.", app.profiles.patch)
    } else {
        String::new()
    };
    Hud {
        updated_ms: live.updated_ms,
        mode,
        mode_source,
        game_state: gs.game_state.clone(),
        clock: gs.clock,
        hero: me.and_then(|m| meta.heroes.get(&m)).map(|h| h.dname.clone()),
        gold: gs.gold,
        gpm: gs.gpm,
        timers,
        strip,
        pace,
        draft,
        counter_items: meta::counter_items(&meta, &app.counters, &enemies),
        team_items,
        invoker,
        stage,
        items,
        status,
        interactive: live.interactive,
        opacity,
    }
}

fn emit_hud(app: &AppHandle) {
    let _ = app.emit("hud", hud(&app.state::<State>()));
}

fn on_gsi(app: &AppHandle, payload: serde_json::Value) {
    let st = app.state::<State>();
    let gs = gsi::normalize(&payload);
    {
        let mut live = st.live.lock().unwrap();
        if gs.game_state == gsi::HERO_SELECTION && live.gs.game_state != gsi::HERO_SELECTION {
            let old = std::mem::take(&mut *live);
            *live = Live {
                sync_status: old.sync_status,
                interactive: old.interactive,
                slots: vec![None; 10],
                ..Default::default()
            };
        }
        if gs.hero.as_deref() == Some(invoker::HERO) {
            invoker::observe(&mut live.spell_ready, &gs);
        }
        live.gs = gs;
        live.updated_ms = now_ms();
    }
    let account = st.live.lock().unwrap().gs.account_id;
    let mut s = st.settings.lock().unwrap();
    if s.account_id.is_none() && account.is_some() {
        s.account_id = account;
        let _ = s.save();
    }
    drop(s);
    emit_hud(app);
}

const CAPTURE_STATES: [&str; 2] = [gsi::HERO_SELECTION, gsi::STRATEGY_TIME];

async fn draft_loop(app: AppHandle) {
    let mut tick = tokio::time::interval(Duration::from_millis(1500));
    loop {
        tick.tick().await;
        let st = app.state::<State>().inner().clone();
        let in_draft = CAPTURE_STATES.contains(&st.live.lock().unwrap().gs.game_state.as_str());
        let st2 = st.clone();
        let read = tauri::async_runtime::spawn_blocking(move || {
            st2.capturer.set_active(in_draft);
            if !in_draft {
                return None;
            }
            let m = st2.matcher.read().unwrap();
            if m.len() == 0 {
                return Some(Err(anyhow::anyhow!("No hero portraits cached; run Data Sync")));
            }
            Some(st2.capturer.capture().map(|frame| draft::read_slots(&frame, &st2.layout, &m)))
        })
        .await;
        let Ok(Some(read)) = read else { continue };
        {
            let mut live = st.live.lock().unwrap();
            match read {
                Ok(slots) => {
                    live.slots.resize(10, None);
                    // Locked picks never change, so a slot that is momentarily unreadable keeps its hero.
                    for (have, seen) in live.slots.iter_mut().zip(slots) {
                        if seen.is_some() {
                            *have = seen;
                        }
                    }
                    let n = live.slots.iter().flatten().count();
                    live.draft_status = format!("Top bar: {n}/10 heroes read");
                }
                Err(e) => live.draft_status = format!("Capture failed: {e}"),
            }
        }
        emit_hud(&app);
    }
}

fn reload_data(st: &App) {
    let loaded = db::load_meta(&st.db.lock().unwrap());
    match loaded {
        Ok(m) => *st.meta.write().unwrap() = m,
        Err(e) => eprintln!("loading hero data: {e}"),
    }
    *st.matcher.write().unwrap() = Matcher::load_dir(&portraits_dir(), &st.layout);
    let notes = db::kv_get(&st.db.lock().unwrap(), "timer_notes");
    *st.timer_notes.write().unwrap() = notes.and_then(|n| serde_json::from_str(&n).ok()).unwrap_or_default();
}

async fn run_sync(app: AppHandle, force: bool) {
    let st = app.state::<State>().inner().clone();
    if st.syncing.swap(true, Ordering::SeqCst) {
        return;
    }
    let set_status = |msg: String| {
        st.live.lock().unwrap().sync_status = msg.clone();
        let _ = app.emit("sync", msg);
    };
    let account = st.settings.lock().unwrap().account_id;
    let result = sync::sync(&st.db, &portraits_dir(), account, &st.profiles.patch, force, &set_status).await;
    reload_data(&st);
    set_status(match result {
        Ok(()) => "Synced".into(),
        Err(e) => format!("Sync failed: {e:#}"),
    });
    st.syncing.store(false, Ordering::SeqCst);
    emit_hud(&app);
}

const PATCH_POLL: Duration = Duration::from_secs(6 * 3600);

async fn sync_loop(app: AppHandle) {
    loop {
        run_sync(app.clone(), false).await;
        tokio::time::sleep(PATCH_POLL).await;
    }
}

fn toggle_overlay(app: &AppHandle, what: &str) {
    let Some(w) = app.get_webview_window("overlay") else { return };
    let st = app.state::<State>();
    match what {
        "click" => {
            let mut live = st.live.lock().unwrap();
            live.interactive = !live.interactive;
            // The HUD is never focusable, so clicks work without taking keyboard input from Dota.
            let _ = w.set_ignore_cursor_events(!live.interactive);
        }
        _ => {
            let _ = if w.is_visible().unwrap_or(true) { w.hide() } else { w.show() };
        }
    }
    emit_hud(app);
}

#[tauri::command]
fn get_hud(st: tauri::State<State>) -> Hud {
    hud(&st)
}

#[tauri::command]
fn set_mode(app: AppHandle, mode: Option<Mode>) {
    app.state::<State>().live.lock().unwrap().manual_mode = mode;
    emit_hud(&app);
}

#[tauri::command]
fn overlay(app: AppHandle, what: String) {
    toggle_overlay(&app, &what);
}

#[derive(Serialize)]
struct SetupInfo {
    os: &'static str,
    wayland: bool,
    gsi_dir: Option<String>,
    cfg_installed: bool,
    cfg: String,
    bind: String,
    port: u16,
    account_id: Option<u32>,
    heroes: i64,
    matchups: i64,
    portraits: usize,
    patch: Option<String>,
    synced_at: Option<i64>,
    sync_status: String,
    gsi_error: String,
    config_dir: String,
    mock_draft: Option<String>,
    tables_patch: String,
    timer_notes: Vec<String>,
    hud_layer: bool,
    exe: String,
    hud: settings::HudPlacement,
}

#[tauri::command]
fn setup_info(st: tauri::State<State>) -> SetupInfo {
    let s = st.settings.lock().unwrap().clone();
    let (sync_status, gsi_error) = {
        let live = st.live.lock().unwrap();
        (live.sync_status.clone(), live.gsi_error.clone())
    };
    let portraits = st.matcher.read().unwrap().len();
    let dir = steam::find_dota_gsi_dir();
    let c = st.db.lock().unwrap();
    SetupInfo {
        os: platform::os(),
        wayland: platform::wayland(),
        cfg_installed: dir.as_ref().is_some_and(|d| d.join(steam::CFG_NAME).exists()),
        gsi_dir: dir.map(|d| d.display().to_string()),
        cfg: steam::gsi_cfg(s.port, &s.token),
        bind: s.bind,
        port: s.port,
        account_id: s.account_id,
        heroes: db::count(&c, "heroes"),
        matchups: db::count(&c, "hero_matchups"),
        portraits,
        patch: db::kv_get(&c, "patch"),
        synced_at: db::kv_get(&c, "synced_at").and_then(|v| v.parse().ok()),
        sync_status,
        gsi_error,
        config_dir: settings::config_dir().display().to_string(),
        mock_draft: st.mock_draft.as_ref().map(|p| p.display().to_string()),
        hud_layer: st.hud_layer.load(Ordering::Relaxed),
        hud: s.hud,
        exe: std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "lowrank".into()),
        tables_patch: st.profiles.patch.clone(),
        timer_notes: st.timer_notes.read().unwrap().clone(),
    }
}

#[tauri::command]
fn install_gsi_cfg(st: tauri::State<State>, dir: String) -> Result<String, String> {
    let s = st.settings.lock().unwrap().clone();
    steam::install_cfg(&PathBuf::from(dir), &steam::gsi_cfg(s.port, &s.token))
        .map(|p| p.display().to_string())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn save_settings(st: tauri::State<State>, bind: String, account_id: Option<u32>) -> Result<(), String> {
    if bind != "0.0.0.0" && bind != "127.0.0.1" {
        return Err("bind must be 0.0.0.0 or 127.0.0.1".into());
    }
    let mut s = st.settings.lock().unwrap();
    s.bind = bind;
    s.account_id = account_id;
    s.save().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_hud_placement(app: AppHandle, placement: settings::HudPlacement) -> Result<(), String> {
    let st = app.state::<State>();
    let at = placement.clamped();
    {
        let mut s = st.settings.lock().unwrap();
        s.hud = at;
        s.save().map_err(|e| e.to_string())?;
    }
    if let Some(w) = app.get_webview_window("overlay") {
        platform::place_hud(&w, at, st.hud_layer.load(Ordering::Relaxed));
    }
    emit_hud(&app);
    Ok(())
}

#[tauri::command]
fn sync_now(app: AppHandle) {
    tauri::async_runtime::spawn(run_sync(app, true));
}

pub fn run(mock_draft: Option<PathBuf>) {
    tauri::Builder::default()
        // A second `lowrank --toggle hud|click` (bound to a desktop shortcut) lands here and exits.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _| {
            if let Some(what) = argv.iter().position(|a| a == "--toggle").and_then(|i| argv.get(i + 1)) {
                toggle_overlay(app, if what == "click" { "click" } else { "visible" });
            }
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    if shortcut.matches(Modifiers::ALT, Code::KeyL) {
                        toggle_overlay(app, "click");
                    } else if shortcut.matches(Modifiers::ALT, Code::KeyH) {
                        toggle_overlay(app, "visible");
                    }
                })
                .build(),
        )
        .setup(move |app| {
            let settings = Settings::load()?;
            std::fs::create_dir_all(settings::data_dir())?;
            let layout: Layout = settings::data_file("draft_layout.json", draft::DEFAULT_LAYOUT)?;
            let state: State = Arc::new(App {
                db: Mutex::new(db::open(&settings::data_dir().join("lowrank.db"))?),
                meta: Default::default(),
                matcher: Default::default(),
                profiles: settings::data_file("modes.json", include_str!("../data/modes.json"))?,
                counters: settings::data_file("counters.json", include_str!("../data/counters.json"))?,
                layout,
                capturer: platform::screen_capturer(mock_draft.clone()),
                mock_draft,
                syncing: AtomicBool::new(false),
                hud_layer: AtomicBool::new(false),
                timer_notes: Default::default(),
                live: Mutex::new(Live { slots: vec![None; 10], ..Default::default() }),
                settings: Mutex::new(settings.clone()),
            });
            reload_data(&state);
            app.manage(state);

            if let Some(w) = app.get_webview_window("overlay") {
                let layer = platform::show_hud(&w, settings.hud);
                app.state::<State>().hud_layer.store(layer, Ordering::Relaxed);
                w.set_ignore_cursor_events(true)?;
            }
            if let Err(e) = app.global_shortcut().register_multiple(["alt+l", "alt+h"]) {
                eprintln!("global shortcuts unavailable: {e}");
            }

            let handle = app.handle().clone();
            let addr = format!("{}:{}", settings.bind, settings.port);
            tauri::async_runtime::spawn(async move {
                let h = handle.clone();
                if let Err(e) = gsi::serve(&addr, Some(settings.token), Arc::new(move |v| on_gsi(&h, v))).await {
                    let msg = format!("GSI listener on {addr} failed: {e}");
                    eprintln!("{msg}");
                    handle.state::<State>().live.lock().unwrap().gsi_error = msg;
                    emit_hud(&handle);
                }
            });
            tauri::async_runtime::spawn(draft_loop(app.handle().clone()));
            tauri::async_runtime::spawn(sync_loop(app.handle().clone()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_hud,
            set_mode,
            overlay,
            setup_info,
            install_gsi_cfg,
            save_settings,
            set_hud_placement,
            sync_now
        ])
        .run(tauri::generate_context!())
        .expect("error while running LowRank");
}
