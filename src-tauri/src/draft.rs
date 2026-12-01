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
    /// Dota's hero picker; overrides written before it existed have none.
    #[serde(default)]
    pub grid: Option<Grid>,
}

/// `[x, y, w, h]` in layout units to a pixel rect on a `w` x `h` screen.
fn to_px([x, y, rw, rh]: [f32; 4], w: u32, h: u32) -> (u32, u32, u32, u32) {
    let (wf, hf) = (w as f32, h as f32);
    let px = (wf / 2.0 + x * hf).clamp(0.0, wf - 1.0);
    let py = (y * hf).clamp(0.0, hf - 1.0);
    (px as u32, py as u32, ((rw * hf) as u32).max(1), ((rh * hf) as u32).max(1))
}

impl Layout {
    pub fn rects(&self, w: u32, h: u32) -> Vec<(u32, u32, u32, u32)> {
        self.slots.iter().map(|r| to_px(*r, w, h)).collect()
    }
}

/// The hero picker sorted by attribute, in the same units as `Layout::slots`: one group per attribute side
/// by side, each filled row by row with a fixed number of rows, so a group widens as heroes are added.
#[derive(Deserialize, Clone)]
pub struct Grid {
    /// `[x, y]` of the first strength hero's tile.
    pub origin: [f32; 2],
    pub tile: [f32; 2],
    /// `[x, y]` from one tile to the next.
    pub pitch: [f32; 2],
    /// Extra space between two groups.
    pub gap: f32,
    pub rows: usize,
}

// Portraits measure 22-40 RMS contrast in the picker, its empty cells about 12.
const GRID_CONTRAST: f32 = 17.0;

impl Grid {
    /// `[x, y, w, h]` of every cell for groups of `counts` heroes, including the empty cells after each group's last hero.
    pub fn cells(&self, counts: &[usize]) -> Vec<Vec<[f32; 4]>> {
        let mut x = self.origin[0];
        counts
            .iter()
            .map(|&n| {
                let cols = n.div_ceil(self.rows).max(1);
                let cells = (0..cols * self.rows)
                    .map(|i| {
                        let (col, row) = ((i % cols) as f32, (i / cols) as f32);
                        [x + col * self.pitch[0], self.origin[1] + row * self.pitch[1], self.tile[0], self.tile[1]]
                    })
                    .collect();
                x += cols as f32 * self.pitch[0] + self.gap;
                cells
            })
            .collect()
    }

    /// Whether the picker is on screen as `cells` lays it out: most hero cells hold a portrait (picked and banned
    /// heroes are greyed out) and every empty cell is blank. Another sort, a custom hero grid or another
    /// screen leaves portraits where blanks should be, or the reverse.
    pub fn shown(&self, frame: &RgbaImage, counts: &[usize]) -> bool {
        let busy = |r: &[f32; 4]| {
            let (x, y, w, h) = to_px(*r, frame.width(), frame.height());
            centred(&imageops::crop_imm(frame, x, y, w, h).to_image()).1 >= GRID_CONTRAST
        };
        let (mut heroes, mut portraits) = (0, 0);
        for (cells, &n) in self.cells(counts).iter().zip(counts) {
            if cells[n..].iter().any(busy) {
                return false;
            }
            heroes += n;
            portraits += cells[..n].iter().filter(|r| busy(r)).count();
        }
        heroes > 0 && portraits * 4 >= heroes * 3
    }
}

const FW: u32 = 32;
const FH: u32 = 18;
// Below this RMS contrast (0-255 scale) a slot is treated as empty or hidden.
const MIN_CONTRAST: f32 = 12.0;

/// Zero-mean RGB vector of a downscaled image and its RMS contrast.
fn centred(img: &RgbaImage) -> (Vec<f32>, f32) {
    let small = imageops::resize(img, FW, FH, imageops::FilterType::Triangle);
    let mut v: Vec<f32> = small.pixels().flat_map(|p| [p[0], p[1], p[2]]).map(f32::from).collect();
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    let rms = (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
    (v, rms)
}

/// Unit-norm `centred` vector; the dot product of two is their NCC.
fn features(img: &RgbaImage) -> Option<Vec<f32>> {
    let (mut v, rms) = centred(img);
    if rms < MIN_CONTRAST {
        return None;
    }
    let norm = rms * (v.len() as f32).sqrt();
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

    /// The closest portrait and its NCC, however low.
    fn closest(&self, crop: &RgbaImage) -> Option<(&String, f32)> {
        let f = features(crop)?;
        self.refs
            .iter()
            .map(|(n, r)| (n, r.iter().zip(&f).map(|(a, b)| a * b).sum::<f32>()))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }

    pub fn identify(&self, crop: &RgbaImage) -> Option<String> {
        self.closest(crop).filter(|m| m.1 >= self.min_score).map(|m| m.0.clone())
    }
}

pub fn crops(frame: &RgbaImage, layout: &Layout) -> Vec<RgbaImage> {
    crops_at(frame, layout, 0.0)
}

fn crops_at(frame: &RgbaImage, layout: &Layout, dy: f32) -> Vec<RgbaImage> {
    layout
        .slots
        .iter()
        .map(|&[x, y, w, h]| {
            let (px, py, pw, ph) = to_px([x, y + dy, w, h], frame.width(), frame.height());
            imageops::crop_imm(frame, px, py, pw, ph).to_image()
        })
        .collect()
}

// The slots were measured at strategy time. Hero selection moves the colour strip under the portraits, which
// puts them 6 px (at 1080p) higher.
const SLOT_SHIFTS: [f32; 3] = [0.0, -0.0028, -0.0056];

/// Radiant 1-5 then Dire 1-5; `None` for empty, hidden or unrecognised slots.
pub fn read_slots(frame: &RgbaImage, layout: &Layout, m: &Matcher) -> Vec<Option<String>> {
    let shifted: Vec<Vec<RgbaImage>> = SLOT_SHIFTS.iter().map(|&dy| crops_at(frame, layout, dy)).collect();
    (0..layout.slots.len())
        .map(|i| {
            let best = shifted.iter().filter_map(|c| m.closest(&c[i])).max_by(|a, b| a.1.total_cmp(&b.1));
            best.filter(|b| b.1 >= m.min_score).map(|b| b.0.clone())
        })
        .collect()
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

    /// A real 1080p picker on 7.42: 36 strength, 34 agility, 34 intelligence and 23 universal heroes.
    #[test]
    fn finds_the_hero_picker() {
        let g = layout().grid.unwrap();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/draft");
        let picker = image::open(dir.join("hero_grid_1080p.png")).unwrap().to_rgba8();
        let counts = [36, 34, 34, 23];
        assert!(g.shown(&picker, &counts));
        // One hero more or less in a group moves the cells after it.
        assert!(!g.shown(&picker, &[37, 34, 34, 23]));
        assert!(!g.shown(&picker, &[36, 35, 33, 23]));
        let strategy = image::open(dir.join("strategy_1080p.png")).unwrap().to_rgba8();
        assert!(!g.shown(&strategy, &counts));
        // Abaddon, the first universal hero.
        let (x, y, w, h) = to_px(g.cells(&counts)[3][0], 1920, 1080);
        let near = |a: u32, b: u32| a.abs_diff(b) <= 1;
        assert!(near(x, 1097) && near(y, 210) && near(w, 43) && near(h, 75), "{x} {y} {w} {h}");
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
            // Hero selection draws the same top bar with its colour strip under the portraits, 6 px higher at 1080p.
            let dy = (0.0056 * frame.height() as f32).round() as u32;
            let mut raised = RgbaImage::new(frame.width(), frame.height());
            imageops::overlay(&mut raised, &imageops::crop_imm(&frame, 0, dy, frame.width(), frame.height() - dy).to_image(), 0, 0);
            assert_eq!(read_slots(&raised, &l, &m), want, "{} raised {dy} px", png.display());
        }
    }
}
