/// Where a HUD panel sits, in logical pixels.
#[derive(Clone, Copy)]
pub enum Spot {
    /// `x` from the left or right edge, `y` from the top.
    Top { right: bool, x: i32, y: i32 },
    /// Centred horizontally, `bottom` above the bottom edge.
    BottomCenter { bottom: i32 },
    /// The whole monitor.
    Full,
}

/// Shows a HUD panel. On Wayland compositors with layer-shell (KWin, Hyprland, Sway, niri) it becomes an
/// overlay-layer surface: above fullscreen games, never given keyboard focus, no window rules needed.
/// Returns false where it stays a plain always-on-top window (X11, GNOME, Windows).
pub fn show_panel(w: &tauri::WebviewWindow, spot: Spot, namespace: &str) -> bool {
    #[cfg(target_os = "linux")]
    if super::wayland() && gtk_layer_shell::is_supported() {
        if let Ok(gw) = w.gtk_window() {
            use gtk::prelude::*;
            use gtk_layer_shell::{KeyboardMode, Layer, LayerShell};
            // Layer-shell has to be set up before GTK realizes the window.
            gw.unrealize();
            gw.init_layer_shell();
            gw.set_namespace(namespace);
            gw.set_layer(Layer::Overlay);
            gw.set_keyboard_mode(KeyboardMode::None);
            gw.set_exclusive_zone(-1);
            // A layer surface takes its widget's size, and the webview asks for none on first map.
            let (width, height) = gw.default_size();
            gw.set_size_request(width, height);
            // set_ignore_cursor_events shapes the GdkWindow, which GTK overwrites with its own decoration
            // shape on every resize and remap. GTK intersects a widget shape with that one, so it survives
            // (unrealize clears it, hence here).
            gw.input_shape_combine_region(Some(&gtk::cairo::Region::create()));
            place_panel(w, spot, true);
            gw.show_all();
            return true;
        }
    }
    let _ = namespace;
    let _ = w.show();
    place_panel(w, spot, false);
    false
}

pub fn place_panel(w: &tauri::WebviewWindow, spot: Spot, layer: bool) {
    #[cfg(target_os = "linux")]
    if layer {
        if let Ok(gw) = w.gtk_window() {
            use gtk_layer_shell::{Edge, LayerShell};
            match spot {
                Spot::Top { right, x, y } => {
                    gw.set_anchor(Edge::Top, true);
                    gw.set_anchor(Edge::Bottom, false);
                    gw.set_anchor(Edge::Left, !right);
                    gw.set_anchor(Edge::Right, right);
                    gw.set_layer_shell_margin(Edge::Top, y);
                    gw.set_layer_shell_margin(if right { Edge::Right } else { Edge::Left }, x);
                }
                // Anchored to one edge only, a layer surface is centred along it.
                Spot::BottomCenter { bottom } => {
                    gw.set_anchor(Edge::Top, false);
                    gw.set_anchor(Edge::Bottom, true);
                    gw.set_anchor(Edge::Left, false);
                    gw.set_anchor(Edge::Right, false);
                    gw.set_layer_shell_margin(Edge::Bottom, bottom);
                }
                Spot::Full => {
                    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                        gw.set_anchor(edge, true);
                    }
                }
            }
        }
        return;
    }
    let _ = layer;
    let (Ok(Some(m)), Ok(size)) = (w.current_monitor(), w.outer_size()) else { return };
    let scale = m.scale_factor();
    let (pos, area, size) = (m.position().to_logical::<f64>(scale), m.size().to_logical::<f64>(scale), size.to_logical::<f64>(scale));
    let (x, y) = match spot {
        Spot::Top { right, x, y } => {
            (if right { pos.x + area.width - size.width - x as f64 } else { pos.x + x as f64 }, pos.y + y as f64)
        }
        Spot::BottomCenter { bottom } => {
            (pos.x + (area.width - size.width) / 2.0, pos.y + area.height - size.height - bottom as f64)
        }
        Spot::Full => {
            let _ = w.set_size(tauri::LogicalSize::new(area.width, area.height));
            (pos.x, pos.y)
        }
    };
    let _ = w.set_position(tauri::LogicalPosition::new(x, y));
}
