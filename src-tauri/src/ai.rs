//! Optional coach: one OpenAI-compatible chat call (Groq by default) that explains and ranks what the
//! deterministic engine already picked. It never changes timers, items or counters, and it only
//! sees game data, never account IDs, tokens or screenshots.

use crate::gsi;
use crate::settings::AiSettings;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;

const GROQ_HOST: &str = "api.groq.com";
const MAX_OUTPUT_TOKENS: i64 = 500;
const PROMPT_CHARS: usize = 4000;

pub const TIP_SYSTEM: &str = "You are a concise Dota 2 coach. Use only the DATA and CANDIDATES below. \
Do not invent items, heroes or stats. You cannot see enemy inventories, so never claim to. \
Return JSON only: {\"summary\":\"<=140 chars\",\"items\":[\"item_name\"],\"watch\":\"<=100 chars\"}. \
Items must come from CANDIDATES. If unsure, return fewer items.";

pub const ASK_SYSTEM: &str = "You are a concise Dota 2 coach. Use the DATA below. Do not invent items, heroes or \
stats. You cannot see enemy inventories, so never claim to. Answer in 2-4 sentences; if unsure, say so.";

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct CoachTip {
    pub summary: String,
    /// Display names, only ever ones from the candidate list.
    pub items: Vec<String>,
    pub watch: String,
}

pub struct Reply {
    pub text: String,
    pub tokens: i64,
}

pub fn chat_url(base: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.into()
    } else {
        format!("{base}/chat/completions")
    }
}

/// HTTPS anywhere; plain HTTP only to this machine, so a key never crosses the network in the clear.
pub fn check_base_url(base: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(base.trim()).map_err(|e| format!("Endpoint: {e}"))?;
    match (url.scheme(), url.host_str()) {
        ("https", Some(_)) | ("http", Some("localhost" | "127.0.0.1" | "[::1]")) => Ok(()),
        ("http", _) => Err("Plain http is only allowed for localhost; use https".into()),
        _ => Err("The endpoint must start with https://".into()),
    }
}

fn is_groq(base: &str) -> bool {
    reqwest::Url::parse(base.trim()).is_ok_and(|u| u.host_str() == Some(GROQ_HOST))
}

/// The saved key, else GROQ_API_KEY, which only ever goes to Groq.
pub fn key(ai: &AiSettings) -> (String, &'static str) {
    if !ai.api_key.is_empty() {
        return (ai.api_key.clone(), "saved");
    }
    match std::env::var("GROQ_API_KEY") {
        Ok(k) if !k.is_empty() && is_groq(&ai.base_url) => (k, "env"),
        _ => (String::new(), ""),
    }
}

pub async fn complete(ai: &AiSettings, system: &str, user: &str, json_reply: bool) -> Result<Reply, String> {
    check_base_url(&ai.base_url)?;
    let mut body = json!({
        "model": ai.model,
        "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
    });
    // Groq-only fields; other OpenAI-compatible servers (Ollama, LM Studio) may reject them.
    if is_groq(&ai.base_url) {
        body["max_completion_tokens"] = MAX_OUTPUT_TOKENS.into();
        if ai.model.contains("gpt-oss") {
            body["reasoning_effort"] = "low".into();
        }
        if json_reply {
            body["response_format"] = json!({ "type": "json_object" });
        }
    } else {
        body["max_tokens"] = MAX_OUTPUT_TOKENS.into();
    }
    let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
    let mut req = http.post(chat_url(&ai.base_url)).json(&body);
    let (key, _) = key(ai);
    if !key.is_empty() {
        req = req.bearer_auth(key);
    }
    let res = req.send().await.map_err(|e| {
        eprintln!("coach request: {e}");
        let what = if e.is_timeout() { "Coach timed out" } else { "Coach offline" };
        format!("{what}; the HUD's own tips still work.")
    })?;
    let status = res.status();
    if status.as_u16() == 429 {
        let wait = res.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(|s| format!(" in {s}s"));
        return Err(format!("Rate limited; try again{}", wait.unwrap_or_default()));
    }
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err("The endpoint rejected the API key".into());
    }
    if !status.is_success() {
        let text = res.text().await.unwrap_or_default();
        return Err(format!("Coach error {status}: {}", cut(text.trim(), 160)));
    }
    let v: serde_json::Value = res.json().await.map_err(|e| format!("Unreadable coach reply: {e}"))?;
    let text = v["choices"][0]["message"]["content"].as_str().unwrap_or_default().trim().to_string();
    if text.is_empty() {
        return Err("The coach returned an empty reply".into());
    }
    Ok(Reply { text, tokens: v["usage"]["total_tokens"].as_i64().unwrap_or(0) })
}

pub fn cut(s: &str, chars: usize) -> &str {
    s.char_indices().nth(chars).map_or(s, |(i, _)| &s[..i])
}

/// `candidates` are (internal name, display name) pairs the coach may pick from.
pub fn tip_prompt(data: &str, candidates: &[(String, String)]) -> String {
    let list: Vec<String> = candidates.iter().take(20).map(|(n, d)| format!("{n} ({d})")).collect();
    let tail = format!("\n\nCANDIDATES\n{}\n\nTASK\nGive the next buy and one thing to watch.", list.join(", "));
    format!("DATA\n{}{tail}", cut(data, PROMPT_CHARS.saturating_sub(tail.chars().count())))
}

pub fn ask_prompt(data: &str, question: &str) -> String {
    format!("DATA\n{}\n\nQUESTION\n{}", cut(data, PROMPT_CHARS - 1000), cut(question.trim(), 1000))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawTip {
    summary: String,
    items: Vec<String>,
    watch: String,
}

/// Tolerates code fences and prose around the JSON; drops any item not offered as a candidate.
pub fn parse_tip(text: &str, candidates: &[(String, String)]) -> CoachTip {
    let object = text.find('{').zip(text.rfind('}')).filter(|(a, b)| a < b).map(|(a, b)| &text[a..=b]);
    let Some(raw) = object.and_then(|o| serde_json::from_str::<RawTip>(o).ok()) else {
        return CoachTip { summary: cut(text.trim(), 200).into(), ..Default::default() };
    };
    let mut items: Vec<String> = vec![];
    for pick in &raw.items {
        let found = candidates.iter().find(|(n, d)| n == pick || d.eq_ignore_ascii_case(pick));
        if let Some((_, d)) = found.filter(|(_, d)| !items.contains(d)) {
            items.push(d.clone());
        }
    }
    items.truncate(3);
    CoachTip { summary: cut(raw.summary.trim(), 200).into(), items, watch: cut(raw.watch.trim(), 140).into() }
}

/// Automatic tips come once at strategy time, then every 5 game minutes. Strategy time shares the
/// first bucket so the horn does not trigger a second tip.
pub fn auto_bucket(game_state: &str, clock: i64) -> Option<i64> {
    match game_state {
        gsi::STRATEGY_TIME => Some(0),
        gsi::IN_PROGRESS if clock >= 0 => Some(clock / 300),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn cands() -> Vec<(String, String)> {
        [("item_black_king_bar", "Black King Bar"), ("item_manta", "Manta Style")]
            .map(|(n, d)| (n.to_string(), d.to_string()))
            .to_vec()
    }

    #[test]
    fn endpoints() {
        assert_eq!(chat_url("https://api.groq.com/openai/v1/"), "https://api.groq.com/openai/v1/chat/completions");
        assert_eq!(chat_url("http://localhost:11434/v1/chat/completions"), "http://localhost:11434/v1/chat/completions");
        assert!(check_base_url("https://example.com/v1").is_ok());
        assert!(check_base_url("http://127.0.0.1:1234/v1").is_ok());
        assert!(check_base_url("http://[::1]:1234/v1").is_ok());
        assert!(check_base_url("http://192.168.1.5:11434/v1").is_err());
        assert!(check_base_url("ftp://example.com").is_err());
    }

    #[test]
    fn env_key_only_goes_to_groq() {
        let custom = AiSettings { base_url: "https://example.com/v1".into(), ..Default::default() };
        std::env::set_var("GROQ_API_KEY", "gsk_test");
        assert_eq!(key(&custom), (String::new(), ""));
        assert_eq!(key(&AiSettings::default()), ("gsk_test".into(), "env"));
        assert_eq!(key(&AiSettings { api_key: "mine".into(), ..custom }), ("mine".into(), "saved"));
        std::env::remove_var("GROQ_API_KEY");
    }

    #[test]
    fn tips_keep_only_candidate_items() {
        let fenced = "```json\n{\"summary\":\"BKB next\",\"items\":[\"item_black_king_bar\",\"Manta Style\",\"item_rapier\",\"item_manta\"],\"watch\":\"Lina\"}\n```";
        let tip = parse_tip(fenced, &cands());
        assert_eq!(tip, CoachTip { summary: "BKB next".into(), items: vec!["Black King Bar".into(), "Manta Style".into()], watch: "Lina".into() });
        assert_eq!(parse_tip("Just farm.", &cands()), CoachTip { summary: "Just farm.".into(), ..Default::default() });
    }

    #[test]
    fn prompt_has_candidates_and_a_size_cap() {
        let p = tip_prompt(&"x".repeat(10_000), &cands());
        assert!(p.chars().count() <= PROMPT_CHARS + 5);
        assert!(p.contains("item_manta (Manta Style)") && p.ends_with("one thing to watch."));
    }

    #[test]
    fn auto_tips_once_per_bucket() {
        assert_eq!(auto_bucket(gsi::STRATEGY_TIME, 0), Some(0));
        assert_eq!(auto_bucket(gsi::PRE_GAME, -60), None);
        assert_eq!(auto_bucket(gsi::IN_PROGRESS, 299), Some(0));
        assert_eq!(auto_bucket(gsi::IN_PROGRESS, 300), Some(1));
        assert_eq!(auto_bucket(gsi::HERO_SELECTION, 0), None);
    }

    #[tokio::test]
    async fn custom_endpoint_gets_plain_openai_request() {
        use axum::{http::HeaderMap, routing::post, Json, Router};
        let seen = Arc::new(Mutex::new(None));
        let s = seen.clone();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |headers: HeaderMap, Json(body): Json<serde_json::Value>| async move {
                *s.lock().unwrap() = Some((headers.contains_key("authorization"), body));
                Json(json!({ "choices": [{ "message": { "content": " hi " } }], "usage": { "total_tokens": 42 } }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let ai = AiSettings { base_url: base, model: "llama3".into(), ..Default::default() };
        let reply = complete(&ai, "sys", "user", true).await.unwrap();
        assert_eq!((reply.text.as_str(), reply.tokens), ("hi", 42));
        let (auth, body) = seen.lock().unwrap().take().unwrap();
        assert!(!auth);
        assert_eq!((body["model"].as_str(), body["max_tokens"].as_i64()), (Some("llama3"), Some(MAX_OUTPUT_TOKENS)));
        assert!(body.get("reasoning_effort").is_none() && body.get("response_format").is_none());
        assert_eq!(body["messages"][1]["content"], "user");
    }
}
