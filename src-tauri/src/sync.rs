use crate::db;
use crate::mode::Mode;
use anyhow::{bail, Context};
use rusqlite::{params, Connection};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const OPENDOTA: &str = "https://api.opendota.com/api";
const PATCHES: &str = "https://www.dota2.com/datafeed/patchnoteslist?language=english";
const PATCHNOTES: &str = "https://www.dota2.com/datafeed/patchnotes?language=english&version=";
const CDN: &str = "https://cdn.cloudflare.steamstatic.com";
const HERO_TTL_SECS: i64 = 7 * 86400;
const PAIRS_TTL_SECS: i64 = 86400;
// Pro item builds still held Cornucopia eight months after 7.41 removed it, so look back well past that.
const REMOVALS_LOOKBACK_SECS: i64 = 2 * 365 * 86400;
/// (mode, OpenDota game_mode, newest public matches to count): All Pick and Turbo. That is about a day
/// of games, roughly 1000 per hero pair, and keeps each query under the explorer's 15 s limit.
const LINEUPS: [(Mode, i64, u32); 2] = [(Mode::Normal, 22, 500_000), (Mode::Turbo, 23, 300_000)];
// OpenDota's free tier allows 60 requests per minute.
const OPENDOTA_GAP: Duration = Duration::from_millis(1100);
const STAGES: [&str; 4] = ["start_game_items", "early_game_items", "mid_game_items", "late_game_items"];

const OBJECTIVE_WORDS: [&str; 15] = [
    "rune", "lotus", "shrine", "tormentor", "roshan", "aegis", "shard", "madstone", "neutral", "tier", "stack",
    "pull", "night", "turbo", "spawn",
];
const TIME_WORDS: [&str; 5] = ["minute", "interval", "respawn", "every", "spawn time"];

/// Mentions an objective and a time (a clock like 15:00 or a duration word).
fn is_timing(text: &str) -> bool {
    let lower = text.to_lowercase();
    let c: Vec<char> = lower.chars().collect();
    let clock = (1..c.len().saturating_sub(1)).any(|i| c[i] == ':' && c[i - 1].is_ascii_digit() && c[i + 1].is_ascii_digit());
    OBJECTIVE_WORDS.iter().any(|w| lower.contains(w)) && (clock || TIME_WORDS.iter().any(|w| lower.contains(w)))
}

/// Ids of items whose latest mention in `patches` (patch notes, oldest first) removes them from the game.
/// Any later entry for an item, a "New Item" or a plain change, means it is back (Quarterstaff in 7.42).
pub fn removed_items(patches: &[Value]) -> HashSet<i64> {
    let mut removed = HashSet::new();
    for p in patches {
        for item in ["items", "neutral_items"].iter().flat_map(|k| p[*k].as_array().into_iter().flatten()) {
            let Some(id) = item["ability_id"].as_i64().filter(|&id| id > 0) else { continue };
            let notes = item["ability_notes"].as_array().into_iter().flatten().filter_map(|n| n["note"].as_str());
            if notes.map(str::trim).any(|n| n == "Item removed from the game" || n == "Removed") {
                removed.insert(id);
            } else {
                removed.remove(&id);
            }
        }
    }
    removed
}

/// Patch-note lines that mention anything the timer tables encode.
pub fn timing_notes(general: &Value) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::Object(o) => {
                if let Some(note) = o.get("note").and_then(Value::as_str) {
                    let mut text = String::new();
                    let mut in_tag = false;
                    for c in note.chars() {
                        match c {
                            '<' => in_tag = true,
                            '>' => in_tag = false,
                            c if !in_tag => text.push(c),
                            _ => {}
                        }
                    }
                    if is_timing(&text) {
                        out.push(text.trim().to_string());
                    }
                }
                o.values().for_each(|x| walk(x, out));
            }
            _ => {}
        }
    }
    let mut out = vec![];
    walk(general, &mut out);
    out
}

/// Hero and item names become file names, so only `prefix` plus lowercase letters, digits and `_` pass.
fn safe_name(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

struct Api {
    http: reqwest::Client,
    last_opendota: Option<Instant>,
}

impl Api {
    async fn get(&mut self, url: &str) -> anyhow::Result<Value> {
        self.get_as(url).await
    }

    async fn get_as<T: DeserializeOwned>(&mut self, url: &str) -> anyhow::Result<T> {
        let mut backoff = Duration::from_secs(2);
        for _ in 0..6 {
            if url.starts_with(OPENDOTA) {
                if let Some(last) = self.last_opendota {
                    tokio::time::sleep_until((last + OPENDOTA_GAP).into()).await;
                }
                self.last_opendota = Some(Instant::now());
            }
            let r = self.http.get(url).send().await.with_context(|| url.to_string())?;
            let status = r.status();
            if status.is_success() {
                return r.json().await.with_context(|| url.to_string());
            }
            if status != 429 && !status.is_server_error() {
                bail!("{url}: HTTP {status}");
            }
            tokio::time::sleep(backoff).await;
            backoff *= 2;
        }
        bail!("{url}: still rate limited after retries")
    }
}

#[derive(Deserialize)]
struct Lineup {
    w: bool,
    r: [i64; 5],
    d: [i64; 5],
}

#[derive(Deserialize)]
struct Lineups {
    #[serde(default)]
    rows: Vec<Lineup>,
    /// The explorer reports SQL errors and timeouts here, with HTTP 200.
    err: Option<String>,
}

type Pairs = HashMap<(i64, i64), (i64, i64)>;

/// (hero vs enemy, hero with ally, hero alone as (h, h)), each as (games, wins) for the hero.
fn count_pairs(rows: &[Lineup]) -> (Pairs, Pairs, Pairs) {
    let (mut vs, mut with, mut base) = (Pairs::new(), Pairs::new(), Pairs::new());
    let add = |m: &mut Pairs, k, win: bool| {
        let e = m.entry(k).or_default();
        e.0 += 1;
        e.1 += win as i64;
    };
    for l in rows.iter().filter(|l| !l.r.contains(&0) && !l.d.contains(&0)) {
        for (team, foes, win) in [(&l.r, &l.d, l.w), (&l.d, &l.r, !l.w)] {
            for &h in team {
                add(&mut base, (h, h), win);
                foes.iter().for_each(|&e| add(&mut vs, (h, e), win));
                team.iter().filter(|&&a| a != h).for_each(|&a| add(&mut with, (h, a), win));
            }
        }
    }
    (vs, with, base)
}

/// Counts matchups and synergy over the newest public matches of each mode into `hero_pairs`.
async fn pull_pairs(api: &mut Api, db: &Mutex<Connection>, progress: &(dyn Fn(String) + Send + Sync)) -> anyhow::Result<()> {
    for (mode, game_mode, limit) in LINEUPS {
        progress(format!("Matchups from recent {mode:?} games"));
        let sql = format!(
            "SELECT radiant_win w, radiant_team r, dire_team d FROM public_matches \
             WHERE game_mode = {game_mode} AND radiant_team[1] > 0 ORDER BY match_id DESC LIMIT {limit}"
        );
        let url = reqwest::Url::parse_with_params(&format!("{OPENDOTA}/explorer"), [("sql", sql)])?;
        let lineups: Lineups = api.get_as(url.as_str()).await?;
        if let Some(e) = lineups.err {
            bail!("OpenDota explorer: {e}");
        }
        let (vs, with, base) = count_pairs(&lineups.rows);
        let mode = if mode == Mode::Turbo { "turbo" } else { "normal" };
        let mut c = db.lock().unwrap();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM hero_pairs WHERE mode = ?1", [mode])?;
        let mut insert = tx.prepare("INSERT INTO hero_pairs(mode, kind, a, b, games, wins) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
        for (kind, pairs) in [("vs", &vs), ("with", &with), ("base", &base)] {
            for ((a, b), (g, w)) in pairs {
                insert.execute(params![mode, kind, a, b, g, w])?;
            }
        }
        drop(insert);
        tx.commit()?;
    }
    db::kv_set(&db.lock().unwrap(), "pairs_at", &now().to_string())?;
    Ok(())
}

/// Pulls patches, constants, meta stats, portraits, item icons, matchups, per-hero builds and the
/// player's pool. Per-hero data is refetched when older than a week, matchups when older than a day,
/// and both when a new patch appears.
pub async fn sync(
    db: &Mutex<Connection>,
    data: &Path,
    account_id: Option<u32>,
    tables_patch: &str,
    force: bool,
    progress: &(dyn Fn(String) + Send + Sync),
) -> anyhow::Result<()> {
    let mut api = Api {
        // Long enough for the ~30 MB matchup download on a slow line.
        http: reqwest::Client::builder().user_agent("LowRank/0.1").timeout(Duration::from_secs(120)).build()?,
        last_opendota: None,
    };
    let lock = || db.lock().unwrap();

    progress("Checking Dota 2 patches".into());
    let feed = api.get(PATCHES).await?;
    let patches: Vec<(String, i64)> = feed["patches"]
        .as_array()
        .context("patch feed: no patches")?
        .iter()
        .filter_map(|p| Some((p["patch_name"].as_str()?.to_string(), p["patch_timestamp"].as_i64()?)))
        .collect();
    let latest = patches.iter().max_by_key(|p| p.1).map(|p| p.0.clone()).unwrap_or_default();
    let new_patch = {
        let c = lock();
        for (name, ts) in &patches {
            c.execute("INSERT OR REPLACE INTO patches(name, released) VALUES (?1, ?2)", params![name, ts])?;
        }
        db::kv_get(&c, "patch").as_deref() != Some(latest.as_str())
    };
    let stale_before = if force || new_patch { i64::MAX } else { now() - HERO_TTL_SECS };

    // Timer tables are hand-checked per patch; surface what newer patch notes say about timings.
    let tables_ts = patches.iter().find(|p| p.0 == tables_patch).map_or(i64::MAX, |p| p.1);
    let mut newer: Vec<&(String, i64)> = patches.iter().filter(|p| p.1 > tables_ts).collect();
    newer.sort_by_key(|p| p.1);
    let mut timer_notes = vec![];
    for (name, _) in newer {
        progress(format!("Reading {name} patch notes"));
        let notes = api.get(&format!("{PATCHNOTES}{name}")).await?;
        let lines = timing_notes(&notes["general_notes"]).into_iter().chain(timing_notes(&notes["neutral_items"]));
        timer_notes.extend(lines.map(|n| format!("{name}: {n}")));
    }
    db::kv_set(&lock(), "timer_notes", &serde_json::to_string(&timer_notes)?)?;

    // Base win rates come from your medal and its neighbours, the games most like yours.
    let medal = match account_id {
        Some(a) => api.get(&format!("{OPENDOTA}/players/{a}")).await.ok().and_then(|p| p["rank_tier"].as_i64()).map(|t| t / 10),
        None => None,
    };

    // OpenDota's constants keep removed items, and their item builds include games from before the removal;
    // only Valve's patch notes say an item is gone.
    let known: Option<HashSet<i64>> = db::kv_get(&lock(), "removed_items").and_then(|v| serde_json::from_str(&v).ok());
    let removed = match known {
        Some(ids) if !force && !new_patch => ids,
        _ => {
            let mut recent: Vec<&(String, i64)> = patches.iter().filter(|p| p.1 > now() - REMOVALS_LOOKBACK_SECS).collect();
            recent.sort_by_key(|p| p.1);
            let mut notes = vec![];
            for (name, _) in recent {
                progress(format!("Reading {name} item changes"));
                notes.push(api.get(&format!("{PATCHNOTES}{name}")).await?);
            }
            let ids = removed_items(&notes);
            db::kv_set(&lock(), "removed_items", &serde_json::to_string(&ids)?)?;
            ids
        }
    };

    progress("Hero constants".into());
    let heroes = api.get(&format!("{OPENDOTA}/constants/heroes")).await?;
    let stats = api.get(&format!("{OPENDOTA}/heroStats")).await?;
    let items = api.get(&format!("{OPENDOTA}/constants/items")).await?;
    let mut item_names = HashMap::new();
    let mut item_imgs = vec![];
    {
        let mut c = lock();
        let tx = c.transaction()?;
        for h in heroes.as_object().context("heroes")?.values() {
            tx.execute(
                "INSERT INTO heroes(id, name, dname, roles, img, attr) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET name = ?2, dname = ?3, roles = ?4, img = ?5, attr = ?6",
                params![
                    h["id"].as_i64(),
                    h["name"].as_str(),
                    h["localized_name"].as_str(),
                    h["roles"].to_string(),
                    h["img"].as_str(),
                    h["primary_attr"].as_str().unwrap_or("")
                ],
            )?;
        }
        for s in stats.as_array().context("heroStats")? {
            let n = |k: String| s[k].as_i64().unwrap_or(0);
            let (picks, wins) = match medal {
                Some(m) => (m - 1..=m + 1).fold((0, 0), |(p, w), b| (p + n(format!("{b}_pick")), w + n(format!("{b}_win")))),
                None => (n("pub_pick".into()), n("pub_win".into())),
            };
            tx.execute(
                "UPDATE heroes SET pub_picks = ?2, pub_wins = ?3, turbo_picks = ?4, turbo_wins = ?5 WHERE id = ?1",
                params![s["id"].as_i64(), picks, wins, s["turbo_picks"].as_i64(), s["turbo_wins"].as_i64()],
            )?;
        }
        tx.execute("DELETE FROM items", [])?;
        for (key, i) in items.as_object().context("items")? {
            let (Some(id), Some(dname)) = (i["id"].as_i64(), i["dname"].as_str()) else { continue };
            if removed.contains(&id) {
                continue;
            }
            let name = format!("item_{key}");
            let components: Vec<String> =
                i["components"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|c| format!("item_{c}")).collect();
            let cost = i["cost"].as_i64().unwrap_or(0);
            tx.execute(
                "INSERT OR REPLACE INTO items(name, id, dname, cost, assembled, components) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![name, id, dname, cost, !components.is_empty(), serde_json::to_string(&components)?],
            )?;
            if let Some(img) = i["img"].as_str().filter(|_| cost > 0 && !key.starts_with("recipe_")) {
                item_imgs.push((name.clone(), img.to_string()));
            }
            item_names.insert(id.to_string(), name);
        }
        tx.commit()?;
    }

    let rows: Vec<(i64, String, String, i64)> = {
        let c = lock();
        let mut q = c.prepare("SELECT id, name, img, synced_at FROM heroes ORDER BY id")?;
        // Heroes missing benchmarks (added after their last sync) are due regardless of age.
        let rows = q
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<Vec<(i64, String, String, i64)>, _>>()?;
        let mut has_bench = c.prepare("SELECT DISTINCT hero_id FROM benchmarks")?;
        let benched: Vec<i64> = has_bench.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let rows = rows.into_iter().map(|(id, n, img, at)| (id, n, img, if benched.contains(&id) { at } else { 0 })).collect();
        rows
    };

    let (portraits, icons) = (data.join("portraits"), data.join("items"));
    std::fs::create_dir_all(&portraits)?;
    std::fs::create_dir_all(&icons)?;
    let heroes_imgs = rows.iter().map(|(_, n, img, _)| (n, img, "npc_dota_hero_", &portraits));
    let mut images = vec![];
    for (name, img, prefix, dir) in heroes_imgs.chain(item_imgs.iter().map(|(n, img)| (n, img, "item_", &icons))) {
        // Both come from OpenDota: a bad name could escape the image folder, and a path not starting with
        // '/' (e.g. "@host/x") would send the request to another host.
        if !safe_name(name, prefix) || !img.starts_with('/') {
            eprintln!("skipping image for unexpected entry {name:?}");
            continue;
        }
        let file = dir.join(format!("{name}.png"));
        if !file.exists() {
            images.push((file, format!("{CDN}{}", img.split('?').next().unwrap_or_default())));
        }
    }
    for (i, (file, url)) in images.iter().enumerate() {
        progress(format!("Portraits and item icons {}/{}", i + 1, images.len()));
        match async { api.http.get(url).send().await?.error_for_status()?.bytes().await }.await {
            Ok(bytes) => std::fs::write(file, bytes)?,
            Err(e) => eprintln!("image {}: {e}", file.display()),
        }
    }

    let due: Vec<&(i64, String, String, i64)> = rows.iter().filter(|r| r.3 < stale_before).collect();
    for (i, (id, _, _, _)) in due.iter().enumerate() {
        progress(format!("Item builds {}/{}", i + 1, due.len()));
        let builds = api.get(&format!("{OPENDOTA}/heroes/{id}/itemPopularity")).await?;
        let bench = api.get(&format!("{OPENDOTA}/benchmarks?hero_id={id}")).await?;
        let mut c = lock();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM hero_item_builds WHERE hero_id = ?1", [id])?;
        for stage in STAGES {
            for (item_id, n) in builds[stage].as_object().into_iter().flatten() {
                if let Some(item) = item_names.get(item_id) {
                    tx.execute(
                        "INSERT OR REPLACE INTO hero_item_builds(hero_id, stage, item, count) VALUES (?1, ?2, ?3, ?4)",
                        params![id, stage, item, n.as_i64()],
                    )?;
                }
            }
        }
        tx.execute("DELETE FROM benchmarks WHERE hero_id = ?1", [id])?;
        for metric in crate::meta::PACE_METRICS {
            for b in bench["result"][metric].as_array().into_iter().flatten() {
                tx.execute(
                    "INSERT OR REPLACE INTO benchmarks(hero_id, metric, pct, value) VALUES (?1, ?2, ?3, ?4)",
                    params![id, metric, b["percentile"].as_f64(), b["value"].as_f64()],
                )?;
            }
        }
        tx.execute("UPDATE heroes SET synced_at = ?2 WHERE id = ?1", params![id, now()])?;
        tx.commit()?;
    }

    let pairs_at = db::kv_get(&lock(), "pairs_at").and_then(|v| v.parse().ok()).unwrap_or(0);
    if force || new_patch || pairs_at < now() - PAIRS_TTL_SECS {
        // The explorer is a shared service; without it the last counts (or meta win rates alone) still work.
        if let Err(e) = pull_pairs(&mut api, db, progress).await {
            eprintln!("matchups: {e:#}");
        }
    }

    if let Some(account) = account_id {
        progress("Comfort pool".into());
        let pool = api.get(&format!("{OPENDOTA}/players/{account}/heroes")).await?;
        let mut c = lock();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM player_pool", [])?;
        for h in pool.as_array().into_iter().flatten() {
            if h["games"].as_i64().unwrap_or(0) > 0 {
                tx.execute(
                    "INSERT OR REPLACE INTO player_pool(hero_id, games, wins) VALUES (?1, ?2, ?3)",
                    params![h["hero_id"].as_i64(), h["games"].as_i64(), h["win"].as_i64()],
                )?;
            }
        }
        tx.commit()?;
    }

    let c = lock();
    db::kv_set(&c, "patch", &latest)?;
    db::kv_set(&c, "synced_at", &now().to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_cannot_escape_the_image_folders() {
        assert!(safe_name("npc_dota_hero_antimage", "npc_dota_hero_"));
        assert!(safe_name("npc_dota_hero_life_stealer", "npc_dota_hero_"));
        assert!(safe_name("item_travel_boots_2", "item_"));
        for bad in ["npc_dota_hero_", "npc_dota_hero_../../x", "/etc/x", "npc_dota_hero_Axe", "antimage", "npc_dota_hero_a/b"] {
            assert!(!safe_name(bad, "npc_dota_hero_"), "{bad}");
        }
        assert!(!safe_name("item_../x", "item_") && !safe_name("npc_dota_hero_axe", "item_"));
    }

    #[test]
    fn counts_pairs_from_both_sides() {
        let rows: Lineups = serde_json::from_value(json!({ "rows": [
            { "w": true, "r": [1, 2, 3, 4, 5], "d": [6, 7, 8, 9, 10] },
            { "w": false, "r": [1, 6, 11, 12, 13], "d": [2, 14, 15, 16, 17] },
            { "w": true, "r": [0, 0, 0, 0, 0], "d": [0, 0, 0, 0, 0] }
        ]}))
        .unwrap();
        let (vs, with, base) = count_pairs(&rows.rows);
        assert_eq!((vs[&(1, 6)], vs[&(6, 1)]), ((1, 1), (1, 0)));
        assert_eq!((vs[&(1, 2)], vs[&(2, 1)]), ((1, 0), (1, 1)));
        assert_eq!((with[&(1, 2)], with[&(1, 6)], with.get(&(1, 1))), ((1, 1), (1, 0), None));
        assert_eq!((base[&(1, 1)], base[&(2, 2)], base.get(&(0, 0))), ((2, 1), (2, 2), None));
    }

    #[test]
    fn removed_items_follow_the_latest_patch() {
        let removal = |id: i64| json!({ "ability_id": id, "ability_notes": [{ "note": "Item removed from the game" }] });
        let notes = [
            json!({ "items": [removal(10), removal(1125)], "neutral_items": [
                { "ability_id": 1590, "ability_notes": [{ "note": "Removed" }] }] }),
            json!({ "items": [
                { "ability_id": 1854, "ability_notes": [{ "note": "Gaining max stacks requirement for the speedup buff is removed" }] },
                { "ability_id": -1, "ability_notes": [{ "note": "Removed" }] }] }),
            json!({ "items": [
                removal(7),
                { "ability_id": 10, "ability_notes": [{ "note": "Costs 900g" }] },
                { "ability_id": 1955, "title": "<span class=\"New\">New Item</span>", "ability_notes": [] }] }),
        ];
        assert_eq!(removed_items(&notes), HashSet::from([7, 1125, 1590]));
    }

    #[test]
    fn picks_timing_lines_from_patch_notes() {
        let notes = json!([
            { "title": "Runes", "generic": [
                { "note": "Bounty Rune: Spawn interval increased from <b>3</b> minutes to 4 minutes" },
                { "note": "Haste Rune duration is now 22s" } ] },
            { "title": "Heroes", "generic": [{ "note": "Base hero Health increased from 120 to 200" }] },
            { "note": "Roshan gold per player decreased from 135 to 125" },
            { "note": "Spell Lifesteal from multiple copies of the same item now stack additively" },
            { "note": "Tormentor: Initial spawn time decreased from 20:00 to 15:00" },
            { "note": "Tier 2 - 15:00" }
        ]);
        assert_eq!(
            timing_notes(&notes),
            [
                "Bounty Rune: Spawn interval increased from 3 minutes to 4 minutes",
                "Tormentor: Initial spawn time decreased from 20:00 to 15:00",
                "Tier 2 - 15:00"
            ]
        );
    }
}
