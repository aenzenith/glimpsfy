// Voice notes in the overlay and the editor: V held down listens, and its release writes what was
// said as a numbered note where the pointer was when V went down (`AnnotationEngine.addNote`).
//
// This owns what the page knows of a note: its place, its placeholder and its turn. The microphone
// and the reading are the core's (`src-tauri/src/voice_note.rs`), which also ends a press whose
// release never reaches the page. Notes are written in the order they were spoken, and one that
// comes back during a drag or while a text is typed waits for the end of it.

import { computed, onScopeDispose, ref, shallowRef, watch } from "vue";

import { ApiError, on } from "../lib/api/core";
import { settings_get } from "../lib/api/settings";
import {
  onVoiceLevel,
  onVoiceState,
  voice_cancel,
  voice_download_model,
  voice_start,
  voice_stop,
  type Held,
  type VoiceStart,
  type VoiceState,
} from "../lib/api/voice";
import type { Point } from "../lib/annotate";
import { SETTINGS_CHANGED } from "../lib/events";
import { t } from "../lib/i18n";
import { keyLetter } from "../lib/key-letter";
import type { Settings } from "../lib/settings";
import type { AnnotationEngine } from "./engine";

/** A shorter press is a slip of the finger and leaves nothing behind. */
const SHORTEST_MS = 300;
/** How long an output waits for the notes that are still read. The first one waits for the model,
 * so only a core that never answers takes this long; Esc ends the wait sooner. */
const SETTLE_MS = 60_000;
/** How long the pill says that nothing was understood. */
const UNCLEAR_MS = 3000;
export const BARS = 11;

/** What stands in the way of the first note. */
export type VoiceCard = Exclude<VoiceStart, { kind: "listening" }>;
export type VoicePill = "listening" | "preparing" | "reading" | "unclear";
/** A note's placeholder: its place in image pixels and the number it will get. */
export type VoiceMark = { id: number; at: Point; number: number; listening: boolean };

type Press = {
  id: number;
  at: Point;
  held: Held;
  code: string | null;
  since: number;
  /** The core's answer, or `null` when the call failed. */
  answer: Promise<VoiceStart | null>;
};
type Pending = { id: number; at: Point; phase: "preparing" | "reading" | "ready"; text: string };

export type VoiceHost = {
  engine: AnnotationEngine;
  /** Whether a note may enter the drawing now; the engine's own gestures and texts are looked at
   * here. It is read in a watcher, so it may read refs. */
  ready?: () => boolean;
  /** Leaves what keeps a note out (the editor's crop mode), since an output waits for the notes. */
  makeReady?: () => void;
  /** Tells the user something in the page's own message. */
  say: (text: string) => void;
};

// Ids differ between two loads of a page, so a late answer to the last one is not taken for ours.
let lastId = Date.now();

export function useVoiceNotes({ engine, ready = () => true, makeReady, say }: VoiceHost) {
  /** Settings › Recording › Voice notes with V. */
  const enabled = ref(false);
  const pressed = shallowRef<Press | null>(null);
  /** The press lasted long enough to mean it, and the microphone listens. */
  const listening = ref(false);
  const pending = shallowRef<readonly Pending[]>([]);
  const unclear = ref(false);
  const card = shallowRef<VoiceCard | null>(null);
  /** The last levels, newest last, from 0 to 1. */
  const levels = shallowRef<readonly number[]>(Array(BARS).fill(0));
  let unclearTimer = 0;
  let shownTimer = 0;
  /** Outputs that wait for the notes. */
  let waiters: (() => void)[] = [];
  /** Goes on with every note that will not be written after all, so a waiting output knows. */
  let lost = 0;

  const pill = computed<VoicePill | null>(() => {
    if (listening.value) return "listening";
    const reading = pending.value.find((n) => n.phase !== "ready");
    if (reading) return reading.phase === "preparing" ? "preparing" : "reading";
    return unclear.value ? "unclear" : null;
  });

  const marks = computed<VoiceMark[]>(() => {
    void engine.rev.value;
    const first = engine.nextStep();
    const list = pending.value.map((n, i) => ({ id: n.id, at: n.at, number: first + i, listening: false }));
    const p = pressed.value;
    if (p && listening.value) list.push({ id: p.id, at: p.at, number: first + list.length, listening: true });
    return list;
  });

  const heldBy = computed<Held | null>(() => pressed.value?.held ?? null);

  const quiet = (what: string) => (error: unknown) => console.warn(`[glimpsfy] ${what}`, error);
  const took = (p: Press) => performance.now() - p.since;

  function setUnclear(on: boolean): void {
    clearTimeout(unclearTimer);
    unclear.value = on;
    if (on) unclearTimer = window.setTimeout(() => (unclear.value = false), UNCLEAR_MS);
  }

  /** The press is over on this side; the core is told by the caller. */
  function letUp(): void {
    clearTimeout(shownTimer);
    pressed.value = null;
    listening.value = false;
  }

  // ----------------------------------------------------------------------------- the press

  /** V (or the button) went down with the pointer at `at` in image pixels. */
  function press(at: Point, held: Held, code: string | null = null): void {
    if (!enabled.value || pressed.value) return;
    card.value = null;
    setUnclear(false);
    const id = (lastId += 1);
    const answer = voice_start(id, held).catch((error) => {
      quiet("voice_start")(error);
      return null;
    });
    const p: Press = { id, at, held, code, since: performance.now(), answer };
    pressed.value = p;
    levels.value = Array(BARS).fill(0);
    // Nothing shows before the press is long enough to mean it.
    const long = new Promise<void>((resolve) => (shownTimer = window.setTimeout(resolve, SHORTEST_MS)));
    void Promise.all([answer, long]).then(([a]) => {
      if (pressed.value !== p) return;
      if (a?.kind === "listening") listening.value = true;
      else {
        letUp();
        missing(a);
      }
    });
  }

  function missing(answer: VoiceStart | null): void {
    if (!answer) say(t("voice.failed"));
    else if (answer.kind !== "listening") card.value = answer;
  }

  /** V or the button came up, or the page lost the keyboard: the microphone closes, and what was
   * said is read. */
  async function release(held: Held | null = null): Promise<void> {
    const p = pressed.value;
    if (!p || (held && p.held !== held)) return;
    const short = took(p) < SHORTEST_MS;
    letUp();
    if (short) return slip(p);
    // The note keeps its place while the core answers.
    pending.value = [...pending.value, { id: p.id, at: p.at, phase: "reading", text: "" }];
    const answer = await p.answer;
    if (answer?.kind !== "listening") {
      if (!pending.value.some((n) => n.id === p.id)) return;
      drop(p.id);
      return missing(answer);
    }
    // Taken back while the core was still answering: the cancel came before the press it meant.
    if (!pending.value.some((n) => n.id === p.id)) return void (await voice_cancel(p.id).catch(quiet("voice_cancel")));
    try {
      await voice_stop(p.id);
    } catch (error) {
      quiet("voice_stop")(error);
      if (!pending.value.some((n) => n.id === p.id)) return;
      drop(p.id);
      say(t("voice.failed"));
    }
  }

  /** A press too short to be a note. On V it is a typing slip and says nothing; a click on the
   * button expects an answer, so it learns that the button is held down. */
  async function slip(p: Press): Promise<void> {
    const answer = await p.answer;
    if (answer?.kind === "listening") await voice_cancel(p.id).catch(quiet("voice_cancel"));
    if (p.held !== "pointer" || pressed.value) return;
    if (answer?.kind === "listening") say(t("voice.hold"));
    else missing(answer);
  }

  // -------------------------------------------------------------------------- the reading

  function drop(id: number): void {
    pending.value = pending.value.filter((n) => n.id !== id);
    flush();
  }

  function take(state: VoiceState): void {
    const p = pressed.value;
    if (p?.id === state.id) {
      // The core ended the press: the key came up unseen, the minute is over or the screen locked.
      const short = took(p) < SHORTEST_MS;
      letUp();
      if (short && state.phase !== "failed") {
        void voice_cancel(p.id).catch(quiet("voice_cancel"));
        return;
      }
      pending.value = [...pending.value, { id: p.id, at: p.at, phase: "reading", text: "" }];
    }
    const note = pending.value.find((n) => n.id === state.id);
    if (!note) return;
    const become = (change: Partial<Pending>) => {
      pending.value = pending.value.map((n) => (n === note ? { ...n, ...change } : n));
    };
    switch (state.phase) {
      case "preparing":
      case "reading":
        return become({ phase: state.phase });
      case "written":
        // The model is warm now, so the notes behind this one only wait for their turn.
        pending.value = pending.value.map((n) => (n.phase === "preparing" ? { ...n, phase: "reading" } : n));
        pending.value = pending.value.map((n) => (n.id === note.id ? { ...n, phase: "ready", text: state.text ?? "" } : n));
        return flush();
      case "unclear":
        lost += 1;
        setUnclear(true);
        return drop(state.id);
      case "failed":
        lost += 1;
        drop(state.id);
        if (state.error !== "cancelled") say(t("voice.failed"));
    }
  }

  /** Writes the notes that are read, oldest first, up to one that is still being read. */
  function flush(): void {
    while (pending.value[0]?.phase === "ready" && ready() && !engine.busy() && engine.editingId === null) {
      const [note, ...rest] = pending.value;
      pending.value = rest;
      engine.addNote(note.at, note.text);
    }
    if (!pending.value.some((n) => n.phase !== "ready")) {
      const woken = waiters;
      waiters = [];
      woken.forEach((wake) => wake());
    }
  }
  watch([() => engine.rev.value, ready], () => {
    if (pending.value.length) flush();
  });

  // ------------------------------------------------------------------------- ways to end it

  /** Whether an output has anything to wait for. */
  const active = () => pressed.value !== null || pending.value.length > 0;

  /** Before an output: a press that is still held ends, and the output waits until the notes have
   * landed in the drawing. Answers whether all of them did; otherwise the output stops, because an
   * image without a note its user spoke would leave unnoticed. */
  async function settled(): Promise<boolean> {
    if (!active()) return true;
    const before = lost;
    void release();
    engine.finishText();
    if (pending.value.some((n) => n.phase !== "ready")) {
      await new Promise<void>((resolve) => {
        const limit = window.setTimeout(resolve, SETTLE_MS);
        waiters.push(() => {
          clearTimeout(limit);
          resolve();
        });
      });
    }
    if (pending.value.some((n) => n.phase !== "ready")) {
      reset();
      say(t("voice.failed"));
      return false;
    }
    // A drag still held down would keep the note waiting; it ends where it is.
    if (pending.value.length && engine.busy()) engine.pointerUp();
    engine.finishText();
    if (pending.value.length && !ready()) makeReady?.();
    flush();
    return lost === before && !pending.value.length;
  }

  /** Cancels a press once the core has answered it; a cancel that came first would miss it. */
  function takeBack(p: Press): void {
    void p.answer.then((a) => (a?.kind === "listening" ? voice_cancel(p.id) : undefined)).catch(quiet("voice_cancel"));
  }

  /** Forgets every note that is not written, and the card: the selection, the capture or the
   * image they belong to is gone. */
  function reset(): void {
    const p = pressed.value;
    const any = active();
    if (any) lost += 1;
    card.value = null;
    setUnclear(false);
    letUp();
    pending.value = [];
    flush();
    if (!any) return;
    void voice_cancel().catch(quiet("voice_cancel"));
    if (p) takeBack(p);
  }

  /** Esc: closes the card, else takes back the press, else the notes that are read. Answers
   * whether there was anything to take back. */
  function cancel(): boolean {
    if (card.value) {
      card.value = null;
      return true;
    }
    const p = pressed.value;
    if (p) {
      letUp();
      takeBack(p);
      return true;
    }
    if (!pending.value.length) return false;
    reset();
    return true;
  }

  // ------------------------------------------------------------------------------ the keys

  /** V and Esc; the page asks this before its own keys. `at` answers where the pointer is in
   * image pixels, or `null` where no note can go. Returns whether the key was used. */
  function keyDown(e: KeyboardEvent, at: () => Point | null): boolean {
    if (e.key === "Escape") {
      if (!cancel()) return false;
      e.preventDefault();
      return true;
    }
    if (!enabled.value || keyLetter(e) !== "v" || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return false;
    // A held key repeats; only its first press counts, also after the core ended the note.
    const p = e.repeat || e.isComposing ? null : at();
    if (p) {
      // A second press while one is held means that its key-up was lost.
      void release();
      press(p, "key", e.code);
    } else if (!e.repeat) return false;
    e.preventDefault();
    return true;
  }

  function keyUp(e: KeyboardEvent): void {
    const p = pressed.value;
    // The layout or a modifier may have changed meanwhile, so the key is known by its place.
    if (p?.held === "key" && (e.code === p.code || keyLetter(e) === "v")) void release("key");
  }

  const onBlur = () => void release();
  const onHidden = () => document.hidden && void release();
  const onUp = () => void release("pointer");
  window.addEventListener("blur", onBlur);
  document.addEventListener("visibilitychange", onHidden);
  // The button is let go anywhere, and the press belongs to whichever page saw it.
  window.addEventListener("mouseup", onUp, true);
  window.addEventListener("pointercancel", onUp, true);

  // ----------------------------------------------------------------------------- the model

  /** The card's Download: it goes on in the background, and the card says so until it is closed. */
  function download(): void {
    const c = card.value;
    if (c?.kind !== "noModel") return;
    card.value = { ...c, downloading: true };
    voice_download_model()
      .catch((error) => {
        // The core tells a failure with a toast of its own.
        if (!(error instanceof ApiError && error.code === "cancelled")) quiet("voice_download_model")(error);
      })
      .finally(() => {
        if (card.value?.kind === "noModel") card.value = null;
      });
  }

  // -------------------------------------------------------------------------------- wiring

  const stops: (() => void)[] = [];
  let gone = false;
  const keep = (listener: Promise<() => void>) =>
    void listener.then((stop) => (gone ? stop() : stops.push(stop))).catch(quiet("voice notes"));
  function follow(settings: Settings): void {
    enabled.value = settings.recording?.voiceNotes === true;
    if (!enabled.value) reset();
  }
  keep(onVoiceState(take));
  keep(
    onVoiceLevel(({ id, level }) => {
      if (pressed.value?.id === id) levels.value = [...levels.value.slice(1), Math.min(1, Math.max(0, level))];
    }),
  );
  keep(on<Settings>(SETTINGS_CHANGED, follow));
  void settings_get().then(follow).catch(quiet("settings_get"));

  onScopeDispose(() => {
    gone = true;
    window.removeEventListener("blur", onBlur);
    document.removeEventListener("visibilitychange", onHidden);
    window.removeEventListener("mouseup", onUp, true);
    window.removeEventListener("pointercancel", onUp, true);
    stops.forEach((stop) => stop());
    reset();
  });

  return { enabled, pill, heldBy, levels, marks, card, active, press, settled, reset, cancel, keyDown, keyUp, download };
}

export type VoiceNotes = ReturnType<typeof useVoiceNotes>;
