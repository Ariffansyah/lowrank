use anyhow::Context;
use image::RgbaImage;
use std::path::PathBuf;

pub trait ScreenCapturer: Send + Sync {
    fn capture(&self) -> anyhow::Result<RgbaImage>;
    /// Called every draft tick; stream backends start or stop streaming on changes.
    fn set_active(&self, _active: bool) {}
}

pub fn screen_capturer(mock: Option<PathBuf>) -> Box<dyn ScreenCapturer> {
    if let Some(path) = mock {
        return Box::new(MockCapturer(path));
    }
    #[cfg(target_os = "linux")]
    if super::wayland() {
        return Box::new(wayland::WaylandCapturer::default());
    }
    Box::new(XcapCapturer)
}

/// `--mock-draft-image`: re-reads the file each tick so fixtures can be swapped live.
struct MockCapturer(PathBuf);

impl ScreenCapturer for MockCapturer {
    fn capture(&self) -> anyhow::Result<RgbaImage> {
        Ok(image::open(&self.0).with_context(|| self.0.display().to_string())?.to_rgba8())
    }
}

fn primary_monitor() -> anyhow::Result<xcap::Monitor> {
    let monitors = xcap::Monitor::all()?;
    let primary = monitors.iter().position(|m| m.is_primary().unwrap_or(false)).unwrap_or(0);
    monitors.into_iter().nth(primary).context("no monitor found")
}

/// Windows (Graphics Capture) and Linux X11.
struct XcapCapturer;

impl ScreenCapturer for XcapCapturer {
    fn capture(&self) -> anyhow::Result<RgbaImage> {
        Ok(primary_monitor()?.capture_image()?)
    }
}

#[cfg(target_os = "linux")]
mod wayland {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::sync::{Arc, Mutex};

    /// A screenshot tool first (Spectacle on KDE, grim on wlroots compositors): no dialog, nothing
    /// running outside the draft. The XDG ScreenCast portal (xcap drives ashpd + PipeWire) is the
    /// fallback, e.g. on GNOME, and asks once per app run.
    #[derive(Default)]
    pub struct WaylandCapturer {
        latest: Arc<Mutex<Option<RgbaImage>>>,
        recorder: Mutex<Option<xcap::VideoRecorder>>,
        active: AtomicBool,
        /// Decided on the first draft: whether a screenshot tool works here.
        tool_works: Mutex<Option<bool>>,
    }

    fn grim() -> anyhow::Result<RgbaImage> {
        let out = Command::new("grim").args(["-t", "ppm", "-"]).output().context("running grim")?;
        anyhow::ensure!(out.status.success(), "grim: {}", String::from_utf8_lossy(&out.stderr).trim());
        Ok(image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Pnm)?.to_rgba8())
    }

    /// `--current` grabs the monitor under the cursor, which is Dota's while you pick.
    fn spectacle() -> anyhow::Result<RgbaImage> {
        // A per-user directory, unlike /tmp, so no other account can plant a symlink here or read the shot.
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(crate::settings::data_dir);
        let file = dir.join("lowrank-draft.png");
        let out = Command::new("spectacle")
            .args(["--background", "--nonotify", "--current", "--output"])
            .arg(&file)
            .output()
            .context("running spectacle")?;
        anyhow::ensure!(out.status.success(), "spectacle: {}", String::from_utf8_lossy(&out.stderr).trim());
        let img = image::open(&file).context("reading spectacle output")?.to_rgba8();
        let _ = std::fs::remove_file(&file);
        Ok(img)
    }

    fn screenshot_tool() -> anyhow::Result<RgbaImage> {
        let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("KDE"));
        let tools: [fn() -> anyhow::Result<RgbaImage>; 2] = if kde { [spectacle, grim] } else { [grim, spectacle] };
        let mut errors = vec![];
        for tool in tools {
            match tool() {
                Ok(img) => return Ok(img),
                Err(e) => errors.push(e.to_string()),
            }
        }
        anyhow::bail!("{}", errors.join("; "))
    }

    impl WaylandCapturer {
        fn start_portal(&self) -> anyhow::Result<()> {
            let mut rec = self.recorder.lock().unwrap();
            if rec.is_none() {
                let (r, frames) = primary_monitor()?.video_recorder()?;
                let latest = self.latest.clone();
                // Drain every frame so full-resolution frames never pile up in the channel.
                std::thread::spawn(move || {
                    for f in frames {
                        *latest.lock().unwrap() = RgbaImage::from_raw(f.width, f.height, f.raw);
                    }
                });
                *rec = Some(r);
            }
            rec.as_ref().unwrap().start()?;
            Ok(())
        }
    }

    impl ScreenCapturer for WaylandCapturer {
        fn set_active(&self, active: bool) {
            if self.active.swap(active, Relaxed) == active {
                return;
            }
            if !active {
                if let Some(r) = self.recorder.lock().unwrap().as_ref() {
                    let _ = r.stop();
                }
                *self.latest.lock().unwrap() = None;
                return;
            }
            let works = *self.tool_works.lock().unwrap().get_or_insert_with(|| screenshot_tool().is_ok());
            if !works {
                if let Err(e) = self.start_portal() {
                    eprintln!("no screenshot tool and the ScreenCast portal failed: {e}");
                }
            }
        }

        fn capture(&self) -> anyhow::Result<RgbaImage> {
            if let Some(frame) = self.latest.lock().unwrap().clone() {
                return Ok(frame);
            }
            screenshot_tool()
        }
    }
}
