use image::{imageops, Rgba, RgbaImage};
use serde::Deserialize;
use std::path::Path;

pub const DEFAULT_LAYOUT: &str = include_str!("../data/draft_layout.json");

/// Top-bar slot geometry. Every value is in units of screen height and `x` is measured from the
/// horizontal centre, because Dota's HUD scales with height and stays centred on 16:9 and 16:10.
#[derive(Deserialize, Clone)]
pub struct Layout {
    /// `[x, y, w, h]` for Radiant 1-5 then Dire 1-5.
    pub slots: Vec<[f32; 4]>,
    /// `[x, y, w, h]` fractions of the reference portrait that the slot actually shows.
    pub ref_crop: [f32; 4],
    pub min_score: f32,
}

impl Layout {
    pub fn rects(&self, w: u32, h: u32) -> Vec<(u32, u32, u32, u32)> {
        let (wf, hf) = (w as f32, h as f32);
        self.slots
            .iter()
            .map(|[x, y, sw, sh]| {
                let px = (wf / 2.0 + x * hf).clamp(0.0, wf - 1.0);
                let py = (y * hf).clamp(0.0, hf - 1.0);
                (px as u32, py as u32, ((sw * hf) as u32).max(1), ((sh * hf) as u32).max(1))
            })
            .collect()
    }
}

const FW: u32 = 32;
const FH: u32 = 18;
// Below this RMS contrast (0-255 scale) a slot is treated as empty or hidden.
const MIN_CONTRAST: f32 = 12.0;

/// Zero-mean, unit-norm RGB vector of a downscaled image; the dot product of two is their NCC.
fn features(img: &RgbaImage) -> Option<Vec<f32>> {
    let small = imageops::resize(img, FW, FH, imageops::FilterType::Triangle);
    let mut v: Vec<f32> = small.pixels().flat_map(|p| [p[0], p[1], p[2]]).map(f32::from).collect();
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm / (v.len() as f32).sqrt() < MIN_CONTRAST {
        return None;
    }
    v.iter_mut().for_each(|x| *x /= norm);
    Some(v)
}

fn crop_frac(img: &RgbaImage, [x, y, w, h]: [f32; 4]) -> RgbaImage {
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    imageops::crop_imm(img, (x * iw) as u32, (y * ih) as u32, ((w * iw) as u32).max(1), ((h * ih) as u32).max(1))
        .to_image()
}

#[derive(Default)]
pub struct Matcher {
    refs: Vec<(String, Vec<f32>)>,
    min_score: f32,
}

impl Matcher {
    pub fn new(portraits: Vec<(String, RgbaImage)>, layout: &Layout) -> Self {
        let refs = portraits
            .into_iter()
            .filter_map(|(name, img)| features(&crop_frac(&img, layout.ref_crop)).map(|f| (name, f)))
            .collect();
        Matcher { refs, min_score: layout.min_score }
    }

    /// Loads `npc_dota_hero_*.png` portraits; unreadable files are skipped.
    pub fn load_dir(dir: &Path, layout: &Layout) -> Self {
        let portraits = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().strip_suffix(".png")?.to_string();
                name.starts_with("npc_dota_hero_")
                    .then(|| image::open(e.path()).ok().map(|i| (name, i.to_rgba8())))?
            })
            .collect();
        Self::new(portraits, layout)
    }

    pub fn len(&self) -> usize {
        self.refs.len()
    }

    pub fn identify(&self, crop: &RgbaImage) -> Option<String> {
        let f = features(crop)?;
        let (name, score) = self
            .refs
            .iter()
            .map(|(n, r)| (n, r.iter().zip(&f).map(|(a, b)| a * b).sum::<f32>()))
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        (score >= self.min_score).then(|| name.clone())
    }
}

pub fn crops(frame: &RgbaImage, layout: &Layout) -> Vec<RgbaImage> {
    layout
        .rects(frame.width(), frame.height())
        .into_iter()
        .map(|(x, y, w, h)| imageops::crop_imm(frame, x, y, w, h).to_image())
        .collect()
}

/// Radiant 1-5 then Dire 1-5; `None` for empty, hidden or unrecognised slots.
pub fn read_slots(frame: &RgbaImage, layout: &Layout, m: &Matcher) -> Vec<Option<String>> {
    crops(frame, layout).iter().map(|c| m.identify(c)).collect()
}

/// Synthetic draft frame: portraits pasted into their slots on a dark background.
pub fn compose(layout: &Layout, w: u32, h: u32, slots: &[Option<RgbaImage>]) -> RgbaImage {
    let mut frame = RgbaImage::from_pixel(w, h, Rgba([18, 20, 24, 255]));
    for ((x, y, sw, sh), img) in layout.rects(w, h).into_iter().zip(slots) {
        if let Some(img) = img {
            let visible = crop_frac(img, layout.ref_crop);
            let scaled = imageops::resize(&visible, sw, sh, imageops::FilterType::Triangle);
            imageops::overlay(&mut frame, &scaled, x as i64, y as i64);
        }
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn layout() -> Layout {
        serde_json::from_str(DEFAULT_LAYOUT).unwrap()
    }

    fn synthetic_portrait(seed: u32) -> RgbaImage {
        let mut s = seed.wrapping_mul(2654435761).wrapping_add(1);
        let mut rnd = move || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        let mut img = RgbaImage::from_pixel(256, 144, Rgba([60, 60, 60, 255]));
        for _ in 0..12 {
            let (x, y) = (rnd() % 220, rnd() % 120);
            let (w, h) = (20 + rnd() % 80, 15 + rnd() % 60);
            let c = Rgba([(rnd() % 256) as u8, (rnd() % 256) as u8, (rnd() % 256) as u8, 255]);
            for py in y..(y + h).min(144) {
                for px in x..(x + w).min(256) {
                    img.put_pixel(px, py, c);
                }
            }
        }
        img
    }

    #[test]
    fn recognises_synthetic_draft_at_16_9_and_16_10() {
        let l = layout();
        let portraits: Vec<(String, RgbaImage)> =
            (0..40).map(|i| (format!("npc_dota_hero_{i}"), synthetic_portrait(i))).collect();
        let m = Matcher::new(portraits.clone(), &l);
        let picks = [Some(3), None, Some(17), Some(5), None, Some(30), Some(0), None, None, Some(39)];
        let slots: Vec<Option<RgbaImage>> = picks.iter().map(|p| p.map(|i| portraits[i].1.clone())).collect();
        let want: Vec<Option<String>> = picks.iter().map(|p| p.map(|i| format!("npc_dota_hero_{i}"))).collect();
        for (w, h) in [(1920, 1080), (1920, 1200), (2560, 1440), (1680, 1050)] {
            let frame = compose(&l, w, h, &slots);
            assert_eq!(read_slots(&frame, &l, &m), want, "{w}x{h}");
        }
    }

    /// Real screenshots: `fixtures/draft/<name>.png` with `<name>.json` listing the 10 expected
    /// hero names (or null). Needs portraits from a data sync, or `LOWRANK_PORTRAITS=<dir>`.
    #[test]
    fn screenshot_fixtures() {
        let l = layout();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/draft");
        let portraits = std::env::var("LOWRANK_PORTRAITS")
            .map(PathBuf::from)
            .unwrap_or_else(|_| crate::settings::data_dir().join("portraits"));
        let mut cases: Vec<PathBuf> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "png") && p.with_extension("json").exists())
            .collect();
        cases.sort();
        if cases.is_empty() {
            return;
        }
        let m = Matcher::load_dir(&portraits, &l);
        if m.len() == 0 {
            eprintln!("skipping {} screenshot fixtures: no portraits in {}", cases.len(), portraits.display());
            return;
        }
        for png in cases {
            let want: Vec<Option<String>> =
                serde_json::from_str(&std::fs::read_to_string(png.with_extension("json")).unwrap()).unwrap();
            let frame = image::open(&png).unwrap().to_rgba8();
            assert_eq!(read_slots(&frame, &l, &m), want, "{}", png.display());
        }
    }
}
