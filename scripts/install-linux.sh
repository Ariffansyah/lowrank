#!/usr/bin/env bash
# Builds LowRank from this checkout and installs it for the current user.
#
#   scripts/install-linux.sh              install system packages (asks for sudo), build, install
#   scripts/install-linux.sh --no-deps    skip system packages
#   scripts/install-linux.sh --uninstall  remove the installed files (keeps settings and hero data)
#
# Installs to ~/.local by default; set PREFIX to change it. Run it again after `git pull` to update.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
BIN="$PREFIX/bin"
DESKTOP_FILE="$DATA/applications/lowrank.desktop"
ICON_FILE="$DATA/icons/hicolor/128x128/apps/lowrank.png"

say() { printf '\033[1;33m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

uninstall() {
    rm -f "$BIN/lowrank" "$BIN/lowrank-sim" "$DESKTOP_FILE" "$ICON_FILE"
    say "Removed LowRank. Settings and hero data stay in ~/.config/gg.lowrank.app and ~/.local/share/gg.lowrank.app."
}

desktop_tool() {
    case "${XDG_CURRENT_DESKTOP:-}" in
        *KDE*) echo spectacle ;;
        *Hyprland* | *sway* | *niri* | *river* | *wlroots*) echo grim ;;
    esac
}

install_deps() {
    local tool
    tool="$(desktop_tool)"
    if command -v pacman >/dev/null; then
        local pkgs=(base-devel clang pkgconf webkit2gtk-4.1 gtk3 libsoup3 gtk-layer-shell libpipewire libxcb mesa wayland dbus
            libayatana-appindicator nodejs pnpm)
        command -v cargo >/dev/null || pkgs+=(rustup)
        [[ -n "$tool" ]] && pkgs+=("$tool")
        sudo pacman -S --needed "${pkgs[@]}"
    elif command -v apt-get >/dev/null; then
        local pkgs=(build-essential clang pkg-config curl file libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev
            librsvg2-dev libgtk-layer-shell-dev libpipewire-0.3-dev libspa-0.2-dev libgbm-dev libwayland-dev
            libxcb1-dev libxcb-randr0-dev libdbus-1-dev libayatana-appindicator3-dev nodejs npm)
        [[ "$tool" == spectacle ]] && pkgs+=(kde-spectacle)
        [[ "$tool" == grim ]] && pkgs+=(grim)
        sudo apt-get update && sudo apt-get install -y "${pkgs[@]}"
    elif command -v dnf >/dev/null; then
        local pkgs=(gcc gcc-c++ make clang pkgconf-pkg-config curl file webkit2gtk4.1-devel gtk3-devel libsoup3-devel
            gtk-layer-shell-devel pipewire-devel mesa-libgbm-devel wayland-devel libxcb-devel dbus-devel
            libayatana-appindicator-gtk3 nodejs npm)
        [[ -n "$tool" ]] && pkgs+=("$tool")
        sudo dnf install -y "${pkgs[@]}"
    else
        say "Unknown package manager: install the WebKitGTK 4.1, gtk-layer-shell, PipeWire and libgbm development packages yourself."
    fi

    if ! command -v cargo >/dev/null || ! cargo --version >/dev/null 2>&1; then
        if command -v rustup >/dev/null; then
            rustup default stable
        else
            say "Installing Rust with rustup (https://rustup.rs)"
            curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
        fi
    fi
}

check_tools() {
    [[ -f "$HOME/.cargo/env" ]] && source "$HOME/.cargo/env"
    command -v cargo >/dev/null || die "cargo not found; install Rust from https://rustup.rs"
    command -v node >/dev/null || die "node not found; install Node.js 20 or newer"
    local node_major
    node_major="$(node -p 'process.versions.node.split(".")[0]')"
    ((node_major >= 20)) || die "Node.js $node_major is too old; LowRank needs 20 or newer"
    if ! command -v pnpm >/dev/null; then
        command -v corepack >/dev/null || die "pnpm not found and no corepack to provide it"
        # The Tauri build calls `pnpm` itself, so put a corepack shim on PATH instead of a global install.
        local shims="$ROOT/node_modules/.lowrank-bin"
        mkdir -p "$shims"
        corepack enable --install-directory "$shims" pnpm
        export PATH="$shims:$PATH"
    fi
}

build() {
    cd "$ROOT"
    say "Installing frontend packages"
    pnpm install --frozen-lockfile
    say "Building LowRank (the first build takes a few minutes)"
    pnpm tauri build --no-bundle
    cargo build --release --bin lowrank-sim --manifest-path src-tauri/Cargo.toml
}

install_files() {
    local out="$ROOT/src-tauri/target/release"
    install -Dm755 "$out/lowrank" "$BIN/lowrank"
    install -Dm755 "$out/lowrank-sim" "$BIN/lowrank-sim"
    install -Dm644 "$ROOT/src-tauri/icons/128x128.png" "$ICON_FILE"
    mkdir -p "$(dirname "$DESKTOP_FILE")"
    cat >"$DESKTOP_FILE" <<EOF
[Desktop Entry]
Type=Application
Name=LowRank
Comment=Dota 2 draft and in-game helper
Exec=$BIN/lowrank
Icon=lowrank
Terminal=false
Categories=Game;Utility;
StartupWMClass=lowrank
EOF
    command -v update-desktop-database >/dev/null && update-desktop-database "$(dirname "$DESKTOP_FILE")" || true
}

main() {
    local deps=1
    for arg in "$@"; do
        case "$arg" in
            --uninstall) uninstall; return ;;
            --no-deps) deps=0 ;;
            -h | --help) sed -n '2,8p' "${BASH_SOURCE[0]}"; return ;;
            *) die "unknown option $arg" ;;
        esac
    done
    [[ "$(id -u)" -ne 0 ]] || die "run this as your normal user; it asks for sudo only for system packages"
    ((deps)) && install_deps
    check_tools
    build
    install_files

    say "Installed $BIN/lowrank and $BIN/lowrank-sim"
    case ":$PATH:" in *":$BIN:"*) ;; *) say "Add $BIN to your PATH to run lowrank from a terminal." ;; esac
    say "Start LowRank from your app menu, then click 'Install gamestate_integration_lowrank.cfg' and restart Dota 2."
    if [[ "${XDG_CURRENT_DESKTOP:-}" == *KDE* ]]; then
        say "KDE: if Alt+H doesn't work in game, bind '$BIN/lowrank --toggle hud' in System Settings > Keyboard >"
        say "     Shortcuts > Add New > Command or Script. The tray icon may start under the hidden-icons arrow."
    fi
}

main "$@"
