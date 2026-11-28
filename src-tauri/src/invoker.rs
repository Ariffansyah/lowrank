use crate::gsi::GameState;
use serde::Serialize;
use std::collections::HashMap;

pub const HERO: &str = "npc_dota_hero_invoker";

const SPELLS: [(&str, &str, &str); 10] = [
    ("invoker_cold_snap", "Cold Snap", "QQQ"),
    ("invoker_ghost_walk", "Ghost Walk", "QQW"),
    ("invoker_ice_wall", "Ice Wall", "QQE"),
    ("invoker_emp", "EMP", "WWW"),
    ("invoker_tornado", "Tornado", "WWQ"),
    ("invoker_alacrity", "Alacrity", "WWE"),
    ("invoker_sun_strike", "Sun Strike", "EEE"),
    ("invoker_forge_spirit", "Forge Spirit", "EEQ"),
    ("invoker_chaos_meteor", "Meteor", "EEW"),
    ("invoker_deafening_blast", "Blast", "QWE"),
];

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Spell {
    pub name: &'static str,
    pub keys: &'static str,
    pub secs: i64,
    pub invoked: bool,
}

/// GSI only lists the two invoked spells, so each spell's ready time (on the game clock, which
/// stops during pauses like cooldowns do) is remembered from the last time it was on the bar.
pub fn observe(ready_at: &mut HashMap<String, i64>, gs: &GameState) {
    for (name, cooldown) in &gs.abilities {
        if SPELLS.iter().any(|s| s.0 == name) {
            ready_at.insert(name.clone(), gs.clock + cooldown);
        }
    }
}

pub fn spells(ready_at: &HashMap<String, i64>, gs: &GameState) -> Vec<Spell> {
    SPELLS
        .iter()
        .map(|&(id, name, keys)| Spell {
            name,
            keys,
            secs: ready_at.get(id).map_or(0, |r| (r - gs.clock).max(0)),
            invoked: gs.abilities.iter().any(|a| a.0 == id),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gs(clock: i64, bar: &[(&str, i64)]) -> GameState {
        GameState { clock, abilities: bar.iter().map(|(n, c)| (n.to_string(), *c)).collect(), ..Default::default() }
    }

    #[test]
    fn keeps_counting_after_a_spell_leaves_the_bar() {
        let mut ready = HashMap::new();
        observe(&mut ready, &gs(600, &[("invoker_quas", 0), ("invoker_sun_strike", 25), ("invoker_cold_snap", 0)]));
        let later = gs(610, &[("invoker_tornado", 0), ("invoker_emp", 30)]);
        observe(&mut ready, &later);
        let s = spells(&ready, &later);
        let get = |n: &str| s.iter().find(|x| x.name == n).unwrap().clone();
        assert_eq!((get("Sun Strike").secs, get("Sun Strike").invoked), (15, false));
        assert_eq!((get("EMP").secs, get("EMP").invoked), (30, true));
        assert_eq!(get("Cold Snap").secs, 0);
        assert_eq!(get("Meteor").secs, 0);
        assert_eq!(s.len(), 10);
    }
}
