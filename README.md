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

On Plasma (Wayland) the HUD panels are overlay-layer surfaces, so they stay above fullscreen Dota and never
take keyboard focus. No KWin rule is needed. If the hotkeys don't reach LowRank while Dota has focus, bind
`lowrank --toggle hud` (and `lowrank --coach` if you use the coach) in System Settings > Keyboard > Shortcuts.
On NVIDIA, LowRank turns off WebKit's DMA-BUF renderer by itself to avoid blank windows.

In the LowRank window, click **Install gamestate_integration_lowrank.cfg** and restart Dota 2.

## HUD

The HUD is three click-through panels, plus a fourth over Dota's hero picker while you pick. Nothing on them
takes clicks or keys:

- **Left** (12 px from the left, 80 from the top): mode, your position, clock, pull/stack/night strip, timers,
  pace, hero picks and lane tips.
- **Right** (y 300, over the shop): what to buy next with cost and time to afford it, counter items against
  the enemy draft, teammates' next core items, and the coach tip. During strategy time it lists starting items
  to buy before the horn.
- **Bottom centre** (210 px above the bottom edge, above the ability bar): all ten Invoker spells with their
  cooldowns, including swapped-out ones, when you play Invoker.
- **Hero picker** (whole screen, only during hero selection until you pick): every hero's rating on the top
  edge of its portrait, the same estimate the pick list uses. It's grey when the hero plays none of the open
  positions.

Positions are tuned for 1920x1200; move each panel and set the opacity under **HUD position and look**.
Pick Normal or Turbo under **Game mode** when the game doesn't report it.

Hotkeys: `Alt+H` shows or hides all panels, `Ctrl+Alt+C` asks the coach for a tip (only while the coach is on).
LowRank sits in the system tray (on Plasma it may start under the hidden-icons arrow): **Open LowRank**,
**Show / hide HUD**, **Ask coach**, **Quit LowRank**. Closing the LowRank window hides it to the tray; Quit
there, the **Quit LowRank** button, or `lowrank --quit` closes the app and the HUD. Starting `lowrank` again
reopens the window. Without a tray (no AppIndicator library), closing the window quits.

## Hero picks and items by position

Under **Your position** pick the role you queued for (1 Carry to 5 Hard support), or leave it on **Auto**: picks
then cover the positions your allies' heroes leave open, and once you pick, your hero gets the position left for
it. `src-tauri/data/positions.json` lists where each hero is played, most common first.

Each suggested hero shows its position and an estimated change in win chance, the sum of four parts:

- its win rate in your medal bracket and the two next to it (all public games until GSI has your account ID),
- how it does against each enemy and next to each ally beyond what both heroes' own win rates predict, counted
  over the newest ~500k All Pick and ~300k Turbo public games (OpenDota explorer, refreshed daily),
- your own record on the hero (comfort pool),
- minus 1 point per step away from the hero's usual position.

The same rating appears over every hero in Dota's picker. LowRank works out which hero sits in which tile from
the picker's default layout (sorted by **Attributes**: strength, agility, intelligence and universal groups, 6
rows each, heroes in English name order), measured on a 1920x1080 screen (`grid` in `draft_layout.json`). It only
draws the ratings once a screenshot shows portraits in exactly the cells that layout expects and blanks in the
rest. Another sort, a custom hero grid or a non-English client is either not recognised (the HUD says "hero grid
not recognised") or, for a client that sorts names differently, can put ratings on the wrong heroes.

Small samples are shrunk toward zero, so a counter needs a real record behind it to move a hero up. The line under
each hero names the enemies it beats or is weak against and the ally it pairs well with. In Turbo the enemy draft
is hidden, so only synergy, win rate and comfort count. After you pick, the panel switches to your lane matchups.

**Buy next** follows the position too: supports only see support items after the horn (`roles` in `modes.json`),
cores never see wards, smoke or dust. A component listed next to the item it builds into is folded into that
item, and components you already carry come off its price. Items a patch removed (7.42: Javelin, Helm of the Overlord,
Khanda) are dropped even though OpenDota still lists them and older pro games still buy them: on every new patch
LowRank reads the last two years of Valve's patch notes, and an item whose latest entry is "Item removed from the
game" is left out until a later patch mentions it again.

## Draft capture

During hero selection and strategy time LowRank reads the hero portraits on the top bar; nothing is captured
in game, where GSI provides the data. On KDE Wayland it uses Spectacle, which takes screenshots without a
screen-share dialog, so **no permission prompt is expected**. Hyprland, Sway and niri use grim (Hyprland: the
focused monitor only). Without either, or with the method set to **ScreenCast portal** under **Draft capture**,
the XDG portal asks once per app run (`xdg-desktop-portal-kde` on Plasma). **Test capture** grabs one frame,
reports the resolution and how many heroes it matched, and saves it as `capture-test.png` (owner-only) in the
data dir; a test taken during a draft is the screenshot to calibrate the draft reader with (see below).

## AI coach (optional, off by default)

Under **AI coach** turn the coach on, paste a [Groq](https://console.groq.com/keys) key (or set `GROQ_API_KEY`)
and click **Save and test**. Any OpenAI-compatible `/v1` endpoint works too, for example a local Ollama or LM
Studio at `http://localhost:11434/v1` with no key; plain `http` is only allowed to localhost. The coach gets
hero names, items, gold, the clock, the patch and the HUD's own suggestions, never your account ID, Steam name,
GSI token or screenshots, and may only recommend items the HUD already lists. The key stays in
`settings.json` (owner-only) and never reaches the webview; changing the endpoint clears it.

Ask questions in the LowRank window, or get a short tip on the right panel from the tray or `Ctrl+Alt+C`.
**Automatic tips** add one at strategy time and one every 5 game minutes, well inside Groq's free tier.
Without a key or network, everything else works as before.

Timer tables (`src-tauri/data/modes.json`) were checked against Valve's patch notes up to 7.42a. On every
patch check (launch and every 6 hours) LowRank re-syncs hero, item, matchup and benchmark data. It also reads
the notes of any newer patch and lists lines that mention timings in the LowRank window. Roshan, Aegis and
Tormentor timers are left to the game, which shows them by the minimap since 7.38/7.40/7.42.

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

The top-bar slot geometry in `src-tauri/data/draft_layout.json` was measured on a real 1920x1080
strategy-time screen (`fixtures/draft/strategy_1080p.png`). During hero selection the colour strip sits under
the portraits instead of above them (`fixtures/draft/hero_grid_1080p.png`), so each slot is also tried up to 6 px
higher at 1080p. If heroes are misread, take a screenshot during hero selection, then:

```sh
cargo run --bin lowrank-sim -- crops screenshot.png --out crops
```

`crops/slots.png` shows the boxes, and each crop lists the hero it matched. Adjust the slots (units of
screen height, `x` measured from the screen centre) and drop the edited file into the config dir
(`~/.config/gg.lowrank.app` or `%APPDATA%\gg.lowrank.app`). `modes.json` (timers, item pacing, role item
lists), `counters.json` and `positions.json` can be overridden the same way.
