//! OS-specific adapters: screen capture backends and Steam/Dota 2 install discovery.

mod capture;
mod overlay;
pub mod steam;

pub use capture::{screen_capturer, ScreenCapturer};
pub use overlay::{place_panel, show_panel, Spot};

pub fn os() -> &'static str {
    std::env::consts::OS
}

pub fn wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}
