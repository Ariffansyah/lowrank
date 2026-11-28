use anyhow::Context;
use image::{Rgba, RgbaImage};
use lowrank_lib::{draft, gsi, settings};
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const USAGE: &str = "lowrank-sim: offline tooling for LowRank

  record     [--bind 127.0.0.1] [--port 44444] [--out fixtures/gsi_trace.jsonl]
             Listen like the app and append every GSI payload with its relative time.
  replay     <trace.jsonl> [--speed 1|2|5] [--url http://127.0.0.1:44444/] [--token T]
             Stream a trace into the app. The token defaults to the local LowRank settings.
  crops      <screenshot.png> [--out crops] [--portraits DIR]
             Calibrate draft_layout.json: writes the 10 slot crops, a boxed preview and the matches.
  mock-draft --heroes a,b,-,... [--size 1920x1080] [--out fixtures/draft/mock_draft.png] [--portraits DIR]
             Compose a synthetic draft screen (10 slots, '-' = empty) plus its expectation JSON.";

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn positional(args: &[String]) -> anyhow::Result<&String> {
    args.get(1).filter(|a| !a.starts_with("--")).with_context(|| format!("missing file argument\n\n{USAGE}"))
}

fn local_settings() -> Option<settings::Settings> {
    serde_json::from_str(&std::fs::read_to_string(settings::config_dir().join("settings.json")).ok()?).ok()
}

fn layout() -> anyhow::Result<draft::Layout> {
    settings::data_file("draft_layout.json", draft::DEFAULT_LAYOUT)
}

fn portraits(args: &[String]) -> PathBuf {
    flag(args, "--portraits").map(PathBuf::from).unwrap_or_else(|| settings::data_dir().join("portraits"))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("record") => record(&args).await,
        Some("replay") => replay(&args).await,
        Some("crops") => crops(&args),
        Some("mock-draft") => mock_draft(&args),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2)
        }
    }
}

async fn record(args: &[String]) -> anyhow::Result<()> {
    let addr = format!(
        "{}:{}",
        flag(args, "--bind").unwrap_or("127.0.0.1".into()),
        flag(args, "--port").unwrap_or("44444".into())
    );
    let out = flag(args, "--out").unwrap_or("fixtures/gsi_trace.jsonl".into());
    let file = Mutex::new(std::fs::File::create(&out).with_context(|| out.clone())?);
    let start = Mutex::new(None::<Instant>);
    eprintln!("recording GSI on {addr} into {out} (Ctrl+C to stop)");
    gsi::serve(
        &addr,
        None,
        Arc::new(move |mut body: Value| {
            let t = start.lock().unwrap().get_or_insert_with(Instant::now).elapsed().as_secs_f64();
            // Traces end up in fixtures, so never keep the real auth token.
            body["auth"] = json!({ "token": "FIXTURE" });
            let line = json!({ "t": (t * 1000.0).round() / 1000.0, "body": body });
            if let Err(e) = writeln!(file.lock().unwrap(), "{line}") {
                eprintln!("write failed: {e}");
            }
            eprint!("\r{t:8.1}s  {}  clock {}   ", body["map"]["game_state"], body["map"]["clock_time"]);
        }),
    )
    .await
}

async fn replay(args: &[String]) -> anyhow::Result<()> {
    let path = positional(args)?;
    let speed: f64 = flag(args, "--speed").map(|s| s.trim_end_matches('x').parse()).transpose()?.unwrap_or(1.0);
    anyhow::ensure!(speed > 0.0, "--speed must be positive");
    let local = local_settings();
    let url = flag(args, "--url")
        .unwrap_or_else(|| format!("http://127.0.0.1:{}/", local.as_ref().map_or(44444, |s| s.port)));
    let token = flag(args, "--token").or(local.map(|s| s.token)).context("no --token and no LowRank settings yet")?;
    let text = std::fs::read_to_string(path).with_context(|| path.clone())?;
    let http = reqwest::Client::new();
    let start = Instant::now();
    for (i, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let mut rec: Value = serde_json::from_str(line).with_context(|| format!("{path}:{}", i + 1))?;
        let at = rec["t"].as_f64().unwrap_or(0.0) / speed;
        tokio::time::sleep_until((start + Duration::from_secs_f64(at)).into()).await;
        let mut body = rec["body"].take();
        body["auth"] = json!({ "token": token });
        let status = http.post(&url).json(&body).send().await.with_context(|| url.clone())?.status();
        anyhow::ensure!(status.is_success(), "{url} answered {status}; is the token right?");
        eprint!("\r{:>5}  {}  clock {}   ", i + 1, body["map"]["game_state"], body["map"]["clock_time"]);
    }
    eprintln!("\ndone");
    Ok(())
}

fn crops(args: &[String]) -> anyhow::Result<()> {
    let png = positional(args)?;
    let out = PathBuf::from(flag(args, "--out").unwrap_or("crops".into()));
    let layout = layout()?;
    let frame = image::open(png).with_context(|| png.clone())?.to_rgba8();
    let matcher = draft::Matcher::load_dir(&portraits(args), &layout);
    std::fs::create_dir_all(&out)?;
    println!("{} portraits loaded", matcher.len());
    for (i, crop) in draft::crops(&frame, &layout).iter().enumerate() {
        let side = if i < 5 { "radiant" } else { "dire" };
        let file = out.join(format!("{i:02}_{side}{}.png", i % 5 + 1));
        crop.save(&file)?;
        println!("{}  {}", file.display(), matcher.identify(crop).as_deref().unwrap_or("-"));
    }
    let mut preview = frame.clone();
    for (x, y, w, h) in layout.rects(frame.width(), frame.height()) {
        outline(&mut preview, x, y, w, h);
    }
    preview.save(out.join("slots.png"))?;
    println!("{}", out.join("slots.png").display());
    Ok(())
}

fn outline(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32) {
    let red = Rgba([255, 40, 40, 255]);
    for px in x..(x + w).min(img.width()) {
        for py in [y, (y + h).saturating_sub(1).min(img.height() - 1)] {
            img.put_pixel(px, py, red);
        }
    }
    for py in y..(y + h).min(img.height()) {
        for px in [x, (x + w).saturating_sub(1).min(img.width() - 1)] {
            img.put_pixel(px, py, red);
        }
    }
}

fn mock_draft(args: &[String]) -> anyhow::Result<()> {
    let heroes = flag(args, "--heroes").context("--heroes is required")?;
    let size = flag(args, "--size").unwrap_or("1920x1080".into());
    let (w, h) = size.split_once('x').context("--size is WIDTHxHEIGHT")?;
    let out = PathBuf::from(flag(args, "--out").unwrap_or("fixtures/draft/mock_draft.png".into()));
    let dir = portraits(args);
    let names: Vec<Option<String>> = heroes
        .split(',')
        .map(|n| match n.trim() {
            "-" | "" => None,
            n if n.starts_with("npc_dota_hero_") => Some(n.to_string()),
            n => Some(format!("npc_dota_hero_{n}")),
        })
        .collect();
    anyhow::ensure!(names.len() == 10, "--heroes needs exactly 10 entries, got {}", names.len());
    let slots = names
        .iter()
        .map(|n| match n {
            Some(n) => {
                let file = dir.join(format!("{n}.png"));
                Ok(Some(image::open(&file).with_context(|| file.display().to_string())?.to_rgba8()))
            }
            None => Ok(None),
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let frame = draft::compose(&layout()?, w.parse()?, h.parse()?, &slots);
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    frame.save(&out)?;
    std::fs::write(out.with_extension("json"), serde_json::to_string_pretty(&names)?)?;
    println!("{}", out.display());
    Ok(())
}
