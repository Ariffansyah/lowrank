import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";

export type Mode = "normal" | "turbo";

export interface Timer {
  label: string;
  secs: number;
  note: string;
  high: boolean;
}

export interface Suggestion {
  name: string;
  dname: string;
  score: number;
  tags: string[];
}

export interface LaneTip {
  dname: string;
  edge: number | null;
  tips: string[];
}

export interface CounterItem {
  name: string;
  dname: string;
  vs: string[];
}

export interface ItemPick {
  name: string;
  dname: string;
  cost: number;
  eta: number | null;
}

export interface Pace {
  label: string;
  value: string;
  pct: number;
}

export interface TeamItems {
  dname: string;
  items: string[];
}

export interface Spell {
  name: string;
  keys: string;
  secs: number;
  invoked: boolean;
}

export interface CoachTip {
  summary: string;
  items: string[];
  watch: string;
}

export interface DraftView {
  view: "counter" | "blind" | "lane";
  allies: string[];
  enemies: string[];
  picks: Suggestion[];
  lane: LaneTip[];
}

export interface HudState {
  updated_ms: number;
  mode: Mode;
  mode_source: "manual" | "gsi" | "default";
  game_state: string;
  clock: number;
  hero: string | null;
  gold: number;
  gpm: number;
  timers: Timer[];
  strip: Timer[];
  pace: Pace[];
  draft: DraftView | null;
  counter_items: CounterItem[];
  team_items: TeamItems[];
  invoker: Spell[];
  stage: string;
  items: ItemPick[];
  status: string;
  opacity: number;
  coach: CoachTip | null;
  coach_status: string;
  coach_thinking: boolean;
}

export interface PanelSpot {
  right: boolean;
  x: number;
  y: number;
}

export interface HudPlacement extends PanelSpot {
  opacity: number;
  items: PanelSpot;
  invoker_bottom: number;
}

export type CaptureMethod = "auto" | "tool" | "portal";

export interface CaptureTest {
  backend: string;
  width: number;
  height: number;
  heroes: number;
  saved: string;
  note: string;
}

export interface AiInfo {
  enabled: boolean;
  auto: boolean;
  base_url: string;
  model: string;
  key: "saved" | "env" | "";
}

export interface SetupInfo {
  os: string;
  wayland: boolean;
  gsi_dir: string | null;
  cfg_installed: boolean;
  cfg: string;
  bind: string;
  port: number;
  account_id: number | null;
  heroes: number;
  matchups: number;
  portraits: number;
  patch: string | null;
  synced_at: number | null;
  sync_status: string;
  gsi_error: string;
  config_dir: string;
  mock_draft: string | null;
  tables_patch: string;
  timer_notes: string[];
  hud_layer: boolean;
  tray: boolean;
  exe: string;
  hud: HudPlacement;
  capture_method: CaptureMethod;
  capture_backend: string;
  capture_status: string;
  ai: AiInfo;
}

export function useHud(): HudState | null {
  const [hud, setHud] = useState<HudState | null>(null);
  useEffect(() => {
    invoke<HudState>("get_hud").then(setHud);
    const unlisten = listen<HudState>("hud", (e) => setHud(e.payload));
    return () => {
      unlisten.then((f) => f());
    };
  }, []);
  return hud;
}

export function useNow(intervalMs = 1000): number {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(t);
  }, [intervalMs]);
  return now;
}

export const fmtClock = (s: number) => {
  const a = Math.abs(s);
  return `${s < 0 ? "-" : ""}${Math.floor(a / 60)}:${String(a % 60).padStart(2, "0")}`;
};

export const fmtEdge = (e: number) => `${e >= 0 ? "+" : ""}${(e * 100).toFixed(1)}`;
