import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useState, type ReactNode } from "react";
import {
  POSITIONS,
  useHud,
  useNow,
  type CaptureMethod,
  type CaptureTest,
  type HudPlacement,
  type HudState,
  type PanelSpot,
  type SetupInfo,
} from "./api";

const HUD_TITLES = "^(LowRank HUD|LowRank Items|LowRank Invoker)$";

// Only for setups without the overlay layer. Every panel places itself, so no rule sets a size or position.
const COMPOSITOR_RULES: { name: string; code: string }[] = [
  {
    name: "Hyprland 0.55+ (hyprland.lua)",
    code: `hl.window_rule({
    match       = { title = "${HUD_TITLES}" },
    float       = true,
    pin         = true,
    no_focus    = true,
    no_shadow   = true,
    no_blur     = true,
    border_size = 0,
    decorate    = false,
})`,
  },
  {
    name: "Hyprland (hyprland.conf)",
    code: ["float", "pin", "nofocus", "noshadow", "noblur", "noborder"].map((r) => `windowrule = ${r}, title:${HUD_TITLES}`).join("\n"),
  },
  {
    name: "Niri (config.kdl)",
    code: `window-rule {
    match title="${HUD_TITLES}"
    open-floating true
    open-focused false
    draw-border-with-background false
    shadow { off; }
}`,
  },
  {
    name: "KWin on X11 (Window Rules, import as .kwinrule)",
    code: `[LowRank HUD]
Description=LowRank HUD
title=${HUD_TITLES}
titlematch=3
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
noborder=true
noborderrule=2`,
  },
  {
    name: "COSMIC",
    code: `Settings > Desktop > Window management > Floating window exceptions:
add the titles "LowRank HUD", "LowRank Items" and "LowRank Invoker",
then right-click each header once and enable "Always on top" and "Sticky".`,
  },
];

type Preset = { name: string; at: PanelSpot };

const MAIN_PLACES: Preset[] = [
  { name: "Top left", at: { right: false, x: 12, y: 80 } },
  { name: "Middle left", at: { right: false, x: 12, y: 320 } },
  { name: "Top right", at: { right: true, x: 12, y: 80 } },
  { name: "Middle right", at: { right: true, x: 12, y: 320 } },
];

const ITEM_PLACES: Preset[] = [
  { name: "Right middle", at: { right: true, x: 12, y: 300 } },
  { name: "Right top", at: { right: true, x: 12, y: 80 } },
  { name: "Left middle", at: { right: false, x: 12, y: 320 } },
];

const num = (v: string) => Math.max(0, Math.round(Number(v) || 0));

function SpotFields({ title, at, presets, onChange }: { title: string; at: PanelSpot; presets: Preset[]; onChange: (s: PanelSpot) => void }) {
  return (
    <fieldset className="space-y-2">
      <legend className="mb-2 text-xs font-medium text-ink">{title}</legend>
      <div className="flex flex-wrap gap-2">
        {presets.map((p) => {
          const on = p.at.right === at.right && p.at.x === at.x && p.at.y === at.y;
          return (
            <button
              key={p.name}
              onClick={() => onChange(p.at)}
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
          <select className={inputCls} value={at.right ? "right" : "left"} onChange={(e) => onChange({ ...at, right: e.target.value === "right" })}>
            <option value="left">Left</option>
            <option value="right">Right</option>
          </select>
        </Field>
        <Field label="From the side (px)">
          <input className={inputCls} type="number" min={0} value={at.x} onChange={(e) => onChange({ ...at, x: num(e.target.value) })} />
        </Field>
        <Field label="From the top (px)">
          <input className={inputCls} type="number" min={0} value={at.y} onChange={(e) => onChange({ ...at, y: num(e.target.value) })} />
        </Field>
      </div>
    </fieldset>
  );
}

function Placement({ initial }: { initial: HudPlacement }) {
  const [at, setAt] = useState(initial);
  const apply = (next: HudPlacement) => {
    setAt(next);
    invoke("set_hud_placement", { placement: next });
  };
  return (
    <div className="space-y-4">
      <SpotFields
        title="Timers and draft"
        at={{ right: at.right, x: at.x, y: at.y }}
        presets={MAIN_PLACES}
        onChange={(s) => apply({ ...at, ...s })}
      />
      <SpotFields title="Buy list" at={at.items} presets={ITEM_PLACES} onChange={(items) => apply({ ...at, items })} />
      <Field label="Invoker spells: centred, px above the bottom edge">
        <input
          className={`${inputCls} w-32`}
          type="number"
          min={0}
          value={at.invoker_bottom}
          onChange={(e) => apply({ ...at, invoker_bottom: num(e.target.value) })}
        />
      </Field>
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
        Changes apply to the HUD right away. The buy list sits over the shop while it is open; the bottom corners are left
        free for the minimap and the shop button. Raise the Invoker offset if it covers your ability bar.
      </p>
    </div>
  );
}

function GameMode({ hud }: { hud: HudState | null }) {
  const manual = hud?.mode_source === "manual";
  const choices: { label: string; mode: "normal" | "turbo" | null }[] = [
    { label: "Auto", mode: null },
    { label: "Normal", mode: "normal" },
    { label: "Turbo", mode: "turbo" },
  ];
  return (
    <>
      <div className="flex gap-2">
        {choices.map((c) => {
          const on = c.mode === null ? !manual : manual && hud?.mode === c.mode;
          return (
            <button
              key={c.label}
              onClick={() => invoke("set_mode", { mode: c.mode })}
              aria-pressed={on}
              className={`rounded-md border px-3 py-1.5 text-sm ${
                on ? "border-amber/70 text-amber" : "border-line bg-raised text-ink hover:border-amber/60"
              }`}
            >
              {c.label}
            </button>
          );
        })}
      </div>
      <p className="text-xs text-dim">
        {hud?.mode_source === "gsi"
          ? `Auto: the game reports ${hud.mode}.`
          : hud?.mode_source === "manual"
            ? `Forced to ${hud.mode} until you pick Auto.`
            : "Auto: the game has not reported a mode, so the HUD assumes normal. Pick Turbo here if you queue Turbo."}
      </p>
    </>
  );
}

function Position({ hud }: { hud: HudState | null }) {
  const set = hud?.position_set ? hud.position : null;
  const choices: (number | null)[] = [null, 1, 2, 3, 4, 5];
  return (
    <>
      <div className="flex flex-wrap gap-2">
        {choices.map((p) => (
          <button
            key={p ?? "auto"}
            onClick={() => invoke("set_position", { position: p })}
            aria-pressed={set === p}
            className={`rounded-md border px-3 py-1.5 text-sm ${
              set === p ? "border-amber/70 text-amber" : "border-line bg-raised text-ink hover:border-amber/60"
            }`}
          >
            {p === null ? "Auto" : `${p} ${POSITIONS[p]}`}
          </button>
        ))}
      </div>
      <p className="text-xs text-dim">
        {set
          ? `Hero picks and items are for position ${set} (${POSITIONS[set]}). Set it to the role you queued for.`
          : "Auto: hero picks cover the positions your allies' heroes leave open; once you pick, items follow the position left for your hero. Choose a position when you queue for one role."}
      </p>
    </>
  );
}

const METHODS: { value: CaptureMethod; label: string }[] = [
  { value: "auto", label: "Auto (screenshot tool, portal if none works)" },
  { value: "tool", label: "Screenshot tool only (Spectacle or grim)" },
  { value: "portal", label: "ScreenCast portal (asks for permission)" },
];

function Capture({ info, refresh }: { info: SetupInfo; refresh: () => void }) {
  const [method, setMethod] = useState(info.capture_method);
  const [result, setResult] = useState("");
  const [busy, setBusy] = useState(false);
  const change = async (m: CaptureMethod) => {
    setMethod(m);
    await invoke("set_capture", { method: m });
    refresh();
  };
  const test = async () => {
    setBusy(true);
    setResult(
      method === "portal"
        ? "Approve the screen-share dialog, then switch to Dota. Capturing 5 seconds later…"
        : "Switch to Dota now. Capturing in 5 seconds…",
    );
    try {
      const t = await invoke<CaptureTest>("test_capture");
      setResult(`${t.backend}: ${t.width}x${t.height}, ${t.heroes}/10 heroes matched. ${t.note} Saved to ${t.saved}`);
    } catch (e) {
      setResult(`Capture failed: ${e}`);
    }
    setBusy(false);
    refresh();
  };
  return (
    <>
      {info.wayland && !info.mock_draft && (
        <Field label="Capture method">
          <select className={inputCls} value={method} onChange={(e) => change(e.target.value as CaptureMethod)}>
            {METHODS.map((m) => (
              <option key={m.value} value={m.value}>
                {m.label}
              </option>
            ))}
          </select>
        </Field>
      )}
      <dl className="grid grid-cols-[auto_1fr] gap-x-6 gap-y-1 font-mono text-xs">
        <dt className="text-dim">Last capture by</dt>
        <dd>{info.capture_backend}</dd>
        <dt className="text-dim">Last draft read</dt>
        <dd className="break-words">{info.capture_status || "no draft yet"}</dd>
      </dl>
      <Btn onClick={test} disabled={busy}>
        Test capture
      </Btn>
      {result && <p className="break-words text-xs text-amber">{result}</p>}
      <p className="text-xs text-dim">
        LowRank only reads the hero portraits on the top bar during hero selection and strategy time; in-game data comes from
        GSI. On KDE, Spectacle takes these screenshots without a screen-share dialog, so no permission prompt is expected. The
        ScreenCast portal asks once per app run. The test saves the frame so you can check it or calibrate the draft reader.
      </p>
    </>
  );
}

const MODELS = ["openai/gpt-oss-120b", "openai/gpt-oss-20b"];

function CoachSettings({ info, hud, refresh }: { info: SetupInfo; hud: HudState | null; refresh: () => Promise<SetupInfo> }) {
  const [enabled, setEnabled] = useState(info.ai.enabled);
  const [auto, setAuto] = useState(info.ai.auto);
  const [base, setBase] = useState(info.ai.base_url);
  const [model, setModel] = useState(info.ai.model);
  const [key, setKey] = useState("");
  const [note, setNote] = useState("");
  const [question, setQuestion] = useState("");
  const [answer, setAnswer] = useState("");
  const [asking, setAsking] = useState(false);

  // `apiKey` null keeps the saved key, "" clears it.
  const save = async (apiKey: string | null = key.trim() || null) => {
    await invoke("save_ai", { enabled, auto, baseUrl: base, model, apiKey });
    setKey("");
    await refresh();
  };
  const run = async (what: () => Promise<string>) => {
    try {
      setNote(await what());
    } catch (e) {
      setNote(`${e}`);
    }
  };
  const ask = async () => {
    setAsking(true);
    try {
      setAnswer(await invoke<string>("ask_coach", { question }));
    } catch (e) {
      setAnswer(`${e}`);
    }
    setAsking(false);
  };
  const keyHint =
    info.ai.key === "saved" ? "saved; leave blank to keep" : info.ai.key === "env" ? "using GROQ_API_KEY" : "none (fine for local servers)";
  return (
    <>
      <div className="flex flex-wrap gap-6">
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} className="accent-amber" />
          Coach on
        </label>
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} className="accent-amber" />
          Automatic tips (strategy time, then every 5 minutes)
        </label>
      </div>
      <div className="grid grid-cols-2 gap-3">
        <Field label="Endpoint (OpenAI-compatible /v1)">
          <input className={inputCls} value={base} onChange={(e) => setBase(e.target.value)} spellCheck={false} />
        </Field>
        <Field label="Model">
          <input className={inputCls} value={model} onChange={(e) => setModel(e.target.value)} list="coach-models" spellCheck={false} />
          <datalist id="coach-models">
            {MODELS.map((m) => (
              <option key={m} value={m} />
            ))}
          </datalist>
        </Field>
      </div>
      <Field label={`API key (${keyHint})`}>
        <input className={inputCls} type="password" value={key} onChange={(e) => setKey(e.target.value)} autoComplete="off" />
      </Field>
      <div className="flex flex-wrap gap-2">
        <Btn onClick={() => run(async () => (await save(), "Saved."))}>Save</Btn>
        <Btn onClick={() => run(async () => (await save(), await invoke<string>("test_ai")))}>Save and test</Btn>
        <Btn onClick={() => run(async () => (await save(""), "Key cleared."))} disabled={info.ai.key !== "saved"}>
          Clear key
        </Btn>
      </div>
      {(note || hud?.coach_status) && <p className="break-words text-xs text-amber">{note || hud?.coach_status}</p>}
      <div className="flex gap-2">
        <input
          className={`${inputCls} flex-1`}
          value={question}
          onChange={(e) => setQuestion(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && question.trim() && !asking && ask()}
          placeholder="Ask about this game, e.g. what to buy against their burst"
          aria-label="Question for the coach"
        />
        <Btn onClick={ask} disabled={!info.ai.enabled || asking || !question.trim()}>
          {asking ? "Asking…" : "Ask"}
        </Btn>
      </div>
      {answer && <p className="whitespace-pre-wrap rounded-md border border-line bg-page p-3 text-sm">{answer}</p>}
      <p className="text-xs text-dim">
        Sends hero names, items, gold, clock and patch to the endpoint above; never your account ID, Steam name, GSI token or
        screenshots. The coach only explains and ranks the HUD's own picks. Groq's free tier covers automatic tips. A local
        server (Ollama, LM Studio) needs no key; plain http is only allowed to localhost. Changing the endpoint clears the
        saved key. <kbd className="font-mono text-ink">Ctrl+Alt+C</kbd> or the tray asks for a tip on the HUD.
      </p>
    </>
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

function Btn({ onClick, children, disabled }: { onClick: () => unknown; children: ReactNode; disabled?: boolean }) {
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
        <span className="ml-auto self-center">
          <Btn onClick={() => invoke("quit")}>Quit LowRank</Btn>
        </span>
      </header>
      <p className="-mt-2 text-xs text-dim">
        {info.tray
          ? "Closing this window keeps LowRank and the HUD running in the system tray; quit from the tray or the button above."
          : "No system tray here, so closing this window quits LowRank and the HUD."}
      </p>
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

      <Section title="Game mode">
        <GameMode hud={hud} />
      </Section>

      <Section title="Your position">
        <Position hud={hud} />
      </Section>

      <Section title="HUD position and look">
        <Placement initial={info.hud} />
      </Section>

      <Section title="Overlay">
        <p className="text-dim">
          The HUD never takes clicks or keys; everything goes to the game. <kbd className="font-mono text-ink">Alt+H</kbd> shows
          or hides all three panels.
        </p>
        <div className="flex gap-2">
          <Btn onClick={() => invoke("toggle_hud")}>Show / hide HUD</Btn>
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
                  ? "This compositor has no overlay layer (layer-shell), so add a rule for the three LowRank HUD windows below."
                  : "X11: the HUD places itself. On KDE, add the KWin rule below so it stays above fullscreen Dota."}
            </p>
            <p className="text-dim">
              If the hotkeys do nothing while Dota has focus, bind these commands as desktop shortcuts instead (KDE: System
              Settings, Keyboard, Shortcuts, Add New, Command or Script):
            </p>
            <Code>{`${info.exe} --toggle hud    # Alt+H, show / hide the HUD
${info.exe} --coach         # Ctrl+Alt+C, coach tip on the HUD
${info.exe} --quit          # quit LowRank`}</Code>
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

      <Section title="Draft capture">
        <Capture info={info} refresh={refresh} />
      </Section>

      <Section title="AI coach (optional)">
        <CoachSettings info={info} hud={hud} refresh={refresh} />
      </Section>

      <Section title="Hero data">
        <dl className="grid grid-cols-[auto_1fr] gap-x-6 gap-y-1 font-mono text-xs">
          <dt className="text-dim">Patch</dt>
          <dd>{info.patch ?? "-"}</dd>
          <dt className="text-dim">Heroes / portraits</dt>
          <dd>
            {info.heroes} / {info.portraits}
          </dd>
          <dt className="text-dim">Matchup and synergy rows</dt>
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
