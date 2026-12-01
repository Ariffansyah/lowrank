pub mod ai;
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
use platform::{steam, ScreenCapturer, Spot};
use rusqlite::Connection;
use serde::Serialize;
use settings::{HudPlacement, Settings};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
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
    /// Hero short name (without `npc_dota_hero_`) -> positions, most common first.
    positions: HashMap<String, Vec<u8>>,
    capturer: Box<dyn ScreenCapturer>,
    mock_draft: Option<PathBuf>,
    syncing: AtomicBool,
    /// The HUD is a Wayland overlay-layer surface rather than a normal window.
    hud_layer: AtomicBool,
    /// Closing the LowRank window only hides it when the tray can bring it back.
    tray_ok: AtomicBool,
    /// Keeps the capturer running outside the draft while the LowRank window tests it.
    capture_test: AtomicBool,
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
    /// The hero picker was seen where the layout puts it, this draft.
    grid: bool,
    draft_status: String,
    sync_status: String,
    gsi_error: String,
    coach: Option<ai::CoachTip>,
    coach_status: String,
    coach_thinking: bool,
    /// Last automatic-tip bucket asked for (see `ai::auto_bucket`).
    coach_bucket: Option<i64>,
}

type State = Arc<App>;

fn portraits_dir() -> PathBuf {
    settings::data_dir().join("portraits")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[derive(Serialize, Clone)]
struct DraftHero {
    name: String,
    dname: String,
    pos: Option<u8>,
}

#[derive(Serialize, Clone)]
struct DraftView {
    view: &'static str,
    allies: Vec<DraftHero>,
    enemies: Vec<DraftHero>,
    /// Positions the picks are for.
    open: Vec<u8>,
    picks: Vec<Suggestion>,
    /// A rating on every hero in the picker, once it has been seen on screen.
    grid: Vec<GridTile>,
    lane: Vec<LaneTip>,
}

#[derive(Serialize, Clone)]
struct GridTile {
    /// `[x, y, w, h]` in units of screen height, `x` from the centre.
    rect: [f32; 4],
    score: f64,
    fits: bool,
}

fn grid_tiles(grid: &draft::Grid, meta: &Meta, rated: &[Suggestion]) -> Vec<GridTile> {
    let groups = meta::picker_groups(meta);
    let counts: Vec<usize> = groups.iter().map(Vec::len).collect();
    let by_name: HashMap<&str, &Suggestion> = rated.iter().map(|s| (s.name.as_str(), s)).collect();
    groups
        .iter()
        .zip(grid.cells(&counts))
        .flat_map(|(heroes, cells)| heroes.iter().zip(cells))
        .filter_map(|(h, rect)| by_name.get(h.name.as_str()).map(|s| GridTile { rect, score: s.score, fits: s.fits }))
        .collect()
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
    /// Your position: the one you set, else the one left for your hero.
    position: Option<u8>,
    position_set: bool,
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
    opacity: f64,
    coach: Option<ai::CoachTip>,
    coach_status: String,
    coach_thinking: bool,
    #[serde(skip)]
    allies: Vec<String>,
    #[serde(skip)]
    enemies: Vec<String>,
}

fn hud(app: &App) -> Hud {
    let (opacity, position) = {
        let s = app.settings.lock().unwrap();
        (s.hud.opacity, s.position)
    };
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
    let teammates: Vec<i64> = ids(ally_range).into_iter().filter(|a| Some(*a) != me).collect();
    let enemies = ids(enemy_range);
    // You go first so a set position is never taken; before you pick, hero 0 just holds that spot.
    let mine = me.is_some() || position.is_some();
    let mut team: Vec<(i64, Option<u8>)> = teammates.iter().map(|&a| (a, None)).collect();
    if mine {
        team.insert(0, (me.unwrap_or(0), position));
    }
    let mut assigned = meta::assign_positions(&meta, &team);
    let my_pos = if mine && !assigned.is_empty() { Some(assigned.remove(0)) } else { None };
    let mates: Vec<(i64, Option<u8>)> = teammates.iter().enumerate().map(|(i, &a)| (a, assigned.get(i).copied())).collect();
    let open: Vec<u8> = match my_pos {
        Some(p) => vec![p],
        None => (1..=5).filter(|p| !assigned.contains(p)).collect(),
    };
    let mut allies = teammates.clone();
    allies.extend(me);
    let dnames = |ids: &[i64]| -> Vec<String> { ids.iter().filter_map(|i| meta.heroes.get(i)).map(|h| h.dname.clone()).collect() };
    let shown = |list: &[(i64, Option<u8>)]| -> Vec<DraftHero> {
        list.iter()
            .filter_map(|&(id, pos)| meta.heroes.get(&id).map(|h| DraftHero { name: h.name.clone(), dname: h.dname.clone(), pos }))
            .collect()
    };
    let mut with_me = mates.clone();
    with_me.extend(me.map(|m| (m, my_pos)));
    let (shown_allies, shown_enemies) = (shown(&with_me), shown(&enemies.iter().map(|&e| (e, None)).collect::<Vec<_>>()));

    let blind = mode == Mode::Turbo;
    let seen: &[i64] = if blind { &[] } else { &enemies };
    let draft = match gs.game_state.as_str() {
        // Once you have a hero, how it fares against theirs matters more than other picks.
        gsi::HERO_SELECTION if me.is_none() => Some(DraftView {
            view: if blind { "blind" } else { "counter" },
            allies: shown_allies,
            enemies: shown_enemies,
            picks: meta::suggest(&meta, &teammates, seen, mode, &open),
            grid: match &app.layout.grid {
                Some(g) if live.grid => grid_tiles(g, &meta, &meta::rate(&meta, &teammates, seen, mode, &open)),
                _ => vec![],
            },
            open,
            lane: vec![],
        }),
        s if s == gsi::HERO_SELECTION || LANE_STATES.contains(&s) => Some(DraftView {
            view: "lane",
            allies: shown_allies,
            enemies: shown_enemies,
            open: vec![],
            picks: vec![],
            grid: vec![],
            lane: meta::lane_tips(&meta, &app.counters, mode, me, &enemies),
        }),
        _ => None,
    };
    let in_game = matches!(gs.game_state.as_str(), gsi::PRE_GAME | gsi::IN_PROGRESS);
    let team_items = if in_game || LANE_STATES.contains(&gs.game_state.as_str()) {
        meta::team_items(&meta, profile, &app.profiles.roles, &mates, gs.clock)
    } else {
        vec![]
    };
    let invoker = if in_game && gs.hero.as_deref() == Some(invoker::HERO) {
        invoker::spells(&live.spell_ready, gs)
    } else {
        vec![]
    };
    let (stage, items) = match me {
        Some(h) if in_game || gs.game_state == gsi::STRATEGY_TIME => {
            meta::item_plan(&meta, profile, &app.profiles.roles, my_pos, h, gs)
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
        position: my_pos,
        position_set: position.is_some(),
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
        opacity,
        coach: live.coach.clone(),
        coach_status: live.coach_status.clone(),
        coach_thinking: live.coach_thinking,
        allies: dnames(&allies),
        enemies: dnames(&enemies),
    }
}

fn emit_hud(app: &AppHandle) {
    let h = hud(&app.state::<State>());
    // The picker panel covers the whole screen, so it is only mapped while it has ratings and the HUD is on.
    let want = h.draft.as_ref().is_some_and(|d| !d.grid.is_empty())
        && app.get_webview_window("overlay").is_some_and(|w| w.is_visible().unwrap_or(false));
    if let Some(w) = app.get_webview_window("grid").filter(|w| w.is_visible().unwrap_or(false) != want) {
        let _ = if want { w.show() } else { w.hide() };
    }
    let _ = app.emit("hud", h);
}

fn on_gsi(app: &AppHandle, payload: serde_json::Value) {
    let st = app.state::<State>();
    let gs = gsi::normalize(&payload);
    let (account, bucket) = (gs.account_id, ai::auto_bucket(&gs.game_state, gs.clock));
    let due = {
        let mut live = st.live.lock().unwrap();
        if gs.game_state == gsi::HERO_SELECTION && live.gs.game_state != gsi::HERO_SELECTION {
            let old = std::mem::take(&mut *live);
            *live = Live { sync_status: old.sync_status, slots: vec![None; 10], ..Default::default() };
        }
        if gs.hero.as_deref() == Some(invoker::HERO) {
            invoker::observe(&mut live.spell_ready, &gs);
        }
        live.gs = gs;
        live.updated_ms = now_ms();
        bucket.filter(|b| live.coach_bucket != Some(*b))
    };
    let mut s = st.settings.lock().unwrap();
    if s.account_id.is_none() && account.is_some() {
        s.account_id = account;
        let _ = s.save();
    }
    let auto = s.ai.enabled && s.ai.auto;
    drop(s);
    if let Some(b) = due.filter(|_| auto) {
        if coach_tip(app) {
            st.live.lock().unwrap().coach_bucket = Some(b);
        }
    }
    emit_hud(app);
}

/// Game data for the coach; never the account ID, player name, GSI token or a screenshot.
fn coach_input(st: &App) -> (String, Vec<(String, String)>) {
    let h = hud(st);
    let patch = db::kv_get(&st.db.lock().unwrap(), "patch").unwrap_or_else(|| st.profiles.patch.clone());
    let live = st.live.lock().unwrap();
    let meta = st.meta.read().unwrap();
    let gs = &live.gs;
    let roles = gs.hero.as_ref().and_then(|n| meta.by_name.get(n)).and_then(|id| meta.heroes.get(id));
    let roles = roles.map(|x| x.roles.join(", ")).unwrap_or_default();
    let owned: Vec<String> = gs.items.iter().map(|i| meta::item_dname(&meta, i)).collect();
    let state = h.game_state.trim_start_matches("DOTA_GAMERULES_STATE_");
    let mut lines = vec![
        format!("patch={patch} mode={:?} state={state} clock={}s", h.mode, h.clock),
        format!("hero={} ({roles})", h.hero.as_deref().unwrap_or("not picked yet")),
        format!("position={}", h.position.map_or("unknown".into(), |p| p.to_string())),
        format!("gold={} gpm={} xpm={} last_hits={}", gs.gold, gs.gpm, gs.xpm, gs.last_hits),
        format!("owned={}", owned.join(", ")),
        format!("allies={}", h.allies.join(", ")),
        format!("enemies={}", h.enemies.join(", ")),
    ];
    let list = |v: Vec<String>| v.join("; ");
    if !h.items.is_empty() {
        let eta = |e: Option<i64>| e.map_or("-".into(), |s| if s == 0 { "BUY".into() } else { format!("in {s}s") });
        lines.push(format!("next ({})={}", h.stage, list(h.items.iter().map(|i| format!("{} ({}g, {})", i.dname, i.cost, eta(i.eta))).collect())));
    }
    if !h.pace.is_empty() {
        lines.push(format!("pace={}", list(h.pace.iter().map(|p| format!("{} {} ({}th percentile)", p.label, p.value, p.pct)).collect())));
    }
    if let Some(d) = &h.draft {
        if !d.picks.is_empty() {
            let pick = |p: &Suggestion| format!("{} pos {} ({:+.1}% win chance)", p.dname, p.pos.unwrap_or(0), p.score * 100.0);
            lines.push(format!("suggested picks={}", list(d.picks.iter().map(pick).collect())));
        }
        if !d.lane.is_empty() {
            lines.push(format!("lane={}", list(d.lane.iter().map(|l| format!("{}: {}", l.dname, l.tips.join(" "))).collect())));
        }
    }
    if !h.counter_items.is_empty() {
        lines.push(format!("counters={}", list(h.counter_items.iter().map(|c| format!("{} vs {}", c.dname, c.vs.join(", "))).collect())));
    }
    if !h.team_items.is_empty() {
        lines.push(format!("team={}", list(h.team_items.iter().map(|t| format!("{}: {}", t.dname, t.items.join(", "))).collect())));
    }
    let mut candidates: Vec<(String, String)> = h.items.iter().map(|i| (i.name.clone(), i.dname.clone())).collect();
    for c in &h.counter_items {
        if !candidates.iter().any(|(n, _)| *n == c.name) {
            candidates.push((c.name.clone(), c.dname.clone()));
        }
    }
    (lines.join("\n"), candidates)
}

/// Starts one automatic or hotkey tip in the background; false if the coach is off or already busy.
fn coach_tip(app: &AppHandle) -> bool {
    let st = app.state::<State>().inner().clone();
    let ai = st.settings.lock().unwrap().ai.clone();
    {
        let mut live = st.live.lock().unwrap();
        if !ai.enabled {
            live.coach_status = "The coach is off; turn it on in the LowRank window.".into();
        }
        if !ai.enabled || live.coach_thinking {
            return false;
        }
        live.coach_thinking = true;
    }
    let (data, candidates) = coach_input(&st);
    emit_hud(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let reply = ai::complete(&ai, ai::TIP_SYSTEM, &ai::tip_prompt(&data, &candidates), true).await;
        {
            let mut live = st.live.lock().unwrap();
            live.coach_thinking = false;
            match reply {
                Ok(r) => {
                    live.coach = Some(ai::parse_tip(&r.text, &candidates));
                    live.coach_status = format!("Last tip used {} tokens", r.tokens);
                }
                Err(e) => live.coach_status = e,
            }
        }
        emit_hud(&app);
    });
    true
}

const CAPTURE_STATES: [&str; 2] = [gsi::HERO_SELECTION, gsi::STRATEGY_TIME];

async fn draft_loop(app: AppHandle) {
    let mut tick = tokio::time::interval(Duration::from_millis(1500));
    loop {
        tick.tick().await;
        let st = app.state::<State>().inner().clone();
        let (in_draft, picking) = {
            let live = st.live.lock().unwrap();
            let gs = &live.gs;
            (CAPTURE_STATES.contains(&gs.game_state.as_str()), gs.game_state == gsi::HERO_SELECTION && gs.hero.is_none())
        };
        let st2 = st.clone();
        let read = tauri::async_runtime::spawn_blocking(move || {
            st2.capturer.set_active(in_draft || st2.capture_test.load(Ordering::SeqCst));
            if !in_draft {
                return None;
            }
            let m = st2.matcher.read().unwrap();
            if m.len() == 0 {
                return Some(Err(anyhow::anyhow!("No hero portraits cached; run Data Sync")));
            }
            Some(st2.capturer.capture().map(|frame| {
                let counts: Vec<usize> = meta::picker_groups(&st2.meta.read().unwrap()).iter().map(Vec::len).collect();
                let grid = picking && st2.layout.grid.as_ref().is_some_and(|g| g.shown(&frame, &counts));
                (draft::read_slots(&frame, &st2.layout, &m), grid)
            }))
        })
        .await;
        let Ok(Some(read)) = read else { continue };
        {
            let mut live = st.live.lock().unwrap();
            match read {
                Ok((slots, grid)) => {
                    live.slots.resize(10, None);
                    // Locked picks never change, so a slot that is momentarily unreadable keeps its hero.
                    for (have, seen) in live.slots.iter_mut().zip(slots) {
                        if seen.is_some() {
                            *have = seen;
                        }
                    }
                    // The picker stays put until you pick, so one good look is enough; a hovered tile can spoil the next.
                    live.grid |= grid;
                    let n = live.slots.iter().flatten().count();
                    live.draft_status = format!("Top bar: {n}/10 heroes read");
                    if picking && !live.grid {
                        live.draft_status += "; hero grid not recognised";
                    }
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
        Ok(mut m) => {
            for h in m.heroes.values_mut() {
                h.positions = st.positions.get(h.name.trim_start_matches("npc_dota_hero_")).cloned().unwrap_or_default();
            }
            *st.meta.write().unwrap() = m;
        }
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
    let result = sync::sync(&st.db, &settings::data_dir(), account, &st.profiles.patch, force, &set_status).await;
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

/// (window label, spot, layer-shell namespace) for each HUD panel.
fn panels(at: HudPlacement) -> [(&'static str, Spot, &'static str); 4] {
    [
        ("overlay", Spot::Top { right: at.right, x: at.x, y: at.y }, "lowrank-hud"),
        ("items", Spot::Top { right: at.items.right, x: at.items.x, y: at.items.y }, "lowrank-items"),
        ("invoker", Spot::BottomCenter { bottom: at.invoker_bottom }, "lowrank-invoker"),
        ("grid", Spot::Full, "lowrank-grid"),
    ]
}

fn toggle_panels(app: &AppHandle) {
    let show = app.get_webview_window("overlay").is_some_and(|w| !w.is_visible().unwrap_or(true));
    for w in ["overlay", "items", "invoker"].iter().filter_map(|l| app.get_webview_window(l)) {
        if show {
            let _ = w.show();
            let _ = w.set_ignore_cursor_events(true);
        } else {
            let _ = w.hide();
        }
    }
    // emit_hud shows or hides the picker panel to match.
    emit_hud(app);
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

const COACH_KEY: &str = "ctrl+alt+c";

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[&item("open", "Open LowRank")?, &item("hud", "Show / hide HUD")?, &item("coach", "Ask coach")?, &item("quit", "Quit LowRank")?],
    )?;
    let mut tray = tauri::tray::TrayIconBuilder::with_id("lowrank").tooltip("LowRank").menu(&menu).on_menu_event(|app, e| {
        match e.id().as_ref() {
            "open" => show_main(app),
            "hud" => toggle_panels(app),
            "coach" => {
                coach_tip(app);
            }
            "quit" => app.exit(0),
            _ => {}
        }
    });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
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
fn set_position(app: AppHandle, position: Option<u8>) -> Result<(), String> {
    if position.is_some_and(|p| !(1..=5).contains(&p)) {
        return Err("position must be 1-5".into());
    }
    let st = app.state::<State>();
    {
        let mut s = st.settings.lock().unwrap();
        s.position = position;
        s.save().map_err(|e| e.to_string())?;
    }
    emit_hud(&app);
    Ok(())
}

#[tauri::command]
fn toggle_hud(app: AppHandle) {
    toggle_panels(&app);
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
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
    tray: bool,
    exe: String,
    hud: HudPlacement,
    capture_method: settings::CaptureMethod,
    capture_backend: String,
    capture_status: String,
    ai: AiInfo,
}

/// The coach settings minus the key, which never leaves the backend.
#[derive(Serialize)]
struct AiInfo {
    enabled: bool,
    auto: bool,
    base_url: String,
    model: String,
    /// "saved", "env" (GROQ_API_KEY) or "" for none.
    key: &'static str,
}

#[tauri::command]
fn setup_info(st: tauri::State<State>) -> SetupInfo {
    let s = st.settings.lock().unwrap().clone();
    let (sync_status, gsi_error, capture_status) = {
        let live = st.live.lock().unwrap();
        (live.sync_status.clone(), live.gsi_error.clone(), live.draft_status.clone())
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
        matchups: db::count(&c, "hero_pairs"),
        portraits,
        patch: db::kv_get(&c, "patch"),
        synced_at: db::kv_get(&c, "synced_at").and_then(|v| v.parse().ok()),
        sync_status,
        gsi_error,
        config_dir: settings::config_dir().display().to_string(),
        mock_draft: st.mock_draft.as_ref().map(|p| p.display().to_string()),
        hud_layer: st.hud_layer.load(Ordering::Relaxed),
        tray: st.tray_ok.load(Ordering::Relaxed),
        hud: s.hud,
        capture_method: s.capture,
        capture_backend: st.capturer.describe(),
        capture_status,
        ai: AiInfo {
            enabled: s.ai.enabled,
            auto: s.ai.auto,
            key: ai::key(&s.ai).1,
            base_url: s.ai.base_url,
            model: s.ai.model,
        },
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
fn set_hud_placement(app: AppHandle, placement: HudPlacement) -> Result<(), String> {
    let st = app.state::<State>();
    let at = placement.clamped();
    {
        let mut s = st.settings.lock().unwrap();
        s.hud = at;
        s.save().map_err(|e| e.to_string())?;
    }
    for (label, spot, _) in panels(at) {
        if let Some(w) = app.get_webview_window(label) {
            platform::place_panel(&w, spot, st.hud_layer.load(Ordering::Relaxed));
        }
    }
    emit_hud(&app);
    Ok(())
}

#[tauri::command]
fn set_capture(st: tauri::State<State>, method: settings::CaptureMethod) -> Result<(), String> {
    st.capturer.set_method(method);
    let mut s = st.settings.lock().unwrap();
    s.capture = method;
    s.save().map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct CaptureTest {
    backend: String,
    width: u32,
    height: u32,
    heroes: usize,
    saved: String,
    note: String,
}

#[tauri::command]
async fn test_capture(app: AppHandle) -> Result<CaptureTest, String> {
    let st = app.state::<State>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        st.capture_test.store(true, Ordering::SeqCst);
        // With the portal this waits for the screen-share dialog, then for its first frame.
        st.capturer.set_active(true);
        // The shot is of whatever is on screen, so give the user time to switch to Dota (the UI says so).
        std::thread::sleep(Duration::from_secs(5));
        let deadline = Instant::now() + Duration::from_secs(5);
        let frame = loop {
            match st.capturer.capture() {
                Ok(f) => break Ok(f),
                Err(e) if Instant::now() >= deadline => break Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        };
        st.capture_test.store(false, Ordering::SeqCst);
        let frame = frame.map_err(|e| format!("{e:#}"))?;
        let matcher = st.matcher.read().unwrap();
        let heroes = draft::read_slots(&frame, &st.layout, &matcher).iter().flatten().count();
        let in_draft = CAPTURE_STATES.contains(&st.live.lock().unwrap().gs.game_state.as_str());
        let note = if matcher.len() == 0 {
            "No hero portraits cached yet; run Sync now."
        } else if !in_draft {
            "The screenshot works. Heroes are only read during hero pick, so 0 is expected now; test again in a draft."
        } else {
            ""
        };
        let mut png = vec![];
        frame.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
        let path = settings::data_dir().join("capture-test.png");
        settings::write_private(&path, png).map_err(|e| e.to_string())?;
        Ok(CaptureTest {
            backend: st.capturer.describe(),
            width: frame.width(),
            height: frame.height(),
            heroes,
            saved: path.display().to_string(),
            note: note.into(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn save_ai(
    app: AppHandle,
    enabled: bool,
    auto: bool,
    base_url: String,
    model: String,
    api_key: Option<String>,
) -> Result<(), String> {
    ai::check_base_url(&base_url)?;
    if model.trim().is_empty() {
        return Err("Enter a model name".into());
    }
    let st = app.state::<State>();
    let mut s = st.settings.lock().unwrap();
    let base_url = base_url.trim().to_string();
    // A key saved for one endpoint is never sent to another.
    let api_key = match api_key {
        Some(k) => k.trim().to_string(),
        None if base_url == s.ai.base_url => s.ai.api_key.clone(),
        None => String::new(),
    };
    s.ai = settings::AiSettings { enabled, auto, base_url, model: model.trim().into(), api_key };
    s.save().map_err(|e| e.to_string())?;
    drop(s);
    let keys = app.global_shortcut();
    let _ = if enabled { keys.register(COACH_KEY) } else { keys.unregister(COACH_KEY) };
    Ok(())
}

#[tauri::command]
async fn test_ai(app: AppHandle) -> Result<String, String> {
    let ai = app.state::<State>().settings.lock().unwrap().ai.clone();
    let started = Instant::now();
    let r = ai::complete(&ai, "Reply with one word.", "Say OK.", false).await?;
    Ok(format!("{} answered \"{}\" in {} ms", ai.model, ai::cut(&r.text, 60), started.elapsed().as_millis()))
}

#[tauri::command]
async fn ask_coach(app: AppHandle, question: String) -> Result<String, String> {
    let st = app.state::<State>().inner().clone();
    let ai = st.settings.lock().unwrap().ai.clone();
    if !ai.enabled {
        return Err("Turn the coach on first.".into());
    }
    let (data, _) = coach_input(&st);
    let r = ai::complete(&ai, ai::ASK_SYSTEM, &ai::ask_prompt(&data, &question), false).await?;
    Ok(ai::cut(&r.text, 2000).to_string())
}

#[tauri::command]
fn sync_now(app: AppHandle) {
    tauri::async_runtime::spawn(run_sync(app, true));
}

pub fn run(mock_draft: Option<PathBuf>) {
    tauri::Builder::default()
        // A second `lowrank [--toggle hud | --coach | --quit]` (e.g. bound to a desktop shortcut) lands here and exits.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _| {
            let has = |flag: &str| argv.iter().any(|a| a == flag);
            if has("--quit") {
                app.exit(0);
            } else if has("--coach") {
                coach_tip(app);
            } else if has("--toggle") {
                if has("hud") {
                    toggle_panels(app);
                }
            } else {
                show_main(app);
            }
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    if shortcut.matches(Modifiers::ALT, Code::KeyH) {
                        toggle_panels(app);
                    } else if shortcut.matches(Modifiers::CONTROL | Modifiers::ALT, Code::KeyC) {
                        coach_tip(app);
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
                positions: settings::data_file("positions.json", include_str!("../data/positions.json"))?,
                layout,
                capturer: platform::screen_capturer(mock_draft.clone(), settings.capture),
                mock_draft,
                syncing: AtomicBool::new(false),
                hud_layer: AtomicBool::new(false),
                tray_ok: AtomicBool::new(false),
                capture_test: AtomicBool::new(false),
                timer_notes: Default::default(),
                live: Mutex::new(Live { slots: vec![None; 10], ..Default::default() }),
                settings: Mutex::new(settings.clone()),
            });
            reload_data(&state);
            app.manage(state);

            for (label, spot, namespace) in panels(settings.hud) {
                if let Some(w) = app.get_webview_window(label) {
                    let layer = platform::show_panel(&w, spot, namespace);
                    // The HUD has nothing to click; every click goes to the game.
                    w.set_ignore_cursor_events(true)?;
                    if label == "overlay" {
                        app.state::<State>().hud_layer.store(layer, Ordering::Relaxed);
                    }
                    if label == "grid" {
                        w.hide()?;
                    }
                }
            }
            // libappindicator panics, rather than returning an error, when no appindicator library is installed.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_tray(app))) {
                Ok(Ok(())) => app.state::<State>().tray_ok.store(true, Ordering::Relaxed),
                Ok(Err(e)) => eprintln!("tray unavailable: {e}"),
                Err(_) => eprintln!("tray unavailable: no appindicator library"),
            }
            let keys = if settings.ai.enabled { vec!["alt+h", COACH_KEY] } else { vec!["alt+h"] };
            if let Err(e) = app.global_shortcut().register_multiple(keys) {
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
        .on_window_event(|w, e| {
            if let (tauri::WindowEvent::CloseRequested { api, .. }, "main") = (e, w.label()) {
                let app = w.app_handle();
                if app.try_state::<State>().is_some_and(|st| st.tray_ok.load(Ordering::Relaxed)) {
                    api.prevent_close();
                    let _ = w.hide();
                } else {
                    // Without a tray the HUD windows would outlive the only way to quit.
                    app.exit(0);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_hud,
            set_mode,
            set_position,
            toggle_hud,
            quit,
            setup_info,
            install_gsi_cfg,
            save_settings,
            set_hud_placement,
            set_capture,
            test_capture,
            save_ai,
            test_ai,
            ask_coach,
            sync_now
        ])
        .run(tauri::generate_context!())
        .expect("error while running LowRank");
}
