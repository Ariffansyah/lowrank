use crate::gsi::GameState;
use crate::mode::{Mode, Profile, Roles};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Default, Clone)]
pub struct Hero {
    pub id: i64,
    pub name: String,
    pub dname: String,
    pub roles: Vec<String>,
    /// Primary attribute as OpenDota names it: "str", "agi", "int" or "all".
    pub attr: String,
    /// Picks and wins in your rank bracket (all public games when the rank is unknown).
    pub pub_picks: i64,
    pub pub_wins: i64,
    pub turbo_picks: i64,
    pub turbo_wins: i64,
    /// Positions 1-5 the hero is played at, most common first; empty when unknown.
    pub positions: Vec<u8>,
}

#[derive(Default, Clone)]
pub struct Item {
    pub dname: String,
    pub cost: i64,
    /// Built from components (as opposed to a component or basic item).
    pub assembled: bool,
    pub components: Vec<String>,
}

/// In-memory snapshot of the SQLite tables the HUD reads on every GSI tick.
#[derive(Default)]
pub struct Meta {
    pub heroes: HashMap<i64, Hero>,
    pub by_name: HashMap<String, i64>,
    /// (mode, hero, enemy) -> (games, wins) in recent public matches
    pub vs: HashMap<(Mode, i64, i64), (i64, i64)>,
    /// (mode, hero, ally) -> (games, wins) in the same matches
    pub with: HashMap<(Mode, i64, i64), (i64, i64)>,
    /// (mode, hero) -> (games, wins) in the same matches; the baseline `vs` and `with` are measured against
    pub base: HashMap<(Mode, i64), (i64, i64)>,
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

// Measured on 7.42 public matches, true effects spread about 1.1% per matchup and 0.8% per ally pair,
// so a pair needs this many games before its own record outweighs "no effect".
const PRIOR_VS: f64 = 2000.0;
const PRIOR_WITH: f64 = 4000.0;
const PRIOR_BASE: f64 = 300.0;

/// Win rate minus 50%, shrunk toward zero when the sample is small.
fn edge(wins: i64, games: i64) -> f64 {
    (wins as f64 + PRIOR_BASE / 2.0) / (games as f64 + PRIOR_BASE) - 0.5
}

/// Wins above what `expected` predicts, per game, shrunk toward zero by `prior` games.
fn excess((games, wins): (i64, i64), expected: f64, prior: f64) -> f64 {
    (wins as f64 - games as f64 * expected) / (games as f64 + prior)
}

impl Meta {
    fn sample_wr(&self, mode: Mode, h: i64) -> f64 {
        self.base.get(&(mode, h)).map_or(0.5, |&(g, w)| 0.5 + edge(w, g))
    }

    /// How much better `h` does against `enemy` than both heroes' own win rates predict.
    pub fn matchup(&self, mode: Mode, h: i64, enemy: i64) -> Option<f64> {
        let expected = self.sample_wr(mode, h) - self.sample_wr(mode, enemy) + 0.5;
        self.vs.get(&(mode, h, enemy)).map(|&p| excess(p, expected, PRIOR_VS))
    }

    /// How much better `h` does next to `ally` than both heroes' own win rates predict.
    pub fn synergy(&self, mode: Mode, h: i64, ally: i64) -> Option<f64> {
        let expected = self.sample_wr(mode, h) + self.sample_wr(mode, ally) - 0.5;
        self.with.get(&(mode, h, ally)).map(|&p| excess(p, expected, PRIOR_WITH))
    }
}

/// Positions for a team, in order. `fixed` positions (yours, when set) are kept; everyone else gets the
/// spot closest to where their hero is usually played, without two heroes sharing one. At most 5 heroes.
pub fn assign_positions(meta: &Meta, team: &[(i64, Option<u8>)]) -> Vec<u8> {
    let costs: Vec<[u32; 5]> = team
        .iter()
        .take(5)
        .map(|&(h, fixed)| {
            std::array::from_fn(|i| {
                let p = i as u8 + 1;
                let usual = meta.heroes.get(&h).map(|x| x.positions.as_slice()).unwrap_or_default();
                match fixed {
                    Some(f) => if f == p { 0 } else { 100 },
                    None if usual.is_empty() => 3,
                    None => usual.iter().position(|&u| u == p).map_or(10, |r| r as u32),
                }
            })
        })
        .collect();
    fn best(costs: &[[u32; 5]], used: u8) -> (u32, Vec<u8>) {
        let Some((first, rest)) = costs.split_first() else { return (0, vec![]) };
        (0..5u8)
            .filter(|p| used & (1 << p) == 0)
            .map(|p| {
                let (c, mut ps) = best(rest, used | 1 << p);
                ps.insert(0, p + 1);
                (c.saturating_add(first[p as usize]), ps)
            })
            .min_by_key(|x| x.0)
            .unwrap_or((u32::MAX, vec![]))
    }
    best(&costs, 0).1
}

#[derive(Serialize, Clone, Debug)]
pub struct Suggestion {
    pub name: String,
    pub dname: String,
    /// The open position this hero would play.
    pub pos: Option<u8>,
    /// Plays one of the open positions.
    pub fits: bool,
    /// Estimated change in win chance (0.03 = +3 points): the sum of the four parts below.
    pub score: f64,
    pub meta: f64,
    pub counter: f64,
    pub synergy: f64,
    pub comfort: f64,
    /// Enemies it does notably well (+) or badly (-) against, best first.
    pub vs: Vec<(String, f64)>,
    /// Allies it pairs notably well with.
    pub with: Vec<(String, f64)>,
}

// Smaller matchup or synergy effects are left out of the reasons shown with a pick.
const NOTABLE: f64 = 0.004;
// Per-position win rates are not public, so a hero's less common position costs a flat penalty per step.
const OFF_ROLE: f64 = 0.01;

/// Score(h) = bracket win rate + matchups against enemies + synergy with allies + comfort, all as
/// win-chance edges, for every hero not picked yet. A hero that plays none of the `open` positions (any
/// position when empty) gets `fits: false` and the off-role penalty for one step past its last position.
/// Turbo hides enemy picks, so callers pass no enemies there.
pub fn rate(meta: &Meta, allies: &[i64], enemies: &[i64], mode: Mode, open: &[u8]) -> Vec<Suggestion> {
    let named = |others: &[i64], f: &dyn Fn(i64) -> Option<f64>| -> Vec<(String, f64)> {
        others.iter().filter_map(|o| Some((meta.heroes.get(o)?.dname.clone(), f(*o)?))).collect()
    };
    meta.heroes
        .values()
        .filter(|h| !allies.contains(&h.id) && !enemies.contains(&h.id))
        .map(|h| {
            let (pos, off_role, fits) = match h.positions.iter().position(|p| open.is_empty() || open.contains(p)) {
                Some(i) => (Some(h.positions[i]), i, true),
                None => (None, h.positions.len(), h.positions.is_empty()),
            };
            let mut vs = named(enemies, &|e| meta.matchup(mode, h.id, e));
            let mut with = named(allies, &|a| meta.synergy(mode, h.id, a));
            let counter: f64 = vs.iter().map(|x| x.1).sum();
            let synergy: f64 = with.iter().map(|x| x.1).sum();
            let meta_edge = match mode {
                Mode::Turbo => edge(h.turbo_wins, h.turbo_picks),
                Mode::Normal => edge(h.pub_wins, h.pub_picks),
            };
            let comfort = meta.pool.get(&h.id).map_or(0.0, |&(g, w)| {
                let weight = g.min(40) as f64 / 40.0;
                weight * (0.03 + 0.1 * (w as f64 / g.max(1) as f64 - 0.5))
            });
            vs.retain(|x| x.1.abs() >= NOTABLE);
            vs.sort_by(|a, b| b.1.total_cmp(&a.1));
            with.retain(|x| x.1 >= NOTABLE);
            with.sort_by(|a, b| b.1.total_cmp(&a.1));
            Suggestion {
                name: h.name.clone(),
                dname: h.dname.clone(),
                pos,
                fits,
                score: meta_edge + counter + synergy + comfort - OFF_ROLE * off_role as f64,
                meta: meta_edge,
                counter,
                synergy,
                comfort,
                vs,
                with,
            }
        })
        .collect()
}

/// The best six of `rate` among heroes that play an open position.
pub fn suggest(meta: &Meta, allies: &[i64], enemies: &[i64], mode: Mode, open: &[u8]) -> Vec<Suggestion> {
    let mut out: Vec<Suggestion> = rate(meta, allies, enemies, mode, open).into_iter().filter(|s| s.fits).collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    // With several positions open, each gets its share of the list before the best of the rest fill it.
    let share = 6 / open.len().clamp(1, 6);
    let mut seen: HashMap<Option<u8>, usize> = HashMap::new();
    let (mut top, rest): (Vec<Suggestion>, Vec<Suggestion>) = out.into_iter().partition(|s| {
        let n = seen.entry(s.pos).or_default();
        *n += 1;
        *n <= share
    });
    top.truncate(6);
    top.extend(rest.into_iter().take(6 - top.len()));
    top.sort_by(|a, b| b.score.total_cmp(&a.score));
    top
}

/// Heroes in the order Dota's picker shows them when sorted by attribute: strength, agility, intelligence
/// and universal groups, each by English name.
pub fn picker_groups(meta: &Meta) -> Vec<Vec<&Hero>> {
    ["str", "agi", "int", "all"]
        .iter()
        .map(|a| {
            let mut group: Vec<&Hero> = meta.heroes.values().filter(|h| h.attr == *a).collect();
            group.sort_by_cached_key(|h| h.dname.to_lowercase());
            group
        })
        .collect()
}

#[derive(Serialize, Clone, Debug)]
pub struct LaneTip {
    pub name: String,
    pub dname: String,
    /// My hero's win-rate edge against this enemy, when known.
    pub edge: Option<f64>,
    pub tips: Vec<String>,
}

pub fn lane_tips(meta: &Meta, counters: &Counters, mode: Mode, me: Option<i64>, enemies: &[i64]) -> Vec<LaneTip> {
    enemies
        .iter()
        .filter_map(|e| meta.heroes.get(e))
        .map(|h| LaneTip {
            name: h.name.clone(),
            dname: h.dname.clone(),
            edge: me.and_then(|m| meta.matchup(mode, m, h.id)),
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
        // Skip counter items a patch removed (once item data exists to tell).
        let current = |i: &&String| meta.items.is_empty() || meta.items.contains_key(*i);
        for item in tags.filter_map(|t| counters.tags.get(t)).flat_map(|t| &t.items).filter(current) {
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

/// What to buy next at the current stage. `pos` (1-5), when known, keeps support items away from cores
/// and core items away from supports.
pub fn item_plan(meta: &Meta, p: &Profile, roles: &Roles, pos: Option<u8>, hero: i64, gs: &GameState) -> (String, Vec<ItemPick>) {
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
    let off_role = |n: &String| match pos {
        Some(4 | 5) => roles.core_only.contains(n) || (!starting && !roles.support_items.contains(n)),
        Some(_) => roles.support_only.contains(n),
        None => false,
    };
    let listed: Vec<&String> =
        stage.keys.iter().flat_map(|k| meta.builds.get(&(hero, k.clone())).into_iter().flatten()).collect();
    // Components are bought on the way to a finished item listed beside them, so only that item shows.
    let part_of_listed = |n: &String| listed.iter().any(|m| meta.items.get(*m).is_some_and(|i| i.components.contains(n)));
    let has_boots = gs.items.iter().any(|i| p.boost_items.contains(i));
    let pick = |by_role: bool| {
        let mut names: Vec<&String> = vec![];
        for &n in &listed {
            let skip = names.contains(&n)
                || gs.items.contains(n)
                || (has_boots && p.boost_items.contains(n))
                || part_of_listed(n)
                || (by_role && off_role(n))
                || meta.items.get(n).is_none_or(|i| i.cost == 0 || filler(n, i));
            if !skip {
                names.push(n);
            }
        }
        names
    };
    // A hero rarely played in this role may have no matching items; its usual build beats an empty list.
    let mut names = pick(true);
    if names.is_empty() {
        names = pick(false);
    }
    names.sort_by_key(|n| !p.boost_items.contains(*n));
    let shard = SHARD.to_string();
    if p.shard_priority && gs.clock >= p.shard_at && !gs.has_shard && meta.items.contains_key(SHARD) {
        names.retain(|n| *n != SHARD);
        names.insert(0, &shard);
    }
    let picks = names
        .into_iter()
        .take(6)
        .map(|n| {
            let i = &meta.items[n];
            // Components already carried count toward the finished item.
            let owned: i64 = i.components.iter().filter(|c| gs.items.contains(c)).filter_map(|c| meta.items.get(c)).map(|c| c.cost).sum();
            let cost = (i.cost - owned).max(0);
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
    pub pos: Option<u8>,
    pub items: Vec<String>,
}

// Teammates only need the headline items, never components, whatever the mode.
const TEAM_CORE_MIN_COST: i64 = 2000;

/// Next core items for each teammate (hero, position). GSI only exposes your own gold and inventory, so
/// these are the popular picks for their hero at the current stage, not a read of what they own.
pub fn team_items(meta: &Meta, p: &Profile, roles: &Roles, team: &[(i64, Option<u8>)], clock: i64) -> Vec<TeamItems> {
    // has_shard keeps the Turbo shard push, a personal timing call, out of teammates' lists.
    // Starting items are cheap filler, so teammates' lists begin at the first laning stage.
    let gs = GameState { clock: clock.max(1), has_shard: true, ..Default::default() };
    let p = Profile { core_min_cost: p.core_min_cost.max(TEAM_CORE_MIN_COST), ..p.clone() };
    team.iter()
        .filter_map(|&(a, pos)| Some((meta.heroes.get(&a)?, pos)))
        .map(|(h, pos)| TeamItems {
            dname: h.dname.clone(),
            pos,
            items: item_plan(meta, &p, roles, pos, h.id, &gs).1.into_iter().take(3).map(|i| i.dname).collect(),
        })
        .filter(|t| !t.items.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mode::Profiles;

    fn hero(id: i64, name: &str, positions: &[u8]) -> Hero {
        Hero {
            id,
            name: format!("npc_dota_hero_{name}"),
            dname: name.into(),
            pub_picks: 1000,
            pub_wins: 500,
            turbo_picks: 1000,
            turbo_wins: 500,
            positions: positions.to_vec(),
            ..Default::default()
        }
    }

    fn item(dname: &str, cost: i64, components: &[&str]) -> Item {
        let components: Vec<String> = components.iter().map(|c| c.to_string()).collect();
        Item { dname: dname.into(), cost, assembled: !components.is_empty(), components }
    }

    fn meta() -> Meta {
        let mut m = Meta::default();
        for h in [hero(1, "a", &[1]), hero(2, "b", &[5, 4]), hero(3, "c", &[3]), hero(4, "d", &[1, 2]), hero(5, "e", &[2])] {
            m.by_name.insert(h.name.clone(), h.id);
            m.base.insert((Mode::Normal, h.id), (10_000, 5_000));
            m.heroes.insert(h.id, h);
        }
        m.vs.insert((Mode::Normal, 4, 5), (3000, 1800));
        m.vs.insert((Mode::Normal, 2, 5), (3000, 1260));
        m.with.insert((Mode::Normal, 3, 1), (4000, 2400));
        m.heroes.get_mut(&2).unwrap().turbo_wins = 600;
        for (n, cost, assembled) in [
            ("item_boots", 500, false),
            ("item_power_treads", 1400, true),
            ("item_bracer", 505, true),
            ("item_broadsword", 1000, false),
            ("item_blink", 2250, false),
            (SHARD, 1400, false),
        ] {
            m.items.insert(n.into(), Item { dname: n.into(), cost, assembled, components: vec![] });
        }
        let early = ["item_bracer", "item_broadsword", "item_boots", "item_blink"].map(String::from).to_vec();
        m.builds.insert((1, "early_game_items".into()), early);
        m.builds.insert((1, "mid_game_items".into()), vec!["item_power_treads".into()]);
        m
    }

    #[test]
    fn counterpick_ranks_matchup_winner_first() {
        let m = meta();
        let s = suggest(&m, &[1], &[5], Mode::Normal, &[]);
        assert_eq!(s[0].dname, "d");
        assert!(s[0].counter > 0.05 && s[0].vs[0].0 == "e");
        assert!(s.iter().all(|x| x.dname != "a" && x.dname != "e"));
        let b = s.iter().find(|x| x.dname == "b").unwrap();
        assert!(b.counter < 0.0 && b.vs[0].1 < 0.0);
        let c = s.iter().find(|x| x.dname == "c").unwrap();
        assert!(c.synergy > 0.0 && c.with[0].0 == "a");
        assert!(s.iter().position(|x| x.dname == "b") > s.iter().position(|x| x.dname == "c"));
    }

    #[test]
    fn picks_only_heroes_for_the_open_positions() {
        let m = meta();
        let names = |open: &[u8]| -> Vec<(String, Option<u8>)> {
            suggest(&m, &[], &[], Mode::Normal, open).into_iter().map(|s| (s.dname, s.pos)).collect()
        };
        assert_eq!(names(&[5]), [("b".to_string(), Some(5))]);
        let mid = names(&[2]);
        assert_eq!(mid.len(), 2);
        // d plays mid as its second position, so e's main position ranks first.
        assert_eq!(mid[0], ("e".to_string(), Some(2)));
    }

    #[test]
    fn every_open_position_gets_picks() {
        let mut m = meta();
        for id in 6..12 {
            m.heroes.insert(id, Hero { pub_wins: 600, ..hero(id, &format!("carry{id}"), &[1]) });
        }
        let s = suggest(&m, &[], &[], Mode::Normal, &[1, 2]);
        assert_eq!(s.len(), 6);
        assert!(s.iter().any(|x| x.dname == "e"));
        assert!(s.windows(2).all(|w| w[0].score >= w[1].score));
        assert!(suggest(&m, &[], &[], Mode::Normal, &[1]).iter().all(|x| x.pos == Some(1)));
    }

    #[test]
    fn rates_off_role_heroes_too() {
        let m = meta();
        let r = rate(&m, &[1], &[], Mode::Normal, &[5]);
        assert_eq!(r.len(), 4);
        let (b, c) = (r.iter().find(|x| x.dname == "b").unwrap(), r.iter().find(|x| x.dname == "c").unwrap());
        assert!(b.fits && !c.fits && c.pos.is_none());
        // c only plays 3, so it pays for one step past that.
        assert!((c.score - (c.meta + c.synergy - OFF_ROLE)).abs() < 1e-9);
    }

    #[test]
    fn picker_groups_follow_dotas_order() {
        let mut m = Meta::default();
        for (id, name, attr) in [(1, "Earthshaker", "str"), (2, "Earth Spirit", "str"), (3, "Abaddon", "all"), (4, "Anti-Mage", "agi")] {
            m.heroes.insert(id, Hero { attr: attr.into(), ..hero(id, name, &[]) });
        }
        let names: Vec<Vec<&str>> = picker_groups(&m).iter().map(|g| g.iter().map(|h| h.dname.as_str()).collect()).collect();
        // As in the 7.42 picker: "Earth Spirit" comes before "Earthshaker".
        assert_eq!(names, [vec!["Earth Spirit", "Earthshaker"], vec!["Anti-Mage"], vec![], vec!["Abaddon"]]);
    }

    #[test]
    fn turbo_blind_uses_meta_not_enemies() {
        let m = meta();
        let s = suggest(&m, &[], &[], Mode::Turbo, &[]);
        assert_eq!(s[0].dname, "b");
        assert!(s[0].meta > 0.05 && s[0].vs.is_empty());
    }

    #[test]
    fn positions_avoid_clashes_and_keep_fixed_ones() {
        let m = meta();
        assert_eq!(assign_positions(&m, &[(1, None), (4, None)]), [1, 2]);
        assert_eq!(assign_positions(&m, &[(4, Some(3)), (1, None), (5, None)]), [3, 1, 2]);
        // You, not picked yet, play mid: d takes its other spot and nobody else gets 2.
        let p = assign_positions(&m, &[(0, Some(2)), (4, None), (5, None)]);
        assert_eq!(&p[..2], [2, 1]);
        assert!(p[2] != 2 && p[2] != 1);
        assert_eq!(assign_positions(&m, &[(1, None); 7]).len(), 5);
    }

    #[test]
    fn items_follow_the_role_and_fold_components() {
        let mut m = meta();
        m.items.insert("item_chainmail".into(), item("Chainmail", 550, &[]));
        m.items.insert("item_phase_boots".into(), item("Phase Boots", 1500, &["item_boots", "item_chainmail"]));
        m.items.insert("item_glimmer_cape".into(), item("Glimmer Cape", 2150, &[]));
        m.items.insert("item_dust".into(), item("Dust", 80, &[]));
        let early = ["item_boots", "item_chainmail", "item_phase_boots", "item_glimmer_cape", "item_dust"];
        m.builds.insert((1, "early_game_items".into()), early.map(String::from).to_vec());
        let p: Profiles = serde_json::from_str(include_str!("../data/modes.json")).unwrap();
        let gs = GameState { clock: 300, gold: 1000, items: vec!["item_chainmail".into()], ..Default::default() };
        let plan = |pos| item_plan(&m, &p.normal, &p.roles, pos, 1, &gs).1;
        let names = |pos| plan(pos).into_iter().map(|i| i.name).collect::<Vec<_>>();
        assert_eq!(names(Some(1)), ["item_phase_boots", "item_glimmer_cape"]);
        assert_eq!(names(Some(5)), ["item_glimmer_cape", "item_dust"]);
        assert_eq!(names(None), ["item_phase_boots", "item_glimmer_cape", "item_dust"]);
        let phase = &plan(Some(1))[0];
        assert_eq!((phase.cost, phase.eta), (950, Some(0)));
        // Nothing in the build suits the role: fall back to the hero's usual items.
        m.builds.insert((1, "early_game_items".into()), vec!["item_chainmail".into(), "item_broadsword".into()]);
        let gs = GameState { items: vec![], ..gs };
        let names: Vec<String> = item_plan(&m, &p.normal, &p.roles, Some(5), 1, &gs).1.into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["item_chainmail", "item_broadsword"]);
    }

    #[test]
    fn turbo_items_skip_filler_and_push_boots_and_shard() {
        let m = meta();
        let p: Profiles = serde_json::from_str(include_str!("../data/modes.json")).unwrap();
        let mut gs = GameState { clock: 300, gold: 600, gpm: 600, ..Default::default() };
        let (stage, picks) = item_plan(&m, &p.turbo, &p.roles, None, 1, &gs);
        let names: Vec<&str> = picks.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(stage, "Boots + Core");
        assert_eq!(names, ["item_boots", "item_power_treads", "item_blink"]);
        assert_eq!((picks[0].eta, picks[2].eta), (Some(0), Some(165)));

        gs.clock = 460;
        gs.items = vec!["item_power_treads".into()];
        let names: Vec<String> = item_plan(&m, &p.turbo, &p.roles, None, 1, &gs).1.into_iter().map(|p| p.name).collect();
        assert_eq!(names, [SHARD, "item_blink"]);

        let (_, normal) = item_plan(&m, &p.normal, &p.roles, None, 1, &GameState { clock: 300, ..Default::default() });
        assert!(normal.iter().any(|p| p.name == "item_bracer"));
        assert!(normal.iter().any(|p| p.name == "item_broadsword"));
    }

    #[test]
    fn strategy_time_shows_starting_items() {
        let mut m = meta();
        m.items.insert("item_tango".into(), item("Tango", 90, &[]));
        m.builds.insert((1, "start_game_items".into()), vec!["item_tango".into(), "item_blink".into()]);
        let p: Profiles = serde_json::from_str(include_str!("../data/modes.json")).unwrap();
        let gs = GameState { clock: 0, gold: 600, ..Default::default() };
        for profile in [&p.normal, &p.turbo] {
            let (stage, picks) = item_plan(&m, profile, &p.roles, None, 1, &gs);
            let got: Vec<(&str, Option<i64>)> = picks.iter().map(|i| (i.name.as_str(), i.eta)).collect();
            assert_eq!((stage.as_str(), got), ("Starting", vec![("item_tango", Some(0)), ("item_blink", None)]));
        }
        assert_eq!(item_plan(&m, &p.normal, &p.roles, None, 1, &GameState { clock: 300, ..gs }).0, "Early Laning");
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
        let team = team_items(&m, &p.turbo, &p.roles, &[(1, Some(1)), (2, Some(5)), (99, None)], 460);
        assert_eq!(team.len(), 1);
        assert_eq!(team[0].dname, "a");
        assert_eq!(team[0].items, ["item_boots", "item_power_treads", "item_blink"]);
        assert_eq!(team_items(&m, &p.normal, &p.roles, &[(1, None)], -60)[0].items, ["item_bracer", "item_blink"]);
    }
}
