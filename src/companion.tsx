import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useState, type ReactNode } from "react";
import { useHud, useNow, type HudPlacement, type SetupInfo } from "./api";

const COMPOSITOR_RULES: { name: string; code: string }[] = [
  {
    name: "Hyprland 0.55+ (hyprland.lua)",
    code: `hl.window_rule({
    match       = { title = "^(LowRank HUD)$" },
    float       = true,
    pin         = true,
    size        = { 300, 700 },
    move        = { 12, 80 },
    no_focus    = true,
    no_shadow   = true,
    no_blur     = true,
    border_size = 0,
    decorate    = false,
})`,
  },
  {
    name: "Hyprland (hyprland.conf)",
    code: `windowrule = float, title:^(LowRank HUD)$
windowrule = pin, title:^(LowRank HUD)$
windowrule = size 300 700, title:^(LowRank HUD)$
windowrule = move 12 80, title:^(LowRank HUD)$
windowrule = nofocus, title:^(LowRank HUD)$
windowrule = noshadow, title:^(LowRank HUD)$
windowrule = noblur, title:^(LowRank HUD)$
windowrule = noborder, title:^(LowRank HUD)$`,
  },
  {
    name: "Niri (config.kdl)",
    code: `window-rule {
    match title="^LowRank HUD$"
    open-floating true
    open-focused false
    default-column-width { fixed 300; }
    default-window-height { fixed 700; }
    default-floating-position x=12 y=80 relative-to="top-left"
    draw-border-with-background false
    shadow { off; }
}`,
  },
  {
    name: "KWin on X11 (Window Rules, import as .kwinrule)",
    code: `[LowRank HUD]
Description=LowRank HUD
title=LowRank HUD
titlematch=1
type=16
typerule=2
above=true
aboverule=2
skiptaskbar=true
skiptaskbarrule=2
skippager=true
skippagerrule=2
acceptfocus=false
acceptfocusrule=2
position=12,80
positionrule=2
size=300,700
sizerule=2
noborder=true
noborderrule=2`,
  },
  {
    name: "COSMIC",
    code: `Settings > Desktop > Window management > Floating window exceptions:
add the title "LowRank HUD", then right-click its header once
and enable "Always on top" and "Sticky".`,
  },
];

const PLACES: { name: string; at: Pick<HudPlacement, "right" | "x" | "y"> }[] = [
  { name: "Top left", at: { right: false, x: 12, y: 80 } },
  { name: "Middle left", at: { right: false, x: 12, y: 320 } },
  { name: "Top right", at: { right: true, x: 12, y: 80 } },
  { name: "Middle right", at: { right: true, x: 12, y: 320 } },
];

function Placement({ initial }: { initial: HudPlacement }) {
  const [at, setAt] = useState(initial);
  const apply = (next: HudPlacement) => {
    setAt(next);
    invoke("set_hud_placement", { placement: next });
  };
  const num = (v: string) => Math.max(0, Math.round(Number(v) || 0));
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap gap-2">
        {PLACES.map((p) => {
          const on = p.at.right === at.right && p.at.x === at.x && p.at.y === at.y;
          return (
            <button
              key={p.name}
              onClick={() => apply({ ...at, ...p.at })}
              aria-pressed={on}
              className={`rounded-md border px-3 py-1.5 text-sm ${
                on ? "border-amber/70 text-amber" : "border-line bg-raised text-ink hover:border-amber/60"
              }`}
            >
              {p.name}
            </button>
          );
        })}
      </div>
      <div className="grid grid-cols-3 gap-3">
        <Field label="Side">
          <select className={inputCls} value={at.right ? "right" : "left"} onChange={(e) => apply({ ...at, right: e.target.value === "right" })}>
            <option value="left">Left</option>
            <option value="right">Right</option>
          </select>
        </Field>
        <Field label="From the side (px)">
          <input className={inputCls} type="number" min={0} value={at.x} onChange={(e) => apply({ ...at, x: num(e.target.value) })} />
        </Field>
        <Field label="From the top (px)">
          <input className={inputCls} type="number" min={0} value={at.y} onChange={(e) => apply({ ...at, y: num(e.target.value) })} />
        </Field>
      </div>
      <Field label={`Panel opacity ${Math.round(at.opacity * 100)}%`}>
        <input
          type="range"
          min={20}
          max={100}
          value={Math.round(at.opacity * 100)}
          onChange={(e) => apply({ ...at, opacity: Number(e.target.value) / 100 })}
          className="accent-amber"
        />
      </Field>
      <p className="text-xs text-dim">
        Changes apply to the HUD right away. The right side sits over the shop while it is open; the bottom corners are left free
        for the minimap and the shop button.
      </p>
    </div>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="rounded-lg border border-line bg-surface p-4">
      <h2 className="mb-3 text-[11px] font-semibold uppercase tracking-[0.14em] text-faint">{title}</h2>
      <div className="space-y-3 text-sm">{children}</div>
    </section>
  );
}

function Btn({ onClick, children, disabled }: { onClick: () => void; children: ReactNode; disabled?: boolean }) {
  return (
    <button
      onClick={onClick}
      disabled={disabled}
      className="rounded-md border border-line bg-raised px-3 py-1.5 text-sm text-ink hover:border-amber/60 disabled:cursor-not-allowed disabled:opacity-40"
    >
      {children}
    </button>
  );
}

function Code({ children }: { children: string }) {
  return (
    <pre className="overflow-x-auto rounded-md border border-line bg-page p-3 font-mono text-[11px] leading-relaxed text-dim">
      {children}
    </pre>
  );
}

function Fold({ title, children }: { title: string; children: ReactNode }) {
  return (
    <details className="group rounded-md border border-line">
      <summary className="cursor-pointer select-none px-3 py-2 text-dim hover:text-ink">{title}</summary>
      <div className="px-3 pb-3">{children}</div>
    </details>
  );
}

const Field = ({ label, children }: { label: string; children: ReactNode }) => (
  <label className="flex flex-col gap-1">
    <span className="text-xs text-dim">{label}</span>
    {children}
  </label>
);

const inputCls = "rounded-md border border-line bg-page px-2.5 py-1.5 font-mono text-xs text-ink focus:border-amber/70 focus:outline-none";

export function Companion() {
  const [info, setInfo] = useState<SetupInfo | null>(null);
  const [dir, setDir] = useState("");
  const [bind, setBind] = useState("0.0.0.0");
  const [account, setAccount] = useState("");
  const [msg, setMsg] = useState("");
  const hud = useHud();
  const now = useNow();

  const refresh = useCallback(async () => {
    const i = await invoke<SetupInfo>("setup_info");
    setInfo(i);
    return i;
  }, []);

  useEffect(() => {
    refresh().then((i) => {
      setDir(i.gsi_dir ?? "");
      setBind(i.bind);
      setAccount(i.account_id?.toString() ?? "");
    });
    const unlisten = listen("sync", () => refresh());
    return () => {
      unlisten.then((f) => f());
    };
  }, [refresh]);

  if (!info) return null;

  const install = async () => {
    try {
      setMsg(`Wrote ${await invoke<string>("install_gsi_cfg", { dir })}. Restart Dota 2 to load it.`);
    } catch (e) {
      setMsg(`Could not write config: ${e}`);
    }
    refresh();
  };

  const save = async () => {
    const id = account.trim() === "" ? null : Number(account);
    if (id !== null && (!Number.isInteger(id) || id <= 0)) {
      setMsg("Account ID must be a positive number (the Steam32 ID shown on OpenDota).");
      return;
    }
    try {
      await invoke("save_settings", { bind, accountId: id });
      setMsg(bind === info.bind ? "Saved." : "Saved. Restart LowRank to apply the new listen address.");
    } catch (e) {
      setMsg(`${e}`);
    }
    refresh();
  };

  const lastPayload = hud && hud.updated_ms > 0 ? Math.round((now - hud.updated_ms) / 1000) : null;

  return (
    <main className="mx-auto flex max-w-3xl flex-col gap-4 p-6">
      <header className="flex items-baseline gap-3">
        <h1 className="text-lg font-semibold tracking-tight">LowRank</h1>
        <span className="font-mono text-xs text-dim">
          GSI {info.bind}:{info.port}
          {lastPayload === null ? ", no payload yet" : `, last payload ${lastPayload}s ago`}
        </span>
      </header>
      {info.gsi_error && <p className="rounded-md border border-dire/60 px-3 py-2 text-sm text-dire">{info.gsi_error}</p>}
      {msg && <p className="rounded-md border border-amber/50 px-3 py-2 text-sm text-amber">{msg}</p>}

      <Section title="Game State Integration">
        <p className="text-dim">
          {info.gsi_dir ? (info.cfg_installed ? "Config installed in your Dota 2 folder." : "Dota 2 found. Install the config, then restart Dota 2.") : "Dota 2 not found in the usual Steam libraries. Paste the gamestate_integration folder path."}
        </p>
        <Field label="game/dota/cfg/gamestate_integration">
          <input className={inputCls} value={dir} onChange={(e) => setDir(e.target.value)} spellCheck={false} />
        </Field>
        <Btn onClick={install} disabled={!dir.trim()}>
          Install gamestate_integration_lowrank.cfg
        </Btn>
        <Fold title="Config file contents">
          <Code>{info.cfg}</Code>
          <p className="mt-2 text-xs text-dim">
            Dota on another PC (LAN or Tailscale): copy this file there, replace 127.0.0.1 with this machine's address, and listen on 0.0.0.0.
          </p>
        </Fold>
        <div className="grid grid-cols-2 gap-3">
          <Field label="Listen on">
            <select className={inputCls} value={bind} onChange={(e) => setBind(e.target.value)}>
              <option value="0.0.0.0">0.0.0.0 (LAN / Tailscale)</option>
              <option value="127.0.0.1">127.0.0.1 (this PC only)</option>
            </select>
          </Field>
          <Field label="Steam32 account ID (comfort pool)">
            <input className={inputCls} value={account} onChange={(e) => setAccount(e.target.value)} placeholder="filled from GSI" />
          </Field>
        </div>
        <Btn onClick={save}>Save</Btn>
      </Section>

      <Section title="HUD position and look">
        <Placement initial={info.hud} />
      </Section>

      <Section title="Overlay">
        <p className="text-dim">
          <kbd className="font-mono text-ink">Alt+L</kbd> switches the HUD between click-through and interactive.{" "}
          <kbd className="font-mono text-ink">Alt+H</kbd> shows or hides it.
        </p>
        <div className="flex gap-2">
          <Btn onClick={() => invoke("overlay", { what: "click" })}>Toggle click-through</Btn>
          <Btn onClick={() => invoke("overlay", { what: "visible" })}>Show / hide HUD</Btn>
        </div>
        {info.os === "windows" && (
          <p className="text-dim">Run Dota 2 in Borderless Window mode. Exclusive fullscreen draws over every overlay.</p>
        )}
        {info.os === "linux" && (
          <>
            <p className="text-dim">
              {info.hud_layer
                ? "The HUD runs on the Wayland overlay layer: it stays above fullscreen Dota, never takes keyboard focus, and needs no window rules."
                : info.wayland
                  ? "This compositor has no overlay layer (layer-shell), so add a rule for the \"LowRank HUD\" window below."
                  : "X11: the HUD places itself. On KDE, add the KWin rule below so it stays above fullscreen Dota."}
            </p>
            <p className="text-dim">
              If Alt+L or Alt+H do nothing while Dota has focus, bind these commands as desktop shortcuts instead (KDE: System
              Settings, Keyboard, Shortcuts, Add New, Command or Script):
            </p>
            <Code>{`${info.exe} --toggle click    # Alt+L
${info.exe} --toggle hud      # Alt+H`}</Code>
            <Fold title={info.hud_layer ? "Window rules (only needed without the overlay layer)" : "Window rules"}>
              <div className="space-y-2">
                {COMPOSITOR_RULES.map((r) => (
                  <div key={r.name}>
                    <p className="mb-1 text-xs text-dim">{r.name}</p>
                    <Code>{r.code}</Code>
                  </div>
                ))}
              </div>
            </Fold>
          </>
        )}
      </Section>

      <Section title="Hero data">
        <dl className="grid grid-cols-[auto_1fr] gap-x-6 gap-y-1 font-mono text-xs">
          <dt className="text-dim">Patch</dt>
          <dd>{info.patch ?? "-"}</dd>
          <dt className="text-dim">Heroes / portraits</dt>
          <dd>
            {info.heroes} / {info.portraits}
          </dd>
          <dt className="text-dim">Matchup rows</dt>
          <dd>{info.matchups}</dd>
          <dt className="text-dim">Last sync</dt>
          <dd>{info.synced_at ? new Date(info.synced_at * 1000).toLocaleString() : "never"}</dd>
          <dt className="text-dim">Status</dt>
          <dd className="break-words">{info.sync_status || "idle"}</dd>
        </dl>
        <Btn onClick={() => invoke("sync_now").then(refresh)}>Sync now</Btn>
        {info.timer_notes.length === 0 ? (
          <p className="text-xs text-dim">
            Timer tables checked against patch {info.tables_patch}
            {info.patch && info.patch !== info.tables_patch ? `; no timing changes in later patch notes.` : "."}
          </p>
        ) : (
          <Fold title={`Patches after ${info.tables_patch} mention timings (${info.timer_notes.length})`}>
            <p className="mb-2 text-xs text-amber">
              Check these against modes.json. Hero, item and matchup data already follow the new patch.
            </p>
            <ul className="space-y-1 text-xs text-dim">
              {info.timer_notes.map((n) => (
                <li key={n}>{n}</li>
              ))}
            </ul>
          </Fold>
        )}
        <p className="text-xs text-dim">
          Patch checks run every 6 hours. To adjust timers, counter items or portrait slots, put modes.json, counters.json or
          draft_layout.json in <span className="font-mono">{info.config_dir}</span>.
        </p>
      </Section>

      <Section title="Offline testing">
        {info.mock_draft && <p className="text-amber">Draft capture reads {info.mock_draft}</p>}
        <Code>{`cd src-tauri
cargo run --bin lowrank-sim -- replay ../fixtures/turbo_match.jsonl --speed 5
cargo run --bin lowrank-sim -- mock-draft --heroes axe,lion,-,-,-,-,-,-,-,- --out ../fixtures/draft/mock.png
cargo run --bin lowrank -- --mock-draft-image ../fixtures/draft/mock.png`}</Code>
      </Section>
    </main>
  );
}
