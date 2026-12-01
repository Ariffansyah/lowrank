use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Normal,
    Turbo,
}

const TURBO_GAME_MODE_ID: i64 = 23;

/// Mode from the GSI `map` block; `None` when GSI carries no mode information.
pub fn detect(map: &Value) -> Option<Mode> {
    let gm = &map["game_mode"];
    let custom = map["customgamename"].as_str().unwrap_or_default();
    let turbo = gm.as_i64() == Some(TURBO_GAME_MODE_ID)
        || gm.as_str().is_some_and(|s| s.to_ascii_lowercase().contains("turbo"))
        || custom.to_ascii_lowercase().contains("turbo");
    if turbo {
        Some(Mode::Turbo)
    } else if !gm.is_null() {
        Some(Mode::Normal)
    } else {
        None
    }
}

#[derive(Deserialize, Clone)]
pub struct TimerDef {
    pub label: String,
    #[serde(default)]
    pub at: Vec<i64>,
    pub first: Option<i64>,
    pub every: Option<i64>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub high: bool,
    /// Recurring micro timers (pull, stack) shown on the one-line strip instead of the list.
    #[serde(default)]
    pub compact: bool,
}

#[derive(Deserialize, Clone)]
pub struct Stage {
    pub label: String,
    pub until: i64,
    pub keys: Vec<String>,
}

#[derive(Deserialize, Clone)]
pub struct Profile {
    pub timers: Vec<TimerDef>,
    pub shard_at: i64,
    #[serde(default)]
    pub shard_priority: bool,
    pub stages: Vec<Stage>,
    #[serde(default)]
    pub skip_items: Vec<String>,
    /// Basic items and components cheaper than this are left out (Turbo skips filler).
    #[serde(default)]
    pub core_min_cost: i64,
    #[serde(default)]
    pub boost_items: Vec<String>,
}

/// Item lists that depend on the position you play rather than on the mode.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Roles {
    /// After the horn, positions 4 and 5 only get these out of a hero's popular items.
    pub support_items: Vec<String>,
    /// Never suggested to positions 1-3.
    pub support_only: Vec<String>,
    /// Never suggested to positions 4-5.
    pub core_only: Vec<String>,
}

#[derive(Deserialize, Clone)]
pub struct Profiles {
    /// Patch the tables were last checked against.
    pub patch: String,
    #[serde(default)]
    pub roles: Roles,
    pub normal: Profile,
    pub turbo: Profile,
}

impl Profiles {
    pub fn get(&self, m: Mode) -> &Profile {
        match m {
            Mode::Normal => &self.normal,
            Mode::Turbo => &self.turbo,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Timer {
    pub label: String,
    pub secs: i64,
    pub note: String,
    pub high: bool,
}

pub fn next_spawn(t: &TimerDef, clock: i64) -> Option<i64> {
    let fixed = t.at.iter().copied().filter(|&a| a >= clock).min();
    let periodic = match (t.first, t.every) {
        (Some(f), Some(e)) if e > 0 && clock > f => Some(f + (clock - f + e - 1) / e * e),
        (Some(f), _) if clock <= f => Some(f),
        _ => None,
    };
    fixed.into_iter().chain(periodic).min()
}

/// Upcoming spawns as (objective list, compact strip), each sorted soonest first.
pub fn timers(p: &Profile, clock: i64) -> (Vec<Timer>, Vec<Timer>) {
    let (mut list, mut strip) = (vec![], vec![]);
    for t in &p.timers {
        if let Some(at) = next_spawn(t, clock) {
            let timer = Timer { label: t.label.clone(), secs: at - clock, note: t.note.clone(), high: t.high };
            if t.compact { strip.push(timer) } else { list.push(timer) }
        }
    }
    if clock >= 0 {
        strip.push(day_night(clock));
    }
    list.sort_by_key(|t| t.secs);
    (list, strip)
}

const DAY_NIGHT_SECS: i64 = 300;

/// Time to the next day/night switch. Since 7.38 Roshan and Tormentor change sides on it.
fn day_night(clock: i64) -> Timer {
    let day = (clock / DAY_NIGHT_SECS) % 2 == 0;
    Timer {
        label: if day { "Night" } else { "Day" }.into(),
        secs: DAY_NIGHT_SECS - clock % DAY_NIGHT_SECS,
        note: String::new(),
        high: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profiles() -> Profiles {
        serde_json::from_str(include_str!("../data/modes.json")).unwrap()
    }

    fn secs(p: &Profile, label: &str, clock: i64) -> Option<i64> {
        let (list, strip) = timers(p, clock);
        list.into_iter().chain(strip).find(|t| t.label == label).map(|t| t.secs)
    }

    #[test]
    fn normal_schedule() {
        let p = profiles();
        let n = &p.normal;
        assert_eq!(secs(n, "Bounty Rune", -30), Some(30));
        assert_eq!(secs(n, "Bounty Rune", 0), Some(0));
        assert_eq!(secs(n, "Bounty Rune", 1), Some(239));
        assert_eq!(secs(n, "Water Rune", 200), Some(40));
        assert_eq!(secs(n, "Water Rune", 241), None);
        assert_eq!(secs(n, "Power Rune", 300), Some(60));
        assert_eq!(secs(n, "Power Rune", 361), Some(119));
        assert_eq!(secs(n, "Wisdom Shrine", 421), Some(419));
        assert_eq!(secs(n, "Aghanim's Shard", 840), Some(60));
        assert_eq!(secs(n, "Aghanim's Shard", 901), None);
        assert_eq!(secs(n, "Neutral tier 4", 2900), Some(100));
    }

    #[test]
    fn strip_has_pull_stack_and_day_night() {
        let p = profiles();
        let (list, strip) = timers(&p.normal, 128);
        assert!(list.iter().all(|t| t.label != "Pull" && t.label != "Stack"));
        let get = |l: &str| strip.iter().find(|t| t.label == l).map(|t| t.secs);
        assert_eq!((get("Pull"), get("Stack"), get("Night")), (Some(7), Some(45), Some(172)));
        assert_eq!(secs(&p.normal, "Day", 301), Some(299));
        assert!(timers(&p.normal, -30).1.iter().all(|t| t.label != "Night" && t.label != "Day"));
    }

    #[test]
    fn turbo_schedule() {
        let p = profiles();
        let t = &p.turbo;
        assert_eq!(secs(t, "Healing Lotus", 0), Some(90));
        assert_eq!(secs(t, "Healing Lotus", 100), Some(80));
        assert_eq!(secs(t, "Aghanim's Shard", 400), Some(50));
        assert_eq!(secs(t, "Bounty Rune", 1), Some(239));
    }

    #[test]
    fn detects_mode() {
        assert_eq!(detect(&json!({"game_mode": "DOTA_GAMEMODE_TURBO"})), Some(Mode::Turbo));
        assert_eq!(detect(&json!({"game_mode": 23})), Some(Mode::Turbo));
        assert_eq!(detect(&json!({"game_mode": "DOTA_GAMEMODE_AP"})), Some(Mode::Normal));
        assert_eq!(detect(&json!({"customgamename": ""})), None);
    }
}
