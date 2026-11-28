use crate::mode::{self, Mode};
use axum::{body::Bytes, extract::State, http::StatusCode, routing::post, Router};
use serde_json::Value;
use std::sync::Arc;

pub type Sink = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Clone)]
struct Ctx {
    token: Option<String>,
    sink: Sink,
}

/// `token: None` accepts every payload (used by the recorder); the app always passes one.
pub fn router(token: Option<String>, sink: Sink) -> Router {
    Router::new().route("/", post(receive)).with_state(Ctx { token, sink })
}

async fn receive(State(ctx): State<Ctx>, body: Bytes) -> StatusCode {
    let Ok(v) = serde_json::from_slice::<Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    if let Some(t) = &ctx.token {
        if v["auth"]["token"].as_str() != Some(t) {
            return StatusCode::UNAUTHORIZED;
        }
    }
    (ctx.sink)(v);
    StatusCode::OK
}

pub async fn serve(addr: &str, token: Option<String>, sink: Sink) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router(token, sink)).await?;
    Ok(())
}

pub const HERO_SELECTION: &str = "DOTA_GAMERULES_STATE_HERO_SELECTION";
pub const STRATEGY_TIME: &str = "DOTA_GAMERULES_STATE_STRATEGY_TIME";
pub const PRE_GAME: &str = "DOTA_GAMERULES_STATE_PRE_GAME";
pub const IN_PROGRESS: &str = "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS";

#[derive(Default, Clone, Debug)]
pub struct GameState {
    pub game_state: String,
    pub clock: i64,
    pub mode_hint: Option<Mode>,
    pub team: String,
    pub account_id: Option<u32>,
    pub hero: Option<String>,
    pub gold: i64,
    pub gpm: i64,
    pub xpm: i64,
    pub last_hits: i64,
    pub items: Vec<String>,
    pub has_shard: bool,
    /// (ability name, remaining cooldown seconds) for the abilities on the bar.
    pub abilities: Vec<(String, i64)>,
}

pub fn normalize(v: &Value) -> GameState {
    let (map, player, hero) = (&v["map"], &v["player"], &v["hero"]);
    let items = v["items"]
        .as_object()
        .map(|o| {
            o.values()
                .filter_map(|i| i["name"].as_str())
                .filter(|n| *n != "empty")
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    GameState {
        game_state: map["game_state"].as_str().unwrap_or_default().into(),
        clock: map["clock_time"].as_i64().unwrap_or(0),
        mode_hint: mode::detect(map),
        team: player["team_name"].as_str().unwrap_or("radiant").into(),
        account_id: player["accountid"].as_str().and_then(|s| s.parse().ok()).filter(|&a| a > 0),
        hero: hero["name"].as_str().filter(|n| n.starts_with("npc_dota_hero_")).map(String::from),
        gold: player["gold"].as_i64().unwrap_or(0),
        gpm: player["gpm"].as_i64().unwrap_or(0),
        xpm: player["xpm"].as_i64().unwrap_or(0),
        last_hits: player["last_hits"].as_i64().unwrap_or(0),
        items,
        has_shard: hero["aghanims_shard"].as_bool().unwrap_or(false),
        abilities: v["abilities"]
            .as_object()
            .map(|o| {
                o.values()
                    .filter_map(|a| Some((a["name"].as_str()?.to_string(), a["cooldown"].as_i64().unwrap_or(0))))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn normalizes_fixture() {
        let line = include_str!("../../fixtures/turbo_match.jsonl")
            .lines()
            .find(|l| l.contains(IN_PROGRESS))
            .unwrap();
        let v: Value = serde_json::from_str(line).unwrap();
        let gs = normalize(&v["body"]);
        assert_eq!(gs.game_state, IN_PROGRESS);
        assert_eq!(gs.mode_hint, Some(Mode::Turbo));
        assert!(gs.hero.is_some());
        assert!(gs.items.iter().all(|i| i.starts_with("item_")));
    }

    #[tokio::test]
    async fn rejects_wrong_token() {
        let got = Arc::new(Mutex::new(0));
        let g = got.clone();
        let app = router(Some("secret".into()), Arc::new(move |_| *g.lock().unwrap() += 1));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::new();
        let post = |token: &str| http.post(&url).body(format!(r#"{{"auth":{{"token":"{token}"}}}}"#)).send();
        assert_eq!(post("nope").await.unwrap().status(), 401);
        assert_eq!(post("secret").await.unwrap().status(), 200);
        assert_eq!(http.post(&url).body("not json").send().await.unwrap().status(), 400);
        assert_eq!(*got.lock().unwrap(), 1);
    }
}
