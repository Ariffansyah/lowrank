# LowRank

Dota 2 overlay and companion for Linux and Windows (Tauri v2). Passive only: Valve's Game State
Integration, public web APIs (OpenDota, Valve patch feed), and screen capture of the top bar during the draft.

## Run

```sh
pnpm install
pnpm tauri dev            # app; first launch syncs ~5 min of OpenDota data
pnpm tauri build          # installers in src-tauri/target/release/bundle
```

### Linux install

```sh
git clone <this repo> lowrank && cd lowrank
scripts/install-linux.sh          # installs build packages (pacman, apt or dnf; asks for sudo), builds, installs to ~/.local
scripts/install-linux.sh --uninstall
```

Run it again after `git pull` to update. It also installs Spectacle on KDE or grim on wlroots compositors for
the draft reader.

### Windows and prebuilt Linux packages

`.github/workflows/build.yml` runs the tests, then builds Windows (`.msi`, setup `.exe`) and Linux (`.AppImage`,
`.deb`, `.rpm`) packages on every push. Download them from the run's artifacts. Pushing a `v*` tag (for example
`git tag v0.1.0 && git push --tags`) also attaches them to a draft GitHub release. The Linux packages are built on
Ubuntu 24.04. On Wayland prefer the install script: the AppImage's bundled GTK runs under XWayland, so the HUD
can't use the overlay layer there.

On Plasma (Wayland) the HUD is an overlay-layer surface, so it stays above fullscreen Dota and never takes
keyboard focus. No KWin rule is needed. The draft reader takes screenshots with Spectacle, so no screen-share
dialog appears. If Alt+L / Alt+H don't reach LowRank while Dota has focus, bind
`lowrank --toggle click` and `lowrank --toggle hud` in System Settings > Keyboard > Shortcuts.
On NVIDIA, LowRank turns off WebKit's DMA-BUF renderer by itself to avoid blank windows.

In the LowRank window, click **Install gamestate_integration_lowrank.cfg** and restart Dota 2.
Hotkeys: `Alt+L` click-through vs interactive, `Alt+H` show/hide the HUD.

Timer tables (`src-tauri/data/modes.json`) were checked against Valve's patch notes up to 7.42a. On every
patch check (launch and every 6 hours) LowRank re-syncs hero, item, matchup and benchmark data. It also reads
the notes of any newer patch and lists lines that mention timings in the LowRank window. Roshan, Aegis and
Tormentor timers are left to the game, which shows them by the minimap since 7.38/7.40/7.42.

In game the HUD also shows your teammates' next core items (from the heroes read off the draft screen)
and, when you play Invoker, the cooldown of all ten spells, including ones you have swapped out.

`cargo test` includes `tests/no_game_access.rs`, which fails if the code or its dependencies gain
anything that reads or writes another process, injects into it, or sends input.

## Offline workflow (no Dota 2 needed)

```sh
cd src-tauri
cargo test                                                    # includes fixtures/draft screenshot cases
cargo run --bin lowrank-sim -- replay ../fixtures/normal_match.jsonl --speed 5
cargo run --bin lowrank-sim -- replay ../fixtures/turbo_match.jsonl --speed 2
cargo run --bin lowrank-sim -- record --out ../fixtures/gsi_trace.jsonl   # instead of the app, during a real game
cargo run --bin lowrank-sim -- mock-draft --heroes axe,lion,-,-,-,lina,-,-,-,- --out ../fixtures/draft/mock.png
cargo run --bin lowrank -- --mock-draft-image ../fixtures/draft/mock.png
```

A screenshot fixture is `fixtures/draft/<name>.png` plus `<name>.json` with the 10 expected hero names
(Radiant 1-5, then Dire 1-5, `null` for empty).

## Calibrating the draft reader

The top-bar slot geometry in `src-tauri/data/draft_layout.json` is an estimate and has not been checked
against a real draft screen. Take a screenshot during hero selection, then:

```sh
cargo run --bin lowrank-sim -- crops screenshot.png --out crops
```

`crops/slots.png` shows the boxes, and each crop lists the hero it matched. Adjust the slots (units of
screen height, `x` measured from the screen centre) and drop the edited file into the config dir
(`~/.config/gg.lowrank.app` or `%APPDATA%\gg.lowrank.app`). `modes.json` (timers, item pacing) and
`counters.json` can be overridden the same way.
