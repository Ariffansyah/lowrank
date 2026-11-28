use crate::settings::HudPlacement;

/// Shows the HUD. On Wayland compositors with layer-shell (KWin, Hyprland, Sway, niri) it becomes an
/// overlay-layer surface: above fullscreen games, never given keyboard focus, no window rules needed.
/// Returns false where it stays a plain always-on-top window (X11, GNOME, Windows).
pub fn show_hud(w: &tauri::WebviewWindow, at: HudPlacement) -> bool {
    #[cfg(target_os = "linux")]
    if super::wayland() && gtk_layer_shell::is_supported() {
        if let Ok(gw) = w.gtk_window() {
            use gtk::prelude::*;
            use gtk_layer_shell::{KeyboardMode, Layer, LayerShell};
            // Layer-shell has to be set up before GTK realizes the window.
            gw.unrealize();
            gw.init_layer_shell();
            gw.set_namespace("lowrank-hud");
            gw.set_layer(Layer::Overlay);
            gw.set_keyboard_mode(KeyboardMode::None);
            gw.set_exclusive_zone(-1);
            // A layer surface takes its widget's size, and the webview asks for none on first map.
            let (width, height) = gw.default_size();
            gw.set_size_request(width, height);
            place_hud(w, at, true);
            gw.show_all();
            return true;
        }
    }
    let _ = w.show();
    place_hud(w, at, false);
    false
}

pub fn place_hud(w: &tauri::WebviewWindow, at: HudPlacement, layer: bool) {
    #[cfg(target_os = "linux")]
    if layer {
        if let Ok(gw) = w.gtk_window() {
            use gtk_layer_shell::{Edge, LayerShell};
            gw.set_anchor(Edge::Top, true);
            gw.set_anchor(Edge::Left, !at.right);
            gw.set_anchor(Edge::Right, at.right);
            gw.set_layer_shell_margin(Edge::Top, at.y);
            gw.set_layer_shell_margin(if at.right { Edge::Right } else { Edge::Left }, at.x);
        }
        return;
    }
    let _ = layer;
    let (Ok(Some(m)), Ok(size)) = (w.current_monitor(), w.outer_size()) else { return };
    let scale = m.scale_factor();
    let (pos, area, size) = (m.position().to_logical::<f64>(scale), m.size().to_logical::<f64>(scale), size.to_logical::<f64>(scale));
    let x = if at.right { pos.x + area.width - size.width - at.x as f64 } else { pos.x + at.x as f64 };
    let _ = w.set_position(tauri::LogicalPosition::new(x, pos.y + at.y as f64));
}
