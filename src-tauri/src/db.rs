use crate::meta::{Hero, Item, Meta};
use crate::mode::Mode;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS patches(name TEXT PRIMARY KEY, released INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS heroes(
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, dname TEXT NOT NULL, roles TEXT NOT NULL, img TEXT NOT NULL,
  pub_picks INTEGER NOT NULL DEFAULT 0, pub_wins INTEGER NOT NULL DEFAULT 0,
  turbo_picks INTEGER NOT NULL DEFAULT 0, turbo_wins INTEGER NOT NULL DEFAULT 0,
  synced_at INTEGER NOT NULL DEFAULT 0);
DROP TABLE IF EXISTS hero_matchups;
CREATE TABLE IF NOT EXISTS hero_pairs(
  mode TEXT NOT NULL, kind TEXT NOT NULL, a INTEGER NOT NULL, b INTEGER NOT NULL, games INTEGER NOT NULL, wins INTEGER NOT NULL,
  PRIMARY KEY(mode, kind, a, b));
CREATE TABLE IF NOT EXISTS items(
  name TEXT PRIMARY KEY, id INTEGER NOT NULL, dname TEXT NOT NULL, cost INTEGER NOT NULL, assembled INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS hero_item_builds(
  hero_id INTEGER NOT NULL, stage TEXT NOT NULL, item TEXT NOT NULL, count INTEGER NOT NULL,
  PRIMARY KEY(hero_id, stage, item));
CREATE TABLE IF NOT EXISTS benchmarks(
  hero_id INTEGER NOT NULL, metric TEXT NOT NULL, pct REAL NOT NULL, value REAL NOT NULL,
  PRIMARY KEY(hero_id, metric, pct));
CREATE TABLE IF NOT EXISTS player_pool(hero_id INTEGER PRIMARY KEY, games INTEGER NOT NULL, wins INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS kv(key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(path)?;
    c.execute_batch(SCHEMA)?;
    // Added after the first release; fails harmlessly once the column exists.
    let _ = c.execute("ALTER TABLE items ADD COLUMN components TEXT NOT NULL DEFAULT '[]'", []);
    let _ = c.execute("ALTER TABLE heroes ADD COLUMN attr TEXT NOT NULL DEFAULT ''", []);
    Ok(c)
}

pub fn kv_get(c: &Connection, key: &str) -> Option<String> {
    c.query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0)).optional().ok().flatten()
}

pub fn kv_set(c: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    c.execute("INSERT OR REPLACE INTO kv(key, value) VALUES (?1, ?2)", params![key, value]).map(|_| ())
}

pub fn count(c: &Connection, table: &str) -> i64 {
    c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap_or(0)
}

pub fn load_meta(c: &Connection) -> rusqlite::Result<Meta> {
    let mut m = Meta::default();
    let mut q = c.prepare("SELECT id, name, dname, roles, pub_picks, pub_wins, turbo_picks, turbo_wins, attr FROM heroes")?;
    for h in q.query_map([], |r| {
        Ok(Hero {
            id: r.get(0)?,
            name: r.get(1)?,
            dname: r.get(2)?,
            roles: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
            pub_picks: r.get(4)?,
            pub_wins: r.get(5)?,
            turbo_picks: r.get(6)?,
            turbo_wins: r.get(7)?,
            attr: r.get(8)?,
            positions: vec![],
        })
    })? {
        let h = h?;
        m.by_name.insert(h.name.clone(), h.id);
        m.heroes.insert(h.id, h);
    }
    let mut q = c.prepare("SELECT mode, kind, a, b, games, wins FROM hero_pairs")?;
    for row in q.query_map([], |r| {
        let mode = if r.get::<_, String>(0)? == "turbo" { Mode::Turbo } else { Mode::Normal };
        Ok((mode, r.get::<_, String>(1)?, r.get(2)?, r.get(3)?, (r.get(4)?, r.get(5)?)))
    })? {
        let (mode, kind, a, b, gw) = row?;
        match kind.as_str() {
            "vs" => m.vs.insert((mode, a, b), gw),
            "with" => m.with.insert((mode, a, b), gw),
            _ => m.base.insert((mode, a), gw),
        };
    }
    let mut q = c.prepare("SELECT hero_id, games, wins FROM player_pool")?;
    for row in q.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))? {
        let (k, v) = row?;
        m.pool.insert(k, v);
    }
    let mut q = c.prepare("SELECT name, dname, cost, assembled, components FROM items")?;
    for row in q.query_map([], |r| {
        let components = serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default();
        Ok((r.get(0)?, Item { dname: r.get(1)?, cost: r.get(2)?, assembled: r.get(3)?, components }))
    })? {
        let (k, v) = row?;
        m.items.insert(k, v);
    }
    let mut q = c.prepare("SELECT hero_id, metric, pct, value FROM benchmarks ORDER BY pct")?;
    for row in q.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?))))? {
        let (k, v) = row?;
        m.benchmarks.entry(k).or_default().push(v);
    }
    let mut q = c.prepare("SELECT hero_id, stage, item FROM hero_item_builds ORDER BY count DESC")?;
    for row in q.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
        let (hero, stage, item) = row?;
        m.builds.entry((hero, stage)).or_default().push(item);
    }
    Ok(m)
}
