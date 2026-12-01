import { useEffect, useState, type ReactNode } from "react";
import {
  POSITIONS,
  fmtClock,
  fmtPct,
  useHud,
  useImages,
  useNow,
  type CoachTip,
  type CounterItem,
  type DraftHero,
  type DraftView,
  type HudState,
  type Pace,
  type Spell,
  type Suggestion,
  type TeamItems,
  type Timer,
} from "./api";

const LIVE_MS = 5000;
const SOON_SECS = 20;

type Images = ReturnType<typeof useImages>;

function Panel({ title, aside, children }: { title: ReactNode; aside?: ReactNode; children: ReactNode }) {
  return (
    <section className="rounded-md border border-line bg-surface px-3 py-2 shadow-sm shadow-black/40">
      <h2 className="mb-1.5 flex items-baseline gap-2 text-[11px] font-semibold uppercase tracking-[0.1em] text-faint">
        {title}
        {aside && <span className="ml-auto normal-case tracking-normal text-dim">{aside}</span>}
      </h2>
      {children}
    </section>
  );
}

/** A portrait or item icon; keeps its box when the file is missing so rows stay aligned. */
function Img({ src, className }: { src: string | undefined; className: string }) {
  const [broken, setBroken] = useState(false);
  if (!src || broken) return <span aria-hidden className={`${className} bg-raised`} />;
  return <img src={src} alt="" className={`${className} object-cover`} onError={() => setBroken(true)} />;
}

/** Position number; amber when it is the one you play. */
function Pos({ p, mine }: { p: number | null; mine?: boolean }) {
  if (!p) return null;
  return (
    <span
      title={POSITIONS[p]}
      className={`shrink-0 rounded px-1 font-mono text-[11px] font-semibold leading-4 ${
        mine ? "bg-amber text-zinc-950" : "border border-line text-dim"
      }`}
    >
      {p}
    </span>
  );
}

const SOURCE = { manual: "manual", gsi: "auto", default: "assumed" };

function Header({ hud, live }: { hud: HudState; live: boolean }) {
  const turbo = hud.mode === "turbo";
  return (
    <header className="flex items-center gap-2 rounded-md border border-line bg-surface px-2.5 py-1.5 shadow-sm shadow-black/40">
      <span
        className={`rounded px-1.5 py-0.5 font-mono text-xs font-semibold tracking-wider ${
          turbo ? "bg-amber text-zinc-950" : "border border-line bg-raised text-ink"
        }`}
      >
        {turbo ? "TURBO" : "NORMAL"}
      </span>
      <span className="text-[11px] text-faint">{SOURCE[hud.mode_source]}</span>
      {hud.position && (
        <span className="flex items-center gap-1 whitespace-nowrap text-[11px] text-faint">
          pos <Pos p={hud.position} mine />
        </span>
      )}
      <span className="ml-auto font-mono text-sm tabular-nums">{fmtClock(hud.clock)}</span>
      <span className={`font-mono text-[11px] font-semibold ${live ? "text-radiant" : "text-faint"}`}>{live ? "LIVE" : "NO GSI"}</span>
    </header>
  );
}

function TimerRow({ t }: { t: Timer }) {
  const soon = t.secs <= SOON_SECS;
  return (
    <li className="grid grid-cols-[1fr_auto] items-baseline gap-2 py-px">
      <span className="flex min-w-0 items-baseline gap-2">
        <span className={`shrink-0 ${t.high ? "font-medium text-amber" : "text-ink"}`}>{t.label}</span>
        {t.note && <span className="truncate text-[11px] text-faint">{t.note}</span>}
      </span>
      <span className={`w-11 text-right font-mono tabular-nums ${soon ? "text-amber" : "text-dim"}`}>
        {t.secs === 0 ? "now" : fmtClock(t.secs)}
      </span>
    </li>
  );
}

function Strip({ strip, pace }: { strip: Timer[]; pace: Pace[] }) {
  return (
    <section className="space-y-0.5 rounded-md border border-line bg-surface px-3 py-1.5 font-mono text-xs shadow-sm shadow-black/40">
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

function Counters({ items, img }: { items: CounterItem[]; img: Images }) {
  return (
    <ul className="space-y-1">
      {items.map((c) => (
        <li key={c.name} className="flex items-center gap-2">
          <Img src={img?.("items", c.name)} className="h-[22px] w-[30px] shrink-0 rounded-sm" />
          <span className="shrink-0">{c.dname}</span>
          <span className="truncate text-xs text-faint">vs {c.vs.join(", ")}</span>
        </li>
      ))}
    </ul>
  );
}

function TeamItemsPanel({ team }: { team: TeamItems[] }) {
  return (
    <Panel title="Team items">
      <ul className="space-y-1">
        {team.map((t) => (
          <li key={t.dname} className="leading-snug">
            <span className="flex items-center gap-1.5">
              <span className="text-radiant">{t.dname}</span>
              <Pos p={t.pos} />
            </span>
            <span className="text-xs text-dim">{t.items.join(" · ")}</span>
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
            <span className="font-mono text-[10px] text-faint">{s.keys}</span>
            <span className={`ml-auto font-mono text-xs tabular-nums ${s.secs ? "text-dim" : "text-radiant"}`}>
              {s.secs ? s.secs : "ready"}
            </span>
          </li>
        ))}
      </ul>
    </Panel>
  );
}

function Team({ label, heroes, color }: { label: string; heroes: DraftHero[]; color: string }) {
  return (
    <p className="flex min-w-0 items-center gap-1.5 text-xs">
      <span className={`${color} w-12 shrink-0 font-medium`}>{label}</span>
      {heroes.length === 0 && <span className="text-faint">none read yet</span>}
      <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 text-dim">
        {heroes.map((h) => (
          <span key={h.name} className="flex items-center gap-1">
            {h.dname}
            <Pos p={h.pos} />
          </span>
        ))}
      </span>
    </p>
  );
}

/** Why a pick scores well, in a few words: the enemies it beats or loses to, the ally it pairs with. */
function Reasons({ p }: { p: Suggestion }) {
  const beats = p.vs.filter(([, e]) => e > 0).slice(0, 2);
  const weak = p.vs.filter(([, e]) => e < 0).slice(-1);
  const parts: ReactNode[] = [];
  if (beats.length) parts.push(<span key="b"><span className="text-radiant">beats</span> {beats.map(([n]) => n).join(", ")}</span>);
  if (weak.length) parts.push(<span key="w"><span className="text-dire">weak vs</span> {weak[0][0]}</span>);
  if (p.with.length) parts.push(<span key="s"><span className="text-radiant">with</span> {p.with[0][0]}</span>);
  if (p.comfort >= 0.02) parts.push(<span key="c">your hero</span>);
  if (!parts.length) parts.push(<span key="m">{p.meta >= 0.01 ? "strong in your bracket" : "solid all-round"}</span>);
  return (
    <p className="line-clamp-2 text-xs leading-snug text-dim">
      {parts.map((part, i) => (
        <span key={i}>
          {i > 0 && <span className="text-faint"> · </span>}
          {part}
        </span>
      ))}
    </p>
  );
}

function Pick({ p, rank, img }: { p: Suggestion; rank: number; img: Images }) {
  return (
    <li className="flex items-center gap-2 py-1">
      <span className="w-2.5 shrink-0 text-right font-mono text-[11px] text-faint">{rank}</span>
      <Img src={img?.("portraits", p.name)} className="h-[27px] w-12 shrink-0 rounded-sm" />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <span className="truncate text-sm font-semibold">{p.dname}</span>
          <Pos p={p.pos} />
          <span className={`ml-auto font-mono text-sm font-semibold tabular-nums ${p.score >= 0 ? "text-radiant" : "text-dire"}`}>
            {fmtPct(p.score)}
          </span>
        </div>
        <Reasons p={p} />
      </div>
    </li>
  );
}

function openLabel(open: number[]) {
  if (open.length === 0 || open.length === 5) return "any position";
  return open.map((p) => POSITIONS[p]).join(" / ");
}

function Draft({ d, img }: { d: DraftView; img: Images }) {
  const title =
    d.view === "lane" ? "Lane matchups" : <span className="normal-case tracking-normal text-ink">Pick for {openLabel(d.open)}</span>;
  return (
    <Panel title={title} aside={d.view === "lane" ? undefined : d.view === "blind" ? "win % · enemies hidden" : "win %"}>
      {d.picks.length > 0 && (
        <ol className="-mx-1 mb-1.5 divide-y divide-line/60">
          {d.picks.map((p, i) => (
            <Pick key={p.name} p={p} rank={i + 1} img={img} />
          ))}
        </ol>
      )}
      {d.lane.length > 0 && (
        <ul className="mb-1.5 space-y-1.5">
          {d.lane.map((l) => (
            <li key={l.name} className="flex gap-2">
              <Img src={img?.("portraits", l.name)} className="mt-0.5 h-[22px] w-10 shrink-0 rounded-sm" />
              <div className="min-w-0 flex-1">
                <div className="flex items-baseline gap-2">
                  <span className="font-medium text-dire">{l.dname}</span>
                  {l.edge !== null && (
                    <span className={`ml-auto font-mono text-xs ${l.edge >= 0 ? "text-radiant" : "text-dire"}`}>
                      {fmtPct(l.edge)} for you
                    </span>
                  )}
                </div>
                {l.tips.map((t) => (
                  <p key={t} className="text-xs leading-snug text-dim">
                    {t}
                  </p>
                ))}
              </div>
            </li>
          ))}
        </ul>
      )}
      <div className="space-y-0.5 border-t border-line/60 pt-1.5">
        <Team label="Allies" heroes={d.allies} color="text-radiant" />
        {d.view !== "blind" && <Team label="Enemies" heroes={d.enemies} color="text-dire" />}
      </div>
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

function BuyNext({ hud, img }: { hud: HudState; img: Images }) {
  return (
    <Panel title="Buy next" aside={hud.stage}>
      {hud.clock <= 0 && <p className="mb-1 text-xs font-medium text-amber">Buy before the horn</p>}
      <ul className="space-y-1">
        {hud.items.slice(0, 6).map((i) => (
          <li key={i.name} className="flex items-center gap-2">
            <Img src={img?.("items", i.name)} className="h-[22px] w-[30px] shrink-0 rounded-sm" />
            <span className="min-w-0 flex-1 truncate">{i.dname}</span>
            <span className="font-mono text-xs tabular-nums text-faint">{i.cost}</span>
            <span className={`w-12 text-right font-mono text-xs font-semibold ${i.eta === 0 ? "text-radiant" : "text-dim"}`}>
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
  const img = useImages();
  const now = useNow();
  if (!hud) return null;
  const live = hud.updated_ms > 0 && now - hud.updated_ms < LIVE_MS;
  return (
    <main className="flex w-[300px] flex-col gap-1.5 p-1.5 text-[13px]">
      <Header hud={hud} live={live} />
      {hud.draft ? (
        <Draft d={hud.draft} img={img} />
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
        <p className="rounded-md border border-line bg-surface px-2.5 py-1 text-xs text-dim shadow-sm shadow-black/40">{hud.status}</p>
      )}
    </main>
  );
}

/** Right side, over the shop: what to buy, counter items, teammates' items, coach tip. */
export function ItemsHud() {
  const hud = usePanelHud();
  const img = useImages();
  if (!hud) return null;
  // Counter and team items only make sense once you have a hero.
  const picking = hud.draft !== null && hud.draft.view !== "lane";
  const counters = picking ? [] : hud.counter_items.slice(0, hud.timers.length > 0 ? 3 : 5);
  const team = picking ? [] : hud.team_items;
  const coach = hud.coach !== null || hud.coach_thinking;
  if (hud.items.length === 0 && counters.length === 0 && team.length === 0 && !coach) return null;
  return (
    <main className="flex w-[300px] flex-col gap-1.5 p-1.5 text-[13px]">
      {hud.hero && (
        <p className="flex items-center gap-2 rounded-md border border-line bg-surface px-3 py-1 font-mono text-xs text-dim shadow-sm shadow-black/40">
          <span className="font-sans text-[13px] font-medium text-ink">{hud.hero}</span>
          <Pos p={hud.position} mine />
          <span className="ml-auto tabular-nums text-amber">{hud.gold}g</span>
          {hud.gpm > 0 && <span className="tabular-nums">{hud.gpm} gpm</span>}
        </p>
      )}
      {hud.items.length > 0 && <BuyNext hud={hud} img={img} />}
      {counters.length > 0 && (
        <Panel title="Counter items">
          <Counters items={counters} img={img} />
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

/** Full screen over Dota's hero picker: each hero's rating on the top edge of its portrait, grey when it plays none of the open positions. */
export function GridHud() {
  const hud = usePanelHud();
  const tiles = hud?.draft?.grid ?? [];
  return (
    <main className="relative h-screen w-screen">
      {tiles.map(({ rect: [x, y, w], score, fits }) => (
        <span
          key={`${x} ${y}`}
          style={{ left: `calc(50vw + ${(x + w / 2) * 100}vh)`, top: `${y * 100}vh` }}
          className={`absolute -translate-x-1/2 -translate-y-1/2 rounded-sm border border-line bg-surface px-[3px] font-mono text-[11px] font-semibold leading-4 tabular-nums ${
            !fits ? "text-faint" : score >= 0 ? "text-radiant" : "text-dire"
          }`}
        >
          {score >= 0 ? "+" : "−"}
          {Math.abs(score * 100).toFixed(1)}
        </span>
      ))}
    </main>
  );
}
