use crate::db;
use anyhow::{bail, Context};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const OPENDOTA: &str = "https://api.opendota.com/api";
const PATCHES: &str = "https://www.dota2.com/datafeed/patchnoteslist?language=english";
const PATCHNOTES: &str = "https://www.dota2.com/datafeed/patchnotes?language=english&version=";
const CDN: &str = "https://cdn.cloudflare.steamstatic.com";
const HERO_TTL_SECS: i64 = 7 * 86400;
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

/// Hero names become file names, so only `npc_dota_hero_` plus lowercase letters, digits and `_` pass.
fn safe_hero_name(name: &str) -> bool {
    name.strip_prefix("npc_dota_hero_")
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

/// Pulls patches, constants, meta stats, portraits, per-hero matchups/builds and the player's pool.
/// Per-hero data is refetched only when older than a week or when a new patch appears.
pub async fn sync(
    db: &Mutex<Connection>,
    portraits: &Path,
    account_id: Option<u32>,
    tables_patch: &str,
    force: bool,
    progress: &(dyn Fn(String) + Send + Sync),
) -> anyhow::Result<()> {
    let mut api = Api {
        http: reqwest::Client::builder().user_agent("LowRank/0.1").timeout(Duration::from_secs(30)).build()?,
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

    progress("Hero constants".into());
    let heroes = api.get(&format!("{OPENDOTA}/constants/heroes")).await?;
    let stats = api.get(&format!("{OPENDOTA}/heroStats")).await?;
    let items = api.get(&format!("{OPENDOTA}/constants/items")).await?;
    let mut item_names = std::collections::HashMap::new();
    {
        let mut c = lock();
        let tx = c.transaction()?;
        for h in heroes.as_object().context("heroes")?.values() {
            tx.execute(
                "INSERT INTO heroes(id, name, dname, roles, img) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET name = ?2, dname = ?3, roles = ?4, img = ?5",
                params![h["id"].as_i64(), h["name"].as_str(), h["localized_name"].as_str(), h["roles"].to_string(), h["img"].as_str()],
            )?;
        }
        for s in stats.as_array().context("heroStats")? {
            tx.execute(
                "UPDATE heroes SET pub_picks = ?2, pub_wins = ?3, turbo_picks = ?4, turbo_wins = ?5 WHERE id = ?1",
                params![s["id"].as_i64(), s["pub_pick"].as_i64(), s["pub_win"].as_i64(), s["turbo_picks"].as_i64(), s["turbo_wins"].as_i64()],
            )?;
        }
        for (key, i) in items.as_object().context("items")? {
            let (Some(id), Some(dname)) = (i["id"].as_i64(), i["dname"].as_str()) else { continue };
            let name = format!("item_{key}");
            tx.execute(
                "INSERT OR REPLACE INTO items(name, id, dname, cost, assembled) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![name, id, dname, i["cost"].as_i64().unwrap_or(0), i["components"].as_array().is_some_and(|c| !c.is_empty())],
            )?;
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

    std::fs::create_dir_all(portraits)?;
    for (i, (_, name, img, _)) in rows.iter().enumerate() {
        // Both come from OpenDota: a bad name could escape the portrait folder, and a path not starting
        // with '/' (e.g. "@host/x") would send the request to another host.
        if !safe_hero_name(name) || !img.starts_with('/') {
            eprintln!("skipping portrait for unexpected hero entry {name:?}");
            continue;
        }
        let file = portraits.join(format!("{name}.png"));
        if file.exists() {
            continue;
        }
        progress(format!("Portraits {}/{}", i + 1, rows.len()));
        let url = format!("{CDN}{}", img.split('?').next().unwrap_or_default());
        match async { api.http.get(&url).send().await?.error_for_status()?.bytes().await }.await {
            Ok(bytes) => std::fs::write(file, bytes)?,
            Err(e) => eprintln!("portrait {name}: {e}"),
        }
    }

    let due: Vec<&(i64, String, String, i64)> = rows.iter().filter(|r| r.3 < stale_before).collect();
    for (i, (id, _, _, _)) in due.iter().enumerate() {
        progress(format!("Matchups and builds {}/{}", i + 1, due.len()));
        let matchups = api.get(&format!("{OPENDOTA}/heroes/{id}/matchups")).await?;
        let builds = api.get(&format!("{OPENDOTA}/heroes/{id}/itemPopularity")).await?;
        let bench = api.get(&format!("{OPENDOTA}/benchmarks?hero_id={id}")).await?;
        let mut c = lock();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM hero_matchups WHERE hero_id = ?1", [id])?;
        for m in matchups.as_array().into_iter().flatten() {
            tx.execute(
                "INSERT OR REPLACE INTO hero_matchups(hero_id, vs_id, games, wins) VALUES (?1, ?2, ?3, ?4)",
                params![id, m["hero_id"].as_i64(), m["games_played"].as_i64(), m["wins"].as_i64()],
            )?;
        }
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
    fn hero_names_cannot_escape_the_portrait_folder() {
        assert!(safe_hero_name("npc_dota_hero_antimage"));
        assert!(safe_hero_name("npc_dota_hero_life_stealer"));
        for bad in ["npc_dota_hero_", "npc_dota_hero_../../x", "/etc/x", "npc_dota_hero_Axe", "antimage", "npc_dota_hero_a/b"] {
            assert!(!safe_hero_name(bad), "{bad}");
        }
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
