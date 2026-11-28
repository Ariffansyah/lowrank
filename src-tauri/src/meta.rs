use crate::gsi::GameState;
use crate::mode::{Mode, Profile};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Default, Clone)]
pub struct Hero {
    pub id: i64,
    pub name: String,
    pub dname: String,
    pub roles: Vec<String>,
    pub pub_picks: i64,
    pub pub_wins: i64,
    pub turbo_picks: i64,
    pub turbo_wins: i64,
}

#[derive(Default, Clone)]
pub struct Item {
    pub dname: String,
    pub cost: i64,
    /// Built from components (as opposed to a component or basic item).
    pub assembled: bool,
}

/// In-memory snapshot of the SQLite tables the HUD reads on every GSI tick.
#[derive(Default)]
pub struct Meta {
    pub heroes: HashMap<i64, Hero>,
    pub by_name: HashMap<String, i64>,
    /// (hero, opponent) -> (games, wins)
    pub matchups: HashMap<(i64, i64), (i64, i64)>,
    pub pool: HashMap<i64, (i64, i64)>,
    pub items: HashMap<String, Item>,
    /// (hero, OpenDota stage key) -> item names, most popular first
    pub builds: HashMap<(i64, String), Vec<String>>,
    /// (hero, metric) -> (percentile 0-1, value), ascending
    pub benchmarks: HashMap<(i64, String), Vec<(f64, f64)>>,
}

#[derive(Deserialize, Default)]
pub struct Counters {
    pub tags: HashMap<String, CounterTag>,
    pub heroes: HashMap<String, Vec<String>>,
}

#[derive(Deserialize)]
pub struct CounterTag {
    pub items: Vec<String>,
    pub tip: String,
}

// OpenDota matchup samples are small (median ~40 games), so shrink hard toward 50%.
const PRIOR_GAMES: f64 = 100.0;

/// Win rate minus 50%, shrunk toward zero when the sample is small.
fn edge(wins: i64, games: i64) -> f64 {
    (wins as f64 + PRIOR_GAMES / 2.0) / (games as f64 + PRIOR_GAMES) - 0.5
}

const ROLE_GAPS: [&str; 5] = ["Carry", "Support", "Initiator", "Disabler", "Durable"];

#[derive(Serialize, Clone, Debug)]
pub struct Suggestion {
    pub name: String,
    pub dname: String,
    pub score: f64,
    pub tags: Vec<&'static str>,
}

/// Score(h) = sum Advantage(h, enemy) + role-gap synergy with allies + mode meta win rate + comfort.
/// `blind` is Turbo hero selection: enemies are hidden, so meta and self-sufficiency weigh more.
pub fn suggest(meta: &Meta, allies: &[i64], enemies: &[i64], mode: Mode, blind: bool) -> Vec<Suggestion> {
    let covered: HashSet<&str> = allies
        .iter()
        .filter_map(|a| meta.heroes.get(a))
        .flat_map(|h| h.roles.iter().map(String::as_str))
        .collect();
    let mut out: Vec<Suggestion> = meta
        .heroes
        .values()
        .filter(|h| !allies.contains(&h.id) && !enemies.contains(&h.id))
        .map(|h| {
            let mut tags = vec![];
            let counter: f64 =
                enemies.iter().filter_map(|e| meta.matchups.get(&(h.id, *e))).map(|&(g, w)| edge(w, g)).sum();
            if counter > 0.03 {
                tags.push("counter");
            }
            let fills = if allies.is_empty() {
                0
            } else {
                ROLE_GAPS.iter().filter(|r| !covered.contains(**r) && h.roles.iter().any(|x| x == *r)).count()
            };
            if fills > 0 {
                tags.push("synergy");
            }
            let meta_edge = match mode {
                Mode::Turbo => edge(h.turbo_wins, h.turbo_picks),
                Mode::Normal => edge(h.pub_wins, h.pub_picks),
            };
            if meta_edge > 0.02 {
                tags.push("meta");
            }
            let comfort = meta.pool.get(&h.id).map_or(0.0, |&(g, w)| {
                let weight = g.min(40) as f64 / 40.0;
                weight * (0.03 + 0.1 * (w as f64 / g.max(1) as f64 - 0.5))
            });
            if meta.pool.get(&h.id).is_some_and(|&(g, _)| g >= 5) {
                tags.push("comfort");
            }
            let self_sufficient = blind && h.roles.iter().any(|r| r == "Durable" || r == "Escape");
            if self_sufficient {
                tags.push("self-sufficient");
            }
            let score = counter
                + 0.01 * fills as f64
                + meta_edge * if blind { 1.0 } else { 0.5 }
                + comfort
                + if self_sufficient { 0.01 } else { 0.0 };
            Suggestion { name: h.name.clone(), dname: h.dname.clone(), score, tags }
        })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(8);
    out
}

#[derive(Serialize, Clone, Debug)]
pub struct LaneTip {
    pub dname: String,
    /// My hero's win-rate edge against this enemy, when known.
    pub edge: Option<f64>,
    pub tips: Vec<String>,
}

pub fn lane_tips(meta: &Meta, counters: &Counters, me: Option<i64>, enemies: &[i64]) -> Vec<LaneTip> {
    enemies
        .iter()
        .filter_map(|e| meta.heroes.get(e))
        .map(|h| LaneTip {
            dname: h.dname.clone(),
            edge: me.and_then(|m| meta.matchups.get(&(m, h.id))).map(|&(g, w)| edge(w, g)),
            tips: counters
                .heroes
                .get(&h.name)
                .into_iter()
                .flatten()
                .filter_map(|t| counters.tags.get(t))
                .map(|t| t.tip.clone())
                .collect(),
        })
        .collect()
}

#[derive(Serialize, Clone, Debug)]
pub struct CounterItem {
    pub name: String,
    pub dname: String,
    pub vs: Vec<String>,
}

pub fn counter_items(meta: &Meta, counters: &Counters, enemies: &[i64]) -> Vec<CounterItem> {
    let mut out: Vec<CounterItem> = vec![];
    for h in enemies.iter().filter_map(|e| meta.heroes.get(e)) {
        let tags = counters.heroes.get(&h.name).into_iter().flatten();
        for item in tags.filter_map(|t| counters.tags.get(t)).flat_map(|t| &t.items) {
            match out.iter_mut().find(|c| &c.name == item) {
                Some(c) if !c.vs.contains(&h.dname) => c.vs.push(h.dname.clone()),
                Some(_) => {}
                None => out.push(CounterItem { name: item.clone(), dname: item_dname(meta, item), vs: vec![h.dname.clone()] }),
            }
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.vs.len()));
    out.truncate(5);
    out
}

pub fn item_dname(meta: &Meta, name: &str) -> String {
    meta.items.get(name).map_or_else(|| name.trim_start_matches("item_").replace('_', " "), |i| i.dname.clone())
}

#[derive(Serialize, Clone, Debug)]
pub struct ItemPick {
    pub name: String,
    pub dname: String,
    pub cost: i64,
    /// Seconds until affordable at the current GPM; 0 means buy now.
    pub eta: Option<i64>,
}

pub const SHARD: &str = "item_aghanims_shard";

pub fn item_plan(meta: &Meta, p: &Profile, hero: i64, gs: &GameState) -> (String, Vec<ItemPick>) {
    // GSI holds the clock at 0 through strategy time, which is still the starting-items stage.
    let starting = gs.clock <= 0;
    let stage = if starting { p.stages.first() } else { p.stages.iter().find(|s| gs.clock < s.until) };
    let Some(stage) = stage.or(p.stages.last()) else {
        return (String::new(), vec![]);
    };
    // Turbo's filler rules are for later purchases; the 600 starting gold still goes on tangos and branches.
    let filler = |n: &String, i: &Item| {
        !starting && (p.skip_items.contains(n) || (!p.boost_items.contains(n) && !i.assembled && i.cost < p.core_min_cost))
    };
    let shard = SHARD.to_string();
    let has_boots = gs.items.iter().any(|i| p.boost_items.contains(i));
    let mut names: Vec<&String> = vec![];
    for key in &stage.keys {
        for n in meta.builds.get(&(hero, key.clone())).into_iter().flatten() {
            let skip = names.contains(&n)
                || gs.items.contains(n)
                || (has_boots && p.boost_items.contains(n))
                || meta.items.get(n).is_none_or(|i| i.cost == 0 || filler(n, i));
            if !skip {
                names.push(n);
            }
        }
    }
    names.sort_by_key(|n| !p.boost_items.contains(*n));
    if p.shard_priority && gs.clock >= p.shard_at && !gs.has_shard && meta.items.contains_key(SHARD) {
        names.retain(|n| *n != SHARD);
        names.insert(0, &shard);
    }
    let picks = names
        .into_iter()
        .take(6)
        .map(|n| {
            let cost = meta.items[n].cost;
            let eta = if gs.gold >= cost {
                Some(0)
            } else {
                (gs.gpm > 0).then(|| (cost - gs.gold) * 60 / gs.gpm)
            };
            ItemPick { name: n.clone(), dname: item_dname(meta, n), cost, eta }
        })
        .collect();
    (stage.label.clone(), picks)
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Pace {
    pub label: &'static str,
    pub value: String,
    /// Share of public games on this hero you are currently ahead of, in percent.
    pub pct: i64,
}

pub const PACE_METRICS: [&str; 3] = ["gold_per_min", "xp_per_min", "last_hits_per_min"];

/// Live GPM / XPM / last hits per minute against OpenDota's benchmarks for the hero.
/// Benchmarks come from normal games, so callers skip this in Turbo.
pub fn pace(meta: &Meta, hero: i64, gs: &GameState) -> Vec<Pace> {
    if gs.clock < 120 {
        return vec![];
    }
    let lh = gs.last_hits as f64 * 60.0 / gs.clock as f64;
    [("GPM", PACE_METRICS[0], gs.gpm as f64), ("XPM", PACE_METRICS[1], gs.xpm as f64), ("LH/min", PACE_METRICS[2], lh)]
        .into_iter()
        .filter_map(|(label, metric, ours)| {
            let table = meta.benchmarks.get(&(hero, metric.to_string()))?;
            let pct = table.iter().take_while(|(_, v)| *v <= ours).last().map_or(0.0, |(p, _)| *p);
            let value = if label == "LH/min" { format!("{ours:.1}") } else { format!("{ours:.0}") };
            Some(Pace { label, value, pct: (pct * 100.0).round() as i64 })
        })
        .collect()
}

#[derive(Serialize, Clone, Debug)]
pub struct TeamItems {
    pub dname: String,
    pub items: Vec<String>,
}

// Teammates only need the headline items, never components, whatever the mode.
const TEAM_CORE_MIN_COST: i64 = 2000;

/// Next core items for each teammate. GSI only exposes your own gold and inventory, so these are
/// the popular picks for their hero at the current stage, not a read of what they own.
pub fn team_items(meta: &Meta, p: &Profile, allies: &[i64], clock: i64) -> Vec<TeamItems> {
    // has_shard keeps the Turbo shard push, a personal timing call, out of teammates' lists.
    // Starting items are cheap filler, so teammates' lists begin at the first laning stage.
    let gs = GameState { clock: clock.max(1), has_shard: true, ..Default::default() };
    let p = Profile { core_min_cost: p.core_min_cost.max(TEAM_CORE_MIN_COST), ..p.clone() };
    allies
        .iter()
        .filter_map(|a| meta.heroes.get(a))
        .map(|h| TeamItems {
            dname: h.dname.clone(),
            items: item_plan(meta, &p, h.id, &gs).1.into_iter().take(3).map(|i| i.dname).collect(),
        })
        .filter(|t| !t.items.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mode::Profiles;

    fn hero(id: i64, name: &str, roles: &[&str]) -> Hero {
        Hero {
            id,
            name: format!("npc_dota_hero_{name}"),
            dname: name.into(),
            roles: roles.iter().map(|r| r.to_string()).collect(),
            pub_picks: 1000,
            pub_wins: 500,
            turbo_picks: 1000,
            turbo_wins: 500,
        }
    }

    fn meta() -> Meta {
        let mut m = Meta::default();
        for h in [
            hero(1, "a", &["Carry"]),
            hero(2, "b", &["Support"]),
            hero(3, "c", &["Initiator", "Durable"]),
            hero(4, "d", &["Carry"]),
            hero(5, "e", &["Nuker"]),
        ] {
            m.by_name.insert(h.name.clone(), h.id);
            m.heroes.insert(h.id, h);
        }
        m.matchups.insert((4, 5), (1000, 600));
        m.matchups.insert((2, 5), (1000, 420));
        m.heroes.get_mut(&2).unwrap().turbo_wins = 600;
        for (n, cost, assembled) in [
            ("item_boots", 500, false),
            ("item_power_treads", 1400, true),
            ("item_bracer", 505, true),
            ("item_broadsword", 1000, false),
            ("item_blink", 2250, false),
            (SHARD, 1400, false),
        ] {
            m.items.insert(n.into(), Item { dname: n.into(), cost, assembled });
        }
        let early = ["item_bracer", "item_broadsword", "item_boots", "item_blink"].map(String::from).to_vec();
        m.builds.insert((1, "early_game_items".into()), early);
        m.builds.insert((1, "mid_game_items".into()), vec!["item_power_treads".into()]);
        m
    }

    #[test]
    fn counterpick_ranks_matchup_winner_first() {
        let m = meta();
        let s = suggest(&m, &[1], &[5], Mode::Normal, false);
        assert_eq!(s[0].dname, "d");
        assert!(s[0].tags.contains(&"counter"));
        assert!(s.iter().all(|x| x.dname != "a" && x.dname != "e"));
        assert!(s.iter().position(|x| x.dname == "b") > s.iter().position(|x| x.dname == "c"));
    }

    #[test]
    fn turbo_blind_uses_meta_not_enemies() {
        let m = meta();
        let s = suggest(&m, &[], &[], Mode::Turbo, true);
        assert_eq!(s[0].dname, "b");
        assert!(s.iter().find(|x| x.dname == "c").unwrap().tags.contains(&"self-sufficient"));
    }

    #[test]
    fn turbo_items_skip_filler_and_push_boots_and_shard() {
        let m = meta();
        let p: Profiles = serde_json::from_str(include_str!("../data/modes.json")).unwrap();
        let mut gs = GameState { clock: 300, gold: 600, gpm: 600, ..Default::default() };
        let (stage, picks) = item_plan(&m, &p.turbo, 1, &gs);
        let names: Vec<&str> = picks.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(stage, "Boots + Core");
        assert_eq!(names, ["item_boots", "item_power_treads", "item_blink"]);
        assert_eq!((picks[0].eta, picks[2].eta), (Some(0), Some(165)));

        gs.clock = 460;
        gs.items = vec!["item_power_treads".into()];
        let names: Vec<String> = item_plan(&m, &p.turbo, 1, &gs).1.into_iter().map(|p| p.name).collect();
        assert_eq!(names, [SHARD, "item_blink"]);

        let (_, normal) = item_plan(&m, &p.normal, 1, &GameState { clock: 300, ..Default::default() });
        assert!(normal.iter().any(|p| p.name == "item_bracer"));
        assert!(normal.iter().any(|p| p.name == "item_broadsword"));
    }

    #[test]
    fn strategy_time_shows_starting_items() {
        let mut m = meta();
        m.items.insert("item_tango".into(), Item { dname: "Tango".into(), cost: 90, assembled: false });
        m.builds.insert((1, "start_game_items".into()), vec!["item_tango".into(), "item_blink".into()]);
        let p: Profiles = serde_json::from_str(include_str!("../data/modes.json")).unwrap();
        let gs = GameState { clock: 0, gold: 600, ..Default::default() };
        for profile in [&p.normal, &p.turbo] {
            let (stage, picks) = item_plan(&m, profile, 1, &gs);
            let got: Vec<(&str, Option<i64>)> = picks.iter().map(|i| (i.name.as_str(), i.eta)).collect();
            assert_eq!((stage.as_str(), got), ("Starting", vec![("item_tango", Some(0)), ("item_blink", None)]));
        }
        assert_eq!(item_plan(&m, &p.normal, 1, &GameState { clock: 300, ..gs }).0, "Early Laning");
    }

    #[test]
    fn pace_ranks_against_benchmarks() {
        let mut m = meta();
        let curve = vec![(0.1, 300.0), (0.5, 450.0), (0.9, 600.0)];
        m.benchmarks.insert((1, "gold_per_min".into()), curve);
        m.benchmarks.insert((1, "last_hits_per_min".into()), vec![(0.1, 2.0), (0.5, 5.0)]);
        let gs = GameState { clock: 600, gpm: 500, last_hits: 40, ..Default::default() };
        let p = pace(&m, 1, &gs);
        assert_eq!(p[0], Pace { label: "GPM", value: "500".into(), pct: 50 });
        assert_eq!(p[1], Pace { label: "LH/min", value: "4.0".into(), pct: 10 });
        assert!(pace(&m, 1, &GameState { clock: 60, ..gs }).is_empty());
    }

    #[test]
    fn team_items_skip_unknown_heroes_and_shard() {
        let m = meta();
        let p: Profiles = serde_json::from_str(include_str!("../data/modes.json")).unwrap();
        let team = team_items(&m, &p.turbo, &[1, 2, 99], 460);
        assert_eq!(team.len(), 1);
        assert_eq!(team[0].dname, "a");
        assert_eq!(team[0].items, ["item_boots", "item_power_treads", "item_blink"]);
        assert_eq!(team_items(&m, &p.normal, &[1], -60)[0].items, ["item_bracer", "item_blink"]);
    }
}
