import { useEffect, type ReactNode } from "react";
import {
  fmtClock,
  fmtEdge,
  useHud,
  useNow,
  type CoachTip,
  type CounterItem,
  type DraftView,
  type HudState,
  type Pace,
  type Spell,
  type TeamItems,
  type Timer,
} from "./api";

const LIVE_MS = 5000;
const SOON_SECS = 20;

function Panel({ title, aside, children }: { title: string; aside?: ReactNode; children: ReactNode }) {
  return (
    <section className="rounded-md border border-line bg-surface px-3 py-2 shadow-sm shadow-black/40">
      <h2 className="mb-1 flex items-baseline gap-2 text-[10px] font-semibold uppercase tracking-[0.12em] text-faint">
        {title}
        {aside && <span className="ml-auto normal-case tracking-normal text-dim">{aside}</span>}
      </h2>
      {children}
    </section>
  );
}

const SOURCE = { manual: "manual", gsi: "auto", default: "assumed" };

function Header({ hud, live }: { hud: HudState; live: boolean }) {
  const turbo = hud.mode === "turbo";
  return (
    <header className="flex items-center gap-2 rounded-md border border-line bg-surface px-2.5 py-1.5 shadow-sm shadow-black/40">
      <span
        className={`rounded px-1.5 py-0.5 font-mono text-[11px] font-semibold tracking-wider ${
          turbo ? "bg-amber text-zinc-950" : "border border-line bg-raised text-ink"
        }`}
      >
        {turbo ? "TURBO" : "NORMAL"}
      </span>
      <span className="text-[10px] text-faint">{SOURCE[hud.mode_source]}</span>
      <span className="ml-auto font-mono text-sm tabular-nums">{fmtClock(hud.clock)}</span>
      <span className={`font-mono text-[10px] font-semibold ${live ? "text-radiant" : "text-faint"}`}>{live ? "LIVE" : "NO GSI"}</span>
    </header>
  );
}

function TimerRow({ t }: { t: Timer }) {
  const soon = t.secs <= SOON_SECS;
  return (
    <li className="grid grid-cols-[1fr_auto] items-baseline gap-2 py-px">
      <span className="flex min-w-0 items-baseline gap-2">
        <span className={`shrink-0 ${t.high ? "font-medium text-amber" : "text-ink"}`}>{t.label}</span>
        {t.note && <span className="truncate text-[10px] text-faint">{t.note}</span>}
      </span>
      <span className={`w-10 text-right font-mono tabular-nums ${soon ? "text-amber" : "text-dim"}`}>
        {t.secs === 0 ? "now" : fmtClock(t.secs)}
      </span>
    </li>
  );
}

function Strip({ strip, pace }: { strip: Timer[]; pace: Pace[] }) {
  return (
    <section className="space-y-0.5 rounded-md border border-line bg-surface px-3 py-1.5 font-mono text-[11px] shadow-sm shadow-black/40">
      <p className="flex flex-wrap gap-x-3">
        {strip.map((t) => (
          <span key={t.label} className={t.secs <= 5 ? "text-amber" : "text-dim"}>
            <span className="font-sans text-faint">{t.label}</span> {fmtClock(t.secs)}
          </span>
        ))}
      </p>
      {pace.length > 0 && (
        <p className="flex flex-wrap gap-x-3">
          {pace.map((p) => (
            <span key={p.label} className="text-dim">
              <span className="font-sans text-faint">{p.label}</span> {p.value}{" "}
              <span className={p.pct >= 50 ? "text-radiant" : "text-dire"}>{p.pct === 0 ? "<10" : p.pct}%</span>
            </span>
          ))}
        </p>
      )}
    </section>
  );
}

function Counters({ items }: { items: CounterItem[] }) {
  return (
    <ul className="space-y-0.5">
      {items.map((c) => (
        <li key={c.name} className="flex items-baseline gap-2">
          <span className="shrink-0">{c.dname}</span>
          <span className="truncate text-[10px] text-faint">{c.vs.join(", ")}</span>
        </li>
      ))}
    </ul>
  );
}

function TeamItemsPanel({ team }: { team: TeamItems[] }) {
  return (
    <Panel title="Team items">
      <ul className="space-y-0.5">
        {team.map((t) => (
          <li key={t.dname} className="leading-snug">
            <span className="text-radiant">{t.dname}</span>{" "}
            <span className="text-[10px] text-dim">{t.items.join(", ")}</span>
          </li>
        ))}
      </ul>
    </Panel>
  );
}

function InvokerSpells({ spells }: { spells: Spell[] }) {
  return (
    <Panel title="Invoker spells" aside="amber = invoked">
      <ul className="grid grid-cols-2 gap-x-4 gap-y-px">
        {spells.map((s) => (
          <li key={s.name} className="flex items-baseline gap-1.5">
            <span className={`truncate ${s.invoked ? "text-amber" : "text-ink"}`}>{s.name}</span>
            <span className="font-mono text-[9px] text-faint">{s.keys}</span>
            <span className={`ml-auto font-mono text-[11px] tabular-nums ${s.secs ? "text-dim" : "text-radiant"}`}>
              {s.secs ? s.secs : "ready"}
            </span>
          </li>
        ))}
      </ul>
    </Panel>
  );
}

function Team({ label, names, color }: { label: string; names: string[]; color: string }) {
  return (
    <p className="truncate text-[11px]">
      <span className={`${color} font-medium`}>{label}</span>{" "}
      <span className="text-dim">{names.length ? names.join(", ") : "none read yet"}</span>
    </p>
  );
}

const DRAFT_TITLES = { counter: "Counterpicks", blind: "Blind pick: synergy + turbo meta", lane: "Lane matchups" };

function Draft({ d }: { d: DraftView }) {
  return (
    <Panel title={DRAFT_TITLES[d.view]}>
      <Team label="Allies" names={d.allies} color="text-radiant" />
      {d.view !== "blind" && <Team label="Enemies" names={d.enemies} color="text-dire" />}
      {d.picks.length > 0 && (
        <ol className="mt-1.5 space-y-0.5">
          {d.picks.map((p, i) => (
            <li key={p.name} className="flex items-baseline gap-2">
              <span className="w-3 font-mono text-[10px] text-faint">{i + 1}</span>
              <span className="font-medium">{p.dname}</span>
              <span className="truncate text-[10px] text-faint">{p.tags.join(" · ")}</span>
              <span className={`ml-auto font-mono text-[11px] tabular-nums ${p.score >= 0 ? "text-radiant" : "text-dire"}`}>
                {fmtEdge(p.score)}
              </span>
            </li>
          ))}
        </ol>
      )}
      {d.lane.length > 0 && (
        <ul className="mt-1.5 space-y-1">
          {d.lane.map((l) => (
            <li key={l.dname}>
              <div className="flex items-baseline gap-2">
                <span className="font-medium text-dire">{l.dname}</span>
                {l.edge !== null && (
                  <span className={`ml-auto font-mono text-[11px] ${l.edge >= 0 ? "text-radiant" : "text-dire"}`}>
                    {fmtEdge(l.edge)}% for you
                  </span>
                )}
              </div>
              {l.tips.map((t) => (
                <p key={t} className="text-[10px] leading-snug text-dim">
                  {t}
                </p>
              ))}
            </li>
          ))}
        </ul>
      )}
    </Panel>
  );
}

function Game({ hud }: { hud: HudState }) {
  return (
    <>
      {hud.strip.length > 0 && <Strip strip={hud.strip} pace={hud.pace} />}
      <Panel title="Timers">
        <ul>
          {hud.timers.slice(0, 5).map((t) => (
            <TimerRow key={t.label} t={t} />
          ))}
        </ul>
      </Panel>
    </>
  );
}

function BuyNext({ hud }: { hud: HudState }) {
  return (
    <Panel title="Buy next" aside={hud.stage}>
      {hud.clock <= 0 && <p className="mb-1 text-[11px] font-medium text-amber">Buy before the horn</p>}
      <ul className="space-y-0.5">
        {hud.items.slice(0, 6).map((i) => (
          <li key={i.name} className="grid grid-cols-[1fr_auto_3rem] items-baseline gap-2">
            <span className="truncate">{i.dname}</span>
            <span className="font-mono text-[11px] tabular-nums text-faint">{i.cost}</span>
            <span className={`text-right font-mono text-[11px] font-semibold ${i.eta === 0 ? "text-radiant" : "text-dim"}`}>
              {i.eta === 0 ? "BUY" : i.eta === null ? "" : `~${fmtClock(i.eta)}`}
            </span>
          </li>
        ))}
      </ul>
    </Panel>
  );
}

function Coach({ tip, thinking }: { tip: CoachTip | null; thinking: boolean }) {
  return (
    <Panel title="Coach" aside={thinking ? <span className="motion-safe:animate-pulse">thinking…</span> : undefined}>
      {tip && (
        <div className="space-y-0.5 leading-snug">
          <p className="line-clamp-2">{tip.summary}</p>
          {tip.items.length > 0 && (
            <p className="truncate text-dim">
              <span className="text-faint">Next</span> {tip.items.join(" · ")}
            </p>
          )}
          {tip.watch && (
            <p className="truncate text-dim">
              <span className="text-faint">Watch</span> {tip.watch}
            </p>
          )}
        </div>
      )}
    </Panel>
  );
}

/** The HUD state with the opacity from the LowRank window applied to this panel. */
function usePanelHud(): HudState | null {
  const hud = useHud();
  const opacity = hud?.opacity;
  useEffect(() => {
    if (opacity !== undefined) document.documentElement.style.setProperty("--hud-alpha", String(opacity));
  }, [opacity]);
  return hud;
}

/** Left column: mode, clock, timers, draft and lane tips. */
export function MainHud() {
  const hud = usePanelHud();
  const now = useNow();
  if (!hud) return null;
  const live = hud.updated_ms > 0 && now - hud.updated_ms < LIVE_MS;
  return (
    <main className="flex w-[300px] flex-col gap-1.5 p-1.5 text-xs">
      <Header hud={hud} live={live} />
      {hud.draft ? (
        <Draft d={hud.draft} />
      ) : hud.timers.length > 0 ? (
        <Game hud={hud} />
      ) : (
        <Panel title="Waiting">
          <p className="text-dim">
            {hud.updated_ms === 0 ? "No game state yet. Install the GSI config from the LowRank window." : "Out of match."}
          </p>
        </Panel>
      )}
      {hud.status && (
        <p className="rounded-md border border-line bg-surface px-2.5 py-1 text-[11px] text-dim shadow-sm shadow-black/40">
          {hud.status}
        </p>
      )}
    </main>
  );
}

/** Right side, over the shop: what to buy, counter items, teammates' items, coach tip. */
export function ItemsHud() {
  const hud = usePanelHud();
  if (!hud) return null;
  // Counter and team items only make sense once you have a hero.
  const picking = hud.draft !== null && hud.draft.view !== "lane";
  const counters = picking ? [] : hud.counter_items.slice(0, hud.timers.length > 0 ? 3 : 5);
  const team = picking ? [] : hud.team_items;
  const coach = hud.coach !== null || hud.coach_thinking;
  if (hud.items.length === 0 && counters.length === 0 && team.length === 0 && !coach) return null;
  return (
    <main className="flex w-[300px] flex-col gap-1.5 p-1.5 text-xs">
      {hud.hero && (
        <p className="flex gap-2 rounded-md border border-line bg-surface px-3 py-1 font-mono text-[11px] text-dim shadow-sm shadow-black/40">
          <span className="font-sans font-medium text-ink">{hud.hero}</span>
          <span className="ml-auto tabular-nums text-amber">{hud.gold}g</span>
          {hud.gpm > 0 && <span className="tabular-nums">{hud.gpm} gpm</span>}
        </p>
      )}
      {hud.items.length > 0 && <BuyNext hud={hud} />}
      {counters.length > 0 && (
        <Panel title="Counter items">
          <Counters items={counters} />
        </Panel>
      )}
      {team.length > 0 && <TeamItemsPanel team={team} />}
      {coach && <Coach tip={hud.coach} thinking={hud.coach_thinking} />}
    </main>
  );
}

/** Bottom centre, just above the ability bar. Its window is anchored to the bottom, so the grid sits low. */
export function InvokerHud() {
  const hud = usePanelHud();
  if (!hud || hud.invoker.length === 0) return null;
  return (
    <main className="flex h-screen w-[320px] flex-col justify-end p-1.5 text-xs">
      <InvokerSpells spells={hud.invoker} />
    </main>
  );
}
