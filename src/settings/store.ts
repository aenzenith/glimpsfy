// The settings window's state: the saved settings, every change saved at once, and what a save
// could not do as asked. Every control changes `settings` in place and calls `update`. Saves run
// one after another, so a slow one cannot overwrite a later one, and each sends its own change
// on top of the settings the save before it returned (`saved`), not the state on screen: the core
// may save something else than it was sent (a request URL it refused keeps the old one, a query it
// moved adds parameters), and a later save that sent the screen's state would undo that or have
// its own change dropped with the refused address. `saved` is a copy of its own, never the
// screen's object, which changes run on in place. A change therefore runs twice, on the screen
// at once and on `saved` when its turn comes, and must give the same result both times: an id or
// a value it adds is chosen before it runs, not inside it, and it finds what it changes by its id
// or name, never by its place on screen, since a failed save before it may have put the list back.
// A change that throws on `saved` is dropped like a save the core refused. Another window's save
// arrives as `settings://changed` and replaces the state, except while a save of this window is
// still on its way.

import { ref } from "vue";

import { on } from "../lib/api/core";
import {
  settings_get,
  settings_set,
  type QueryNote,
  type SettingsSaved,
  type ShortcutCleared,
  type ShortcutProblem,
} from "../lib/api/settings";
import { SETTINGS_CHANGED, SHORTCUT_FAILED } from "../lib/events";
import type { Settings } from "../lib/settings";
import { describeError } from "./text";

/** A message over the section: what went wrong and, when there is one, the way out. */
export type Banner = { tone: "danger" | "warn"; text: string; action?: { label: string; run: () => void } };

export const settings = ref<Settings | null>(null);
export const loadError = ref<string | null>(null);
export const banner = ref<Banner | null>(null);
/** Shortcuts the system refused, by action. */
export const shortcutProblems = ref<Record<string, ShortcutProblem>>({});
/** Actions whose keys went to another action that held them, by action. */
export const clearedShortcuts = ref<Record<string, ShortcutCleared>>({});
/** What the last save that met a query in the custom host's request URL did with it. Any page's
 * save sends that URL, so the note is kept here for the custom host's page. */
export const queryNote = ref<QueryNote | null>(null);

let pending = 0;
let chain: Promise<unknown> = Promise.resolve();
/** The settings as the file holds them: what the last save returned, or the last read. */
let saved: Settings | null = null;

/** Takes settings the file holds as the base of the next save, and shows a copy of them. */
function rebase(file: Settings): void {
  saved = copy(file);
  settings.value = copy(file);
}
let started = false;

const copy = (value: Settings): Settings => JSON.parse(JSON.stringify(value)) as Settings;

function note(saved: SettingsSaved): void {
  shortcutProblems.value = Object.fromEntries(saved.shortcutProblems.map((p) => [p.action, p]));
  const cleared = { ...clearedShortcuts.value };
  for (const c of saved.clearedShortcuts) cleared[c.action] = c;
  clearedShortcuts.value = cleared;
  if (saved.queryNote) queryNote.value = saved.queryNote;
}

export async function start(): Promise<void> {
  if (started) return;
  started = true;
  try {
    rebase(await settings_get());
  } catch (error) {
    loadError.value = describeError(error);
  }
  void on<Settings>(SETTINGS_CHANGED, (next) => {
    if (pending === 0) rebase(next);
  });
  void on<ShortcutProblem>(SHORTCUT_FAILED, (problem) => {
    shortcutProblems.value = { ...shortcutProblems.value, [problem.action]: problem };
  });
}

/** Reads the settings again, after the first read failed. */
export async function reload(): Promise<void> {
  try {
    rebase(await settings_get());
    loadError.value = null;
  } catch (error) {
    loadError.value = describeError(error);
  }
}

/** Changes the settings in place and saves them. `failed` words the banner for an error this
 * change can cause (such as a refused login item); others get the general sentence. */
export function update(change: (s: Settings) => void, failed?: (error: unknown) => Banner): Promise<SettingsSaved | null> {
  const current = settings.value;
  const file = saved;
  if (!current || !file) return Promise.resolve(null);
  change(current);
  pending += 1;
  let last: SettingsSaved | null = null;
  const run = chain.then(async () => {
    try {
      const next = copy(saved ?? file);
      change(next);
      const result = await settings_set(next);
      last = result;
      saved = copy(result.settings);
      note(result);
      if (banner.value?.tone === "danger") banner.value = null;
      return result;
    } catch (error) {
      banner.value = failed ? failed(error) : { tone: "danger", text: describeError(error) };
      // The file is the truth: show what it holds now, and build the next save on it. Without a
      // read, the settings the last save returned are the newest the page knows of.
      try {
        saved = copy(await settings_get());
      } catch {
        // `saved` stays as it was.
      }
      last = { settings: saved ?? file, shortcutProblems: [], clearedShortcuts: [], queryNote: null };
      return null;
    } finally {
      pending -= 1;
      if (pending === 0 && last) rebase(last.settings);
    }
  });
  chain = run.catch(() => undefined);
  return run;
}

/** Forgets that an action lost its keys, once the user acts on the row again. */
export function forgetCleared(action: string): void {
  if (!(action in clearedShortcuts.value)) return;
  const next = { ...clearedShortcuts.value };
  delete next[action];
  clearedShortcuts.value = next;
}
