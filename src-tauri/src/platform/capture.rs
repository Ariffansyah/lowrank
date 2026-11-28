use crate::settings::CaptureMethod;
use anyhow::Context;
use image::RgbaImage;
use std::path::PathBuf;

pub trait ScreenCapturer: Send + Sync {
    fn capture(&self) -> anyhow::Result<RgbaImage>;
    /// Called every draft tick; stream backends start or stop streaming on changes.
    fn set_active(&self, _active: bool) {}
    /// Only Wayland offers a choice.
    fn set_method(&self, _method: CaptureMethod) {}
    /// What takes the screenshots, for the LowRank window.
    fn describe(&self) -> String;
}

pub fn screen_capturer(mock: Option<PathBuf>, method: CaptureMethod) -> Box<dyn ScreenCapturer> {
    if let Some(path) = mock {
        return Box::new(MockCapturer(path));
    }
    #[cfg(target_os = "linux")]
    if super::wayland() {
        let c = wayland::WaylandCapturer::default();
        c.set_method(method);
        return Box::new(c);
    }
    let _ = method;
    Box::new(XcapCapturer)
}

/// `--mock-draft-image`: re-reads the file each tick so fixtures can be swapped live.
struct MockCapturer(PathBuf);

impl ScreenCapturer for MockCapturer {
    fn capture(&self) -> anyhow::Result<RgbaImage> {
        Ok(image::open(&self.0).with_context(|| self.0.display().to_string())?.to_rgba8())
    }

    fn describe(&self) -> String {
        format!("mock file {}", self.0.display())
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

    fn describe(&self) -> String {
        let name = if cfg!(windows) { "Windows Graphics Capture" } else { "X11 screenshot" };
        name.into()
    }
}

#[cfg(target_os = "linux")]
mod wayland {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// A screenshot tool first (Spectacle on KDE, grim on wlroots compositors): no dialog, nothing
    /// running outside the draft. The XDG ScreenCast portal (xcap drives ashpd + PipeWire) is the
    /// fallback, e.g. on GNOME, and asks once per app run.
    #[derive(Default)]
    pub struct WaylandCapturer {
        latest: Arc<Mutex<Option<RgbaImage>>>,
        recorder: Mutex<Option<xcap::VideoRecorder>>,
        active: AtomicBool,
        method: Mutex<CaptureMethod>,
        /// Decided on the first draft in Auto: whether a screenshot tool works here.
        tool_works: Mutex<Option<bool>>,
        portal_error: Mutex<String>,
        backend: Mutex<&'static str>,
    }

    /// Hyprland's focused monitor; plain grim would stitch every monitor into one image.
    fn hyprland_output() -> Option<String> {
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        let out = Command::new("hyprctl").args(["monitors", "-j"]).output().ok()?;
        let monitors: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        monitors.as_array()?.iter().find(|m| m["focused"] == true)?["name"].as_str().map(String::from)
    }

    fn grim() -> anyhow::Result<RgbaImage> {
        let mut cmd = Command::new("grim");
        if let Some(output) = hyprland_output() {
            cmd.args(["-o", &output]);
        }
        let out = cmd.args(["-t", "ppm", "-"]).output().context("running grim")?;
        anyhow::ensure!(out.status.success(), "grim: {}", String::from_utf8_lossy(&out.stderr).trim());
        Ok(image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Pnm)?.to_rgba8())
    }

    /// `--current` grabs the monitor under the cursor, which is Dota's while you pick.
    fn spectacle() -> anyhow::Result<RgbaImage> {
        // A per-user directory, unlike /tmp, so no other account can plant a symlink here or read the shot.
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(crate::settings::data_dir);
        let file = dir.join("lowrank-draft.png");
        let _ = std::fs::remove_file(&file);
        let out = Command::new("spectacle")
            .args(["--background", "--nonotify", "--current", "--output"])
            .arg(&file)
            .output()
            .context("running spectacle")?;
        anyhow::ensure!(out.status.success(), "spectacle: {}", String::from_utf8_lossy(&out.stderr).trim());
        // An already running Spectacle takes the request over D-Bus, so the command can return before the file is written.
        let deadline = Instant::now() + Duration::from_secs(2);
        let img = loop {
            match image::open(&file) {
                Ok(img) => break img.to_rgba8(),
                Err(e) if Instant::now() >= deadline => return Err(e).context("reading spectacle output"),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        let _ = std::fs::remove_file(&file);
        Ok(img)
    }

    fn screenshot_tool() -> anyhow::Result<(RgbaImage, &'static str)> {
        let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("KDE"));
        let mut tools = [(spectacle as fn() -> anyhow::Result<RgbaImage>, "KDE Spectacle"), (grim, "grim")];
        if !kde {
            tools.reverse();
        }
        let mut errors = vec![];
        for (tool, name) in tools {
            match tool() {
                Ok(img) => return Ok((img, name)),
                Err(e) => errors.push(e.to_string()),
            }
        }
        anyhow::bail!("{}", errors.join("; "))
    }

    impl WaylandCapturer {
        fn start_portal(&self) -> anyhow::Result<()> {
            let mut rec = self.recorder.lock().unwrap();
            if rec.is_none() {
                // Blocks until the user answers the screen-share dialog.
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
            let portal = match *self.method.lock().unwrap() {
                CaptureMethod::Portal => true,
                CaptureMethod::Tool => false,
                CaptureMethod::Auto => !*self.tool_works.lock().unwrap().get_or_insert_with(|| screenshot_tool().is_ok()),
            };
            if portal {
                let err = self.start_portal().err().map_or_else(String::new, |e| format!("{e:#}"));
                *self.portal_error.lock().unwrap() = err;
            }
        }

        fn set_method(&self, method: CaptureMethod) {
            *self.method.lock().unwrap() = method;
            *self.tool_works.lock().unwrap() = None;
            // The next draft tick starts again with the new method.
            self.set_active(false);
        }

        fn capture(&self) -> anyhow::Result<RgbaImage> {
            if let Some(frame) = self.latest.lock().unwrap().clone() {
                *self.backend.lock().unwrap() = "ScreenCast portal";
                return Ok(frame);
            }
            if *self.method.lock().unwrap() == CaptureMethod::Portal {
                let err = self.portal_error.lock().unwrap().clone();
                anyhow::ensure!(!err.is_empty(), "no frame from the ScreenCast portal yet; approve the screen-share dialog");
                anyhow::bail!("ScreenCast portal: {err}");
            }
            let (img, name) = screenshot_tool()?;
            *self.backend.lock().unwrap() = name;
            Ok(img)
        }

        fn describe(&self) -> String {
            match *self.backend.lock().unwrap() {
                "" => "Wayland, nothing captured yet".into(),
                name => name.into(),
            }
        }
    }
}
