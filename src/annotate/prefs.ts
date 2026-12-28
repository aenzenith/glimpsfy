// What the annotation tools remember between captures: the last ink, width, size and choice of
// every tool, the crop ratio, the magnifier's factor and pixel mode, whether the redaction notice was dismissed, and whether smart
// redaction (D28) blurs or pixelates. It lives in the
// settings file as the top-level `annotate` section. settings.rs keeps a section it does not know
// and writes it back unchanged, so this needs no field on the Rust side; if Settings ever gains a
// typed `annotate` section, it must keep these names.

import { MAGNIFY_FACTORS, type Ink, type MagnifyFactor } from "../lib/annotate";
import { on } from "../lib/api/core";
import { settings_get, settings_set } from "../lib/api/settings";
import { SETTINGS_CHANGED } from "../lib/events";
import type { Settings } from "../lib/settings";
import type { AnnotationEngine } from "./engine";
import { CROP_RATIOS, HIGHLIGHTER_INKS, INKS, type CropRatio } from "./style";

export type ToolId = "arrow" | "line" | "rect" | "ellipse" | "pen" | "highlighter" | "text" | "step" | "magnify" | "blur" | "pixelate" | "spotlight" | "crop";

export const TOOL_IDS: readonly ToolId[] = ["arrow", "line", "rect", "ellipse", "pen", "highlighter", "text", "step", "magnify", "blur", "pixelate", "spotlight", "crop"];

/** One tool's choices. `width`, `size` and `level` are indexes into the strip's three choices;
 * `factor` and `smooth` are the magnifier's (2×, Sharp by default). */
export type ToolOptions = { ink: Ink; width: number; size: number; background: boolean; level: number; ratio: CropRatio; factor: MagnifyFactor; smooth: boolean };

/** How smart redaction hides what it found; the strength is the chosen tool's level. */
export type SensitiveMethod = "blur" | "pixelate";

export type AnnotatePrefs = { tools: Record<ToolId, ToolOptions>; redactionNoticeSeen: boolean; sensitiveMethod: SensitiveMethod };

function defaults(tool: ToolId): ToolOptions {
  return { ink: tool === "highlighter" ? "yellow" : "red", width: 1, size: 1, background: true, level: 1, ratio: "free", factor: 2, smooth: false };
}

export function defaultPrefs(): AnnotatePrefs {
  return {
    tools: Object.fromEntries(TOOL_IDS.map((t) => [t, defaults(t)])) as Record<ToolId, ToolOptions>,
    redactionNoticeSeen: false,
    sensitiveMethod: "blur",
  };
}

const index = (value: unknown, fallback: number) => (Number.isInteger(value) && (value as number) >= 0 && (value as number) <= 2 ? (value as number) : fallback);

/** Reads the section leniently: a value that no longer fits takes its default alone. */
export function readPrefs(raw: unknown): AnnotatePrefs {
  const prefs = defaultPrefs();
  if (typeof raw !== "object" || raw === null) return prefs;
  const r = raw as { tools?: Record<string, Partial<Record<keyof ToolOptions, unknown>>>; redactionNoticeSeen?: unknown; sensitiveMethod?: unknown };
  prefs.redactionNoticeSeen = r.redactionNoticeSeen === true;
  if (r.sensitiveMethod === "blur" || r.sensitiveMethod === "pixelate") prefs.sensitiveMethod = r.sensitiveMethod;
  for (const tool of TOOL_IDS) {
    const saved = r.tools?.[tool];
    if (!saved || typeof saved !== "object") continue;
    const d = prefs.tools[tool];
    const inks: readonly string[] = tool === "highlighter" ? HIGHLIGHTER_INKS : INKS;
    prefs.tools[tool] = {
      ink: typeof saved.ink === "string" && inks.includes(saved.ink) ? (saved.ink as Ink) : d.ink,
      width: index(saved.width, d.width),
      size: index(saved.size, d.size),
      background: typeof saved.background === "boolean" ? saved.background : d.background,
      level: index(saved.level, d.level),
      ratio: typeof saved.ratio === "string" && (CROP_RATIOS as readonly string[]).includes(saved.ratio) ? (saved.ratio as CropRatio) : d.ratio,
      factor: (MAGNIFY_FACTORS as readonly unknown[]).includes(saved.factor) ? (saved.factor as MagnifyFactor) : d.factor,
      smooth: typeof saved.smooth === "boolean" ? saved.smooth : d.smooth,
    };
  }
  return prefs;
}

/** Some choices: only the ones the user changed. */
type Changes = { tools: Partial<Record<ToolId, Partial<ToolOptions>>> } & Partial<Omit<AnnotatePrefs, "tools">>;

function changesBetween(before: AnnotatePrefs, after: AnnotatePrefs): Changes {
  const differing = <T extends object>(a: T, b: T) => Object.fromEntries(Object.entries(b).filter(([key, value]) => value !== a[key as keyof T])) as Partial<T>;
  const { tools, ...rest } = after;
  const { tools: toolsBefore, ...restBefore } = before;
  const changes: Changes = { ...differing(restBefore, rest), tools: {} };
  for (const tool of TOOL_IDS) changes.tools[tool] = differing(toolsBefore[tool], tools[tool]);
  return changes;
}

/** `under` with the choices of `over` on top. */
function layered<T extends AnnotatePrefs | Changes>(under: T, over: Changes): T {
  const tools = { ...under.tools };
  for (const tool of TOOL_IDS) tools[tool] = { ...tools[tool], ...over.tools[tool] } as ToolOptions;
  return { ...under, ...over, tools };
}

/** The choices as this page shows them. */
let shown = defaultPrefs();
/** The choices made on this page that wait to be saved, and the ones being written. */
let waiting: Changes | null = null;
let writing: Changes | null = null;
let written: Promise<void> = Promise.resolve();
let timer = 0;

const sectionOf = (settings: Settings) => readPrefs((settings as Settings & { annotate?: unknown }).annotate);

/**
 * Gives `engine` the remembered choices and keeps them the same on every display and in the
 * editor: a choice made here is saved, and one made on another page arrives with
 * `settings://changed`. Returns what ends the listening.
 */
export async function sharePrefs(engine: Pick<AnnotationEngine, "prefs" | "onPrefs" | "rev">): Promise<() => void> {
  const take = (settings: Settings): void => {
    shown = sectionOf(settings);
    // A choice made here that the file does not hold yet is the latest one, so it stays.
    for (const own of [writing, waiting]) if (own) shown = layered(shown, own);
    engine.prefs = shown;
    engine.rev.value += 1;
  };
  engine.onPrefs = savePrefs;
  const stop = await on<Settings>(SETTINGS_CHANGED, take);
  try {
    take(await settings_get());
  } catch {
    // The defaults stay until the settings can be read.
  }
  return stop;
}

/** Saves the choices half a second after the last change. */
function savePrefs(prefs: AnnotatePrefs): void {
  waiting = layered(waiting ?? { tools: {} }, changesBetween(shown, prefs));
  shown = prefs;
  clearTimeout(timer);
  timer = window.setTimeout(() => void flushPrefs(), 500);
}

/** Writes only the choices made here over a fresh copy of the settings, so a choice made on another
 * page in the meantime is kept. */
export function flushPrefs(): Promise<void> {
  clearTimeout(timer);
  written = written.then(async () => {
    writing = waiting;
    waiting = null;
    if (!writing) return;
    try {
      const settings = await settings_get();
      await settings_set({ ...settings, annotate: layered(sectionOf(settings), writing) } as Settings);
    } catch (error) {
      console.warn("[glimpsfy] the annotation choices were not saved", error);
    }
    writing = null;
  });
  return written;
}
