<script setup lang="ts">
// The retake review (its own window): an older capture beside the same window captured again, with
// the old drawings carried onto the new image and a list that says where each one went. The core
// finds and captures the window (src-tauri/src/commands/retake.rs), this page reads the words of
// both images, `annotate/anchor.ts` moves the drawings, and the user accepts, moves or removes
// them. Nothing is written before that, and no output leaves while a redaction has no place.
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef } from "vue";

import GIcon from "../components/GIcon.vue";
import ProgressRing from "../components/ProgressRing.vue";
import SegmentedControl from "../components/SegmentedControl.vue";
import { carriedDocument, carry, covers, cutToExport, locked, standing, type Carried, type Reading, type Word } from "../annotate/anchor";
import { renderExport, type ImageSource } from "../annotate/compose";
import { textSize } from "../annotate/draw";
import { boundsOf, inflate, moved, rectFrom } from "../annotate/geometry";
import { formatWhen } from "../history/model";
import { isRedaction } from "../annotate/redact";
import { contrastInk, cssOf, ink } from "../annotate/style";
import { parseDocument, serializeDocument, writeBeautify, type AnnotationDocument, type AnnotationObject, type Point, type Rect } from "../lib/annotate";
import { ApiError, onWindow } from "../lib/api/core";
import { ocr_recognize_pixels } from "../lib/api/ocr";
import { editor_close, editor_set_document, output_save_rendered } from "../lib/api/render";
import {
  RETAKE_OPENED,
  retake_accept,
  retake_capture,
  retake_close,
  retake_frame,
  retake_image,
  retake_pending,
  retake_windows,
  type RetakeArea,
  type RetakeShot,
  type RetakeSubject,
  type RetakeWindow,
} from "../lib/api/retake";
import { language, t, tp, type Key } from "../lib/i18n";
import { commandHeld } from "../lib/keys";
import { keyLetter } from "../lib/key-letter";
import { modelsMissing } from "../ocr/models";
import { cropped, decode, raw } from "./pixels";
import RetakeView, { type Mark } from "./RetakeView.vue";

type Step =
  /** The old image is read, a window is captured or the words are matched. */
  | "working"
  /** Its drawings are part of its pixels, so the new image is taken without any. */
  | "plain"
  | "windows"
  | "missing"
  /** The user selects the area on the captured window. */
  | "area"
  | "different"
  | "review"
  | "failed";

const subject = shallowRef<RetakeSubject | null>(null);
const step = ref<Step>("working");
/** The old image cut to what it exported, and its drawings on it. */
const old = shallowRef<{ source: ImageSource; document: AnnotationDocument } | null>(null);
const windows = shallowRef<RetakeWindow[]>([]);
const every = ref(false);
const chosen = ref<number | null>(null);
const shot = shallowRef<{ facts: RetakeShot; source: ImageSource } | null>(null);
const area = shallowRef<RetakeArea | null>(null);
const fresh = shallowRef<ImageSource | null>(null);
const rows = shallowRef<Carried[]>([]);
const removed = ref<ReadonlySet<string>>(new Set());
const selected = ref<string | null>(null);
const layout = ref<"both" | "new">("both");
const busy = ref(false);
const failure = ref("");
const message = ref<string | null>(null);
const listEl = ref<HTMLElement | null>(null);

/** Changes with every subject and every capture, so a late answer is dropped. */
let run = 0;
let messageTimer = 0;
const stops: (() => void)[] = [];

const appName = computed(() => subject.value?.appName ?? t("retake.window"));
const title = computed(() => (subject.value ? t("retake.titled", { name: subject.value.name }) : t("retake.title")));
const layouts = computed(() => [
  { value: "both" as const, label: t("retake.layout.both") },
  { value: "new" as const, label: t("retake.layout.new") },
]);
const oldLine = computed(() => {
  const s = subject.value;
  if (!s) return "";
  const when = formatWhen(s.createdAtMs, Date.now(), language.value, { today: t("history.today"), yesterday: t("history.yesterday") });
  return [when, s.windowTitle ?? s.appName].filter(Boolean).join(" · ");
});

function say(text: string): void {
  message.value = text;
  clearTimeout(messageTimer);
  messageTimer = window.setTimeout(() => (message.value = null), 4000);
}

function reason(error: unknown): string {
  const code = error instanceof ApiError ? error.code : "internal";
  const known: Key[] = ["error.permission_denied", "error.not_implemented", "error.io"];
  const key = `error.${code}` as Key;
  return tp(known.includes(key) ? key : "error.other");
}

function fail(error: unknown): void {
  console.warn("[glimpsfy] retake", error);
  failure.value = error instanceof ApiError && error.code === "not_found" ? t("retake.gone") : reason(error);
  step.value = "failed";
}

// ------------------------------------------------------------------------------ the old image

async function open(next: RetakeSubject): Promise<void> {
  if (subject.value?.token === next.token) return;
  const mine = ++run;
  subject.value = next;
  step.value = "working";
  old.value = shot.value = area.value = fresh.value = null;
  windows.value = [];
  every.value = false;
  reset();
  try {
    const buffer = await retake_image(next.token);
    const source = next.encoding === "rgba" ? raw(buffer, next) : await decode(buffer, next.colorSpace);
    if (mine !== run) return;
    const { width, height } = source.pixels;
    let doc: AnnotationDocument | null = null;
    if (next.document) {
      const parsed = parseDocument(JSON.parse(next.document));
      if (parsed.image.width !== width || parsed.image.height !== height) throw new Error("the drawings do not fit the image");
      doc = parsed;
    }
    const cut = cutToExport(doc ?? { version: { major: 1, minor: 3 }, image: { width, height }, scale: next.scale, objects: [], beautify: null });
    if (!cut) throw new Error("the image has no exported area");
    old.value = { source: cropped(source, cut.area), document: cut.document };
    if (cut.document.objects.length === 0) step.value = "plain";
    else await find(false);
  } catch (error) {
    if (mine === run) fail(error);
  }
}

function reset(): void {
  rows.value = [];
  removed.value = new Set();
  selected.value = null;
  placing.value = null;
  // An area dragged on one capture means nothing on the next, which may be smaller.
  dragFrom = null;
  drag.value = null;
}

// ------------------------------------------------------------------------- finding the window

/** Lists the app's windows, or with `all` every window; one match alone is captured at once. */
async function find(all: boolean): Promise<void> {
  const s = subject.value;
  if (!s) return;
  const mine = ++run;
  step.value = "working";
  every.value = all;
  try {
    const list = await retake_windows(s.token, all);
    if (mine !== run) return;
    windows.value = list;
    chosen.value = list[0]?.id ?? null;
    if (list.length === 0) step.value = "missing";
    else if (list.length === 1 && !all) await capture(list[0].id);
    else step.value = "windows";
  } catch (error) {
    if (mine === run) fail(error);
  }
}

async function capture(id: number | null): Promise<void> {
  const s = subject.value;
  if (!s || id === null) return;
  const mine = ++run;
  step.value = "working";
  reset();
  try {
    const facts = await retake_capture(s.token, id);
    const source = raw(await retake_frame(s.token), facts);
    if (mine !== run) return;
    shot.value = { facts, source };
    chosen.value = id;
    // A window picked by hand is another one, where the old place means nothing.
    const place = every.value ? null : (facts.area ?? sameSize(source, facts.scale));
    if (place) await read(place);
    else {
      area.value = null;
      step.value = "area";
    }
  } catch (error) {
    if (mine !== run) return;
    if (error instanceof ApiError && error.code === "not_found") step.value = "missing";
    else fail(error);
  }
}

/** An old image as large as the window showed all of it, so nothing has to be selected. */
function sameSize(source: ImageSource, scale: number): RetakeArea | null {
  const before = old.value;
  if (!before) return null;
  const { width, height } = source.pixels;
  const near = (a: number, b: number) => Math.abs(a / before.document.scale - b / scale) <= 2;
  const all = near(before.source.pixels.width, width) && near(before.source.pixels.height, height);
  return all ? { x: 0, y: 0, width, height } : null;
}

// -------------------------------------------------------------------------- selecting the area

let dragFrom: Point | null = null;
const drag = shallowRef<Rect | null>(null);

function areaDown(p: Point): void {
  dragFrom = p;
  drag.value = null;
}
function areaMove(p: Point): void {
  const source = shot.value?.source;
  if (!dragFrom || !source) return;
  const inside = (q: Point) => ({ x: Math.max(0, Math.min(source.pixels.width, q.x)), y: Math.max(0, Math.min(source.pixels.height, q.y)) });
  drag.value = rectFrom(inside(dragFrom), inside(p));
}
function areaUp(): void {
  dragFrom = null;
}
const areaReady = computed(() => !!drag.value && drag.value.width >= 8 && drag.value.height >= 8);

function useArea(whole: boolean): void {
  const source = shot.value?.source;
  if (!source) return;
  const { width, height } = source.pixels;
  const r = drag.value;
  if (whole || !r) return void read({ x: 0, y: 0, width, height });
  const x = Math.floor(r.x);
  const y = Math.floor(r.y);
  void read({ x, y, width: Math.min(width, Math.ceil(r.x + r.width)) - x, height: Math.min(height, Math.ceil(r.y + r.height)) - y });
}

// ----------------------------------------------------------------------- carrying the drawings

async function words(source: ImageSource): Promise<Word[]> {
  const { width, height, data } = source.pixels;
  const result = await ocr_recognize_pixels({ width, height, colorSpace: source.colorSpace, data });
  return result.lines.flatMap((line) => line.words);
}

async function read(place: RetakeArea): Promise<void> {
  const mine = ++run;
  const before = old.value;
  const taken = shot.value;
  if (!before || !taken) return;
  step.value = "working";
  area.value = place;
  try {
    const source = cropped(taken.source, place);
    fresh.value = source;
    if (before.document.objects.length === 0) return await openInEditor();
    // Both images are read now and without their drawings: the history's own text was read from
    // the image with the drawings in it.
    let read: [Word[], Word[]];
    try {
      read = await Promise.all([words(before.source), words(source)]);
    } catch (error) {
      // A missing model or language is a `not_found` too, and it is not the image that is gone.
      const noModels = await modelsMissing(error);
      if (mine !== run) return;
      console.warn("[glimpsfy] retake", error);
      failure.value = noModels ? t("ocr.modelsMissing") : t("error.other");
      step.value = "failed";
      return;
    }
    if (mine !== run) return;
    const [was, is] = read;
    const reading = (image: ImageSource, list: Word[], scale: number): Reading => ({ words: list, width: image.pixels.width, height: image.pixels.height, scale });
    rows.value = carry(before.document, reading(before.source, was, before.document.scale), reading(source, is, taken.facts.scale), textSize);
    if (placedCount.value * 2 < rows.value.length) step.value = "different";
    else await review();
  } catch (error) {
    if (mine === run) fail(error);
  }
}

/** Opens the review with the first drawing that waits for a decision in view. */
async function review(): Promise<void> {
  step.value = "review";
  const waiting = rows.value.find((r) => r.redaction && r.outcome.state === "lost") ?? rows.value.find((r) => r.outcome.state === "lost");
  selected.value = waiting?.id ?? null;
  await nextTick();
  if (waiting) listEl.value?.querySelector(`[data-row="${CSS.escape(waiting.id)}"]`)?.scrollIntoView({ block: "center" });
}

const placedCount = computed(() => rows.value.filter((r) => r.outcome.state === "placed").length);
const kept = computed(() => rows.value.filter((r) => !removed.value.has(r.id)));
const settled = computed(() => kept.value.filter((r) => r.outcome.state !== "lost").length);
const summary = computed(() =>
  settled.value === rows.value.length ? t("retake.count.all") : t("retake.count.some", { n: rows.value.length, m: settled.value }),
);
const status = computed(() => {
  if (message.value) return message.value;
  if (placing.value) return t(isRedaction(placing.value.objects[0]) ? "retake.placingArea" : "retake.placing");
  return t(blocked.value ? "retake.locked" : "retake.keepsOld");
});
/** A drawing that still follows the pointer has no place either: what leaves is what was dropped. */
const blocked = computed(() => step.value !== "review" || placing.value !== null || locked(kept.value));

const newDocument = computed<AnnotationDocument | null>(() => {
  const before = old.value;
  const source = fresh.value;
  const facts = shot.value?.facts;
  if (!before || !source || !facts) return null;
  const { width, height } = source.pixels;
  const base = { ...before.document, image: { width, height }, scale: facts.scale };
  const objects = standing(before.document, kept.value);
  const ghost = placing.value?.objects ?? [];
  const held = new Set(ghost.map((o) => o.id));
  return { ...base, objects: [...objects.filter((o) => !held.has(o.id)), ...ghost] };
});

function around(objects: readonly AnnotationObject[]): Rect {
  const boxes = objects.map((o) => (o.kind === "arrow" || o.kind === "line" ? inflate(rectFrom(o.from, o.to), o.stroke.width) : boundsOf(o, textSize)));
  const x = Math.min(...boxes.map((b) => b.x));
  const y = Math.min(...boxes.map((b) => b.y));
  return { x, y, width: Math.max(...boxes.map((b) => b.x + b.width)) - x, height: Math.max(...boxes.map((b) => b.y + b.height)) - y };
}
const oldMarks = computed<Mark[]>(() => rows.value.filter((r) => r.id === selected.value).map((r) => ({ id: r.id, rect: around(r.old), tone: "on" })));
const newMarks = computed<Mark[]>(() =>
  kept.value.flatMap((r): Mark[] => {
    if (placing.value?.id === r.id) return [];
    // Where a redaction may belong stays marked until it is decided; it hides nothing yet.
    if (r.outcome.state === "lost") return r.redaction ? [{ id: r.id, rect: around(r.now), tone: "warn" }] : [];
    return r.id === selected.value ? [{ id: r.id, rect: around(r.now), tone: "on" }] : [];
  }),
);

// ---------------------------------------------------------------------------------- the rows

const iconOf = (o: AnnotationObject) => (o.kind === "magnify" ? "loupe" : o.kind);
const toolName = (o: AnnotationObject) => t(`tool.${o.kind}` as Key);
const numberOf = (row: Carried) => {
  const mark = row.old.find((o) => o.kind === "step");
  return mark?.kind === "step" ? { text: mark.number, style: { background: cssOf(mark.color), color: cssOf(ink(contrastInk(mark.color))) } } : null;
};
const warns = (row: Carried) => row.outcome.state === "lost" && !removed.value.has(row.id);

function heading(row: Carried): string {
  const o = row.outcome;
  if (warns(row) && o.state === "lost") {
    if (row.redaction) return t("retake.lost.redaction");
    if (o.why === "word" && row.label) return t("retake.lost.word", { text: row.label });
    return t("retake.lost.other", { tool: toolName(row.old[0]) });
  }
  // What a redaction hides is not written out beside it.
  return row.redaction || !row.label ? toolName(row.old[0]) : row.label;
}

function detail(row: Carried): string {
  if (removed.value.has(row.id)) return t("retake.row.removed");
  const o = row.outcome;
  if (o.state === "manual") return t("retake.row.manual");
  if (o.state === "lost") {
    if (row.redaction) return t("retake.lost.redactionText");
    return t(o.why === "word" ? "retake.lost.wordText" : o.why === "outside" ? "retake.lost.outsideText" : "retake.lost.otherText");
  }
  if (row.redaction) return t("retake.row.redaction");
  if (o.how === "between") return t("retake.row.between");
  if (o.how === "resized") return t("retake.row.resized");
  if (Math.hypot(o.dx, o.dy) < 6) return t("retake.row.stayed");
  if (Math.abs(o.dx) > Math.abs(o.dy)) return t(o.dx > 0 ? "retake.row.right" : "retake.row.left");
  return t(o.dy > 0 ? "retake.row.down" : "retake.row.up");
}

function select(id: string): void {
  if (placing.value && placing.value.id !== id) placing.value = null;
  selected.value = id;
}
function remove(row: Carried): void {
  placing.value = null;
  removed.value = new Set([...removed.value, row.id]);
}
function restore(row: Carried): void {
  removed.value = new Set([...removed.value].filter((id) => id !== row.id));
}

// --------------------------------------------------------------------------- placing by hand

/** The drawing that follows the pointer until a click drops it. */
const placing = shallowRef<{ id: string; objects: AnnotationObject[] } | null>(null);

function startPlacing(row: Carried): void {
  selected.value = row.id;
  pressed = null;
  placing.value = { id: row.id, objects: row.now };
}

/** The spot of a drawing that goes under the pointer: an arrow's tip, else its middle. */
function grip(objects: readonly AnnotationObject[]): Point {
  const [main] = objects;
  if (main.kind === "arrow" || main.kind === "line") return main.to;
  if (main.kind === "magnify") return main.source;
  const r = boundsOf(main, textSize);
  return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
}

/** Where the press on the new image began: a redaction can be drawn anew there, because what it
 * hides may have grown. */
let pressed: { at: Point; objects: AnnotationObject[]; drawn: "no" | "thin" | "yes" } | null = null;

/** The new image as `covers` measures it. */
function newSize(): { width: number; height: number; scale: number } | null {
  const source = fresh.value;
  const facts = shot.value?.facts;
  return source && facts ? { width: source.pixels.width, height: source.pixels.height, scale: facts.scale } : null;
}

function newMove(p: Point): void {
  const held = placing.value;
  if (!held) return;
  const [main] = held.objects;
  if (pressed) {
    if (!isRedaction(main)) return;
    const r = rectFrom(pressed.at, p);
    const size = newSize();
    if (pressed.drawn === "no" && Math.max(r.width, r.height) < 4 * (size?.scale ?? 1)) return;
    // A drag along a line of text encloses nothing, so it changes nothing.
    const usable = !!size && covers(r, size);
    pressed.drawn = usable ? "yes" : "thin";
    placing.value = { id: held.id, objects: usable ? [{ ...main, rect: r }] : pressed.objects };
    return;
  }
  const g = grip(held.objects);
  placing.value = { id: held.id, objects: held.objects.map((o) => moved(o, p.x - g.x, p.y - g.y)) };
}
function newDown(p: Point): void {
  if (placing.value) {
    newMove(p);
    pressed = { at: p, objects: placing.value.objects, drawn: "no" };
    return;
  }
  const hit = kept.value.find((r) => {
    const b = around(r.now);
    return p.x >= b.x && p.y >= b.y && p.x <= b.x + b.width && p.y <= b.y + b.height;
  });
  if (hit) selected.value = hit.id;
}
function newUp(): void {
  if (pressed && pressed.drawn !== "thin") drop();
  pressed = null;
}
/** The system took the pointer away, which decides nothing. */
function newCancel(): void {
  if (placing.value && pressed) placing.value = { id: placing.value.id, objects: pressed.objects };
  pressed = null;
}
/** Leaves the drawing where it is now; a redaction that would hide nothing there keeps waiting. */
function drop(): void {
  const held = placing.value;
  const size = newSize();
  if (!held || !size) return;
  const [main] = held.objects;
  if (isRedaction(main) && !covers(main.rect, size)) return;
  rows.value = rows.value.map((r) => (r.id === held.id ? { ...r, now: held.objects, outcome: { state: "manual" } } : r));
  placing.value = null;
}

// --------------------------------------------------------------------------------- the result

/** The accepted document, or `null` when the new image has nothing on it. It throws while a
 * redaction waits, whatever the buttons say. */
function accepted(): AnnotationDocument | null {
  const before = old.value;
  const source = fresh.value;
  const facts = shot.value?.facts;
  if (!before || !source || !facts) throw new Error("there is no new image");
  const doc = carriedDocument(before.document, kept.value, { width: source.pixels.width, height: source.pixels.height, scale: facts.scale });
  return doc.objects.length || doc.beautify ? doc : null;
}

/** Lets a retake go and closes the window, unless another capture was opened in it meanwhile. */
async function leave(token = subject.value?.token): Promise<void> {
  if (token) await retake_close(token).catch(() => {});
  if (subject.value?.token === token) await getCurrentWebviewWindow().close();
}

async function openInEditor(): Promise<void> {
  const s = subject.value;
  if (!s || !area.value || busy.value || (step.value === "review" && blocked.value)) return;
  busy.value = true;
  try {
    const doc = accepted();
    await retake_accept(s.token, area.value, doc ? JSON.stringify(serializeDocument(doc)) : null, true);
    await leave(s.token);
  } catch (error) {
    if (step.value === "review") say(reason(error));
    else fail(error);
  } finally {
    busy.value = false;
  }
}

async function save(): Promise<void> {
  const s = subject.value;
  const source = fresh.value;
  if (!s || !source || !area.value || busy.value || blocked.value) return;
  busy.value = true;
  let token: string | null = null;
  try {
    const doc = accepted();
    const json = doc ? JSON.stringify(serializeDocument(doc)) : null;
    const { width, height } = source.pixels;
    const image = renderExport(source, doc ?? { ...old.value!.document, image: { width, height }, objects: [] });
    if (!image) throw new Error("the new image is empty");
    token = (await retake_accept(s.token, area.value, json, false)).token;
    await editor_set_document(token, json);
    const beautify = doc?.beautify ? writeBeautify(doc.beautify) : null;
    await output_save_rendered({ source: { kind: "editor", token }, width: image.width, height: image.height, colorSpace: image.colorSpace, data: image.data, beautify });
    await editor_close(token).catch(() => {});
    await leave(s.token);
  } catch (error) {
    if (token) void editor_close(token).catch(() => {});
    say(reason(error));
  } finally {
    busy.value = false;
  }
}

// ------------------------------------------------------------------------------------ the page

/** The keyboard's way to place a drawing: the arrows move it by a point, with Shift by ten, and
 * Return leaves it there. */
function placeKey(event: KeyboardEvent): boolean {
  const held = placing.value;
  const size = newSize();
  if (!held || !size) return false;
  if (event.key === "Enter") {
    if ((event.target as HTMLElement).closest("button:not(.r-row-main):not([aria-pressed])")) return false;
    drop();
    return true;
  }
  const by = (event.shiftKey ? 10 : 1) * size.scale;
  const [dx, dy] = { ArrowLeft: [-by, 0], ArrowRight: [by, 0], ArrowUp: [0, -by], ArrowDown: [0, by] }[event.key] ?? [0, 0];
  if (!dx && !dy) return false;
  placing.value = { id: held.id, objects: held.objects.map((o) => moved(o, dx, dy)) };
  return true;
}

function key(event: KeyboardEvent): void {
  if (event.key === "Escape") {
    if (!placing.value) return;
    event.preventDefault();
    placing.value = null;
    return;
  }
  if (placing.value && !commandHeld(event) && !event.altKey && placeKey(event)) return event.preventDefault();
  if (step.value === "windows" && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
    event.preventDefault();
    const at = windows.value.findIndex((w) => w.id === chosen.value) + (event.key === "ArrowDown" ? 1 : -1);
    chosen.value = windows.value[Math.max(0, Math.min(windows.value.length - 1, at))]?.id ?? null;
    return;
  }
  const command = commandHeld(event) && !event.altKey && !event.shiftKey;
  if (command && keyLetter(event) === "s") {
    event.preventDefault();
    void save();
  } else if (command && keyLetter(event) === "o" && !blocked.value) {
    event.preventDefault();
    void openInEditor();
  } else if (event.key === "Enter" && step.value === "windows" && !(event.target as HTMLElement).closest("button")) {
    event.preventDefault();
    void capture(chosen.value);
  }
}

onMounted(async () => {
  window.addEventListener("keydown", key);
  stops.push(await onWindow<RetakeSubject>(RETAKE_OPENED, (next) => void open(next)));
  const pending = await retake_pending().catch(() => null);
  if (pending) void open(pending);
});
onUnmounted(() => {
  window.removeEventListener("keydown", key);
  clearTimeout(messageTimer);
  stops.forEach((stop) => stop());
});
</script>

<template>
  <div class="r-window">
    <header class="g-toolbar">
      <span class="g-window-title r-title">{{ title }}</span>
      <span class="g-spacer" />
      <SegmentedControl v-if="step === 'review'" v-model="layout" :options="layouts" :label="t('retake.layout')" />
    </header>

    <main v-if="step === 'review' && old && fresh" class="r-main">
      <section v-if="layout === 'both'" class="r-col">
        <h2>{{ t("retake.old") }}</h2>
        <p>{{ oldLine }}</p>
        <RetakeView :source="old.source" :document="old.document" :marks="oldMarks" :label="t('retake.old')" />
      </section>
      <section class="r-col">
        <h2>{{ t("retake.new") }}</h2>
        <p>{{ t(every ? "retake.newOther" : "retake.newSame") }}</p>
        <RetakeView
          :source="fresh"
          :document="newDocument"
          :marks="newMarks"
          :label="t('retake.new')"
          :cursor="placing ? 'crosshair' : undefined"
          @down="newDown"
          @move="newMove"
          @up="newUp"
          @cancel="newCancel"
        />
      </section>
      <aside class="r-side">
        <h2 role="status">{{ summary }}</h2>
        <div ref="listEl" class="r-list">
          <div
            v-for="row in rows"
            :key="row.id"
            class="r-row"
            :data-row="row.id"
            :data-on="row.id === selected || undefined"
            :data-removed="removed.has(row.id) || undefined"
          >
            <button type="button" class="r-row-main" :aria-pressed="row.id === selected" @click="select(row.id)">
              <GIcon v-if="warns(row)" class="r-warn" name="warning" />
              <span v-else-if="numberOf(row)" class="r-number" :style="numberOf(row)?.style">{{ numberOf(row)?.text }}</span>
              <GIcon v-else :name="iconOf(row.old[0])" />
              <span class="r-row-text">
                <b>{{ heading(row) }}</b>
                <small>{{ detail(row) }}</small>
              </span>
            </button>
            <div v-if="removed.has(row.id)" class="r-row-actions">
              <button type="button" class="g-button" @click="restore(row)">{{ t("retake.restore") }}</button>
            </div>
            <div v-else-if="warns(row) || row.id === selected" class="r-row-actions">
              <button type="button" class="g-button" @click="remove(row)">{{ t("retake.remove") }}</button>
              <button type="button" class="g-button" :aria-pressed="placing?.id === row.id" @click="startPlacing(row)">
                {{ t(warns(row) ? "retake.place" : "retake.move") }}
              </button>
            </div>
          </div>
        </div>
      </aside>
    </main>

    <main v-else-if="step === 'area' && shot" class="r-main" data-single>
      <section class="r-col">
        <h2>{{ t("retake.area.title") }}</h2>
        <p>{{ t(subject?.areaKnown ? "retake.area.again" : "retake.area.text") }}</p>
        <RetakeView v-slot="{ k }" :source="shot.source" :document="null" :marks="[]" :label="t('retake.new')" cursor="crosshair" @down="areaDown" @move="areaMove" @up="areaUp" @cancel="areaUp">
          <i
            v-if="drag"
            class="g-selection r-drag"
            :style="{ left: `${drag.x * k}px`, top: `${drag.y * k}px`, width: `${drag.width * k}px`, height: `${drag.height * k}px` }"
          />
        </RetakeView>
      </section>
    </main>

    <main v-else-if="step === 'windows'" class="g-content">
      <h2 class="r-ask">{{ t("retake.windows.title") }}</h2>
      <div class="g-list" role="listbox" :aria-label="t('retake.windows.title')">
        <button
          v-for="w in windows"
          :key="w.id"
          type="button"
          class="g-row r-window-row"
          role="option"
          :aria-selected="w.id === chosen"
          @click="chosen = w.id"
          @dblclick="capture(w.id)"
        >
          <span class="g-row-lead"><GIcon name="window" /></span>
          <span class="g-row-text">
            <span class="g-row-title">{{ w.title ?? w.appName }}</span>
            <span class="g-row-sub">{{ w.sameTitle ? t("retake.windows.same", { app: w.appName }) : w.appName }}</span>
          </span>
        </button>
      </div>
    </main>

    <main v-else class="r-center">
      <div v-if="step === 'working'" class="r-working" role="status">
        <ProgressRing :progress="null" :label="t('retake.working')" :size="22" />
        <span>{{ t("retake.working") }}</span>
      </div>
      <div v-else class="g-dialog" role="group" aria-labelledby="r-card-title">
        <template v-if="step === 'plain'">
          <div>
            <h2 id="r-card-title" class="g-dialog-title">{{ t("retake.plain.title") }}</h2>
            <p class="g-dialog-text">{{ t("retake.plain.text") }}</p>
          </div>
          <div class="g-dialog-foot">
            <button type="button" class="g-button" @click="leave()">{{ t("retake.cancel") }}</button>
            <button type="button" class="g-button" data-variant="primary" @click="find(false)">{{ t("retake.capture") }}</button>
          </div>
        </template>
        <template v-else-if="step === 'missing'">
          <div>
            <h2 id="r-card-title" class="g-dialog-title">{{ every ? t("retake.missing.none") : t("retake.missing.title", { app: appName }) }}</h2>
            <p class="g-dialog-text">{{ t("retake.missing.text") }}</p>
          </div>
          <div class="g-dialog-foot">
            <button v-if="!every" type="button" class="g-button" @click="find(true)">{{ t("retake.missing.pick") }}</button>
            <button type="button" class="g-button" data-variant="primary" @click="find(every)">{{ t("retake.again") }}</button>
          </div>
        </template>
        <template v-else-if="step === 'different'">
          <div>
            <h2 id="r-card-title" class="g-dialog-title">{{ t("retake.different.title") }}</h2>
            <p class="g-dialog-text">{{ t(placedCount ? "retake.different.text" : "retake.different.none", { n: rows.length, m: placedCount }) }}</p>
          </div>
          <div class="g-dialog-foot">
            <button type="button" class="g-button" @click="review">{{ t("retake.different.go") }}</button>
            <button type="button" class="g-button" data-variant="primary" @click="capture(chosen)">{{ t("retake.different.again") }}</button>
          </div>
        </template>
        <template v-else>
          <div>
            <h2 id="r-card-title" class="g-dialog-title">{{ t("retake.failed") }}</h2>
            <p class="g-dialog-text">{{ failure }}</p>
          </div>
          <div class="g-dialog-foot">
            <button type="button" class="g-button" @click="leave()">{{ t("retake.cancel") }}</button>
            <button v-if="old" type="button" class="g-button" data-variant="primary" @click="find(every)">{{ t("retake.again") }}</button>
          </div>
        </template>
      </div>
    </main>

    <footer v-if="step === 'review' || step === 'area' || step === 'windows'" class="g-statusbar r-foot">
      <span v-if="step === 'review'" class="r-status" role="status" :data-warn="(blocked && !placing) || undefined">{{ status }}</span>
      <span class="g-spacer" />
      <template v-if="step === 'review'">
        <button type="button" class="g-button" :disabled="blocked || busy" @click="openInEditor">{{ t("retake.edit") }}</button>
        <button type="button" class="g-button" data-variant="primary" :disabled="blocked || busy" @click="save">{{ t("retake.save") }}</button>
      </template>
      <template v-else-if="step === 'windows'">
        <button type="button" class="g-button" @click="leave()">{{ t("retake.cancel") }}</button>
        <button type="button" class="g-button" data-variant="primary" :disabled="chosen === null" @click="capture(chosen)">{{ t("retake.capture") }}</button>
      </template>
      <template v-else>
        <button type="button" class="g-button" @click="useArea(true)">{{ t("retake.area.whole") }}</button>
        <button type="button" class="g-button" data-variant="primary" :disabled="!areaReady" @click="useArea(false)">{{ t("retake.area.use") }}</button>
      </template>
    </footer>
  </div>
</template>

<style scoped>
.r-window {
  position: relative;
  display: flex;
  flex-direction: column;
  height: 100%;
  overflow: hidden;
  background: var(--win-content);
}
.r-title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.r-main {
  flex: 1;
  min-height: 0;
  display: flex;
  background: var(--win-sunken);
}
.r-col {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  padding: 18px 0 20px 20px;
}
.r-col:last-of-type {
  padding-right: 20px;
}
.r-main h2,
.r-ask {
  margin: 0;
  font: var(--type-heading);
  color: var(--win-text);
}
.r-col > p {
  margin: 0 0 12px;
  font: var(--type-text);
  color: var(--win-text-2);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.r-main[data-single] .r-col > p {
  white-space: normal;
}
.r-side {
  flex: none;
  display: flex;
  flex-direction: column;
  width: 288px;
  background: var(--win-content);
  box-shadow: inset var(--hairline) 0 0 var(--win-line);
}
.r-side > h2 {
  padding: 18px 16px 8px;
}
.r-list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 0 8px 12px;
}
.r-row {
  border-radius: var(--radius-field);
}
.r-row:hover {
  background: var(--win-hover);
}
.r-row[data-on] {
  background: var(--win-selection-soft);
}
.r-row-main {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  width: 100%;
  padding: 8px;
  border: 0;
  border-radius: inherit;
  background: none;
  color: var(--win-text);
  text-align: left;
}
.r-row-main:focus-visible {
  outline: 2px solid var(--win-focus);
  outline-offset: -2px;
}
.r-row-main > g-icon {
  flex: none;
  color: var(--win-text-2);
}
.r-row-main > .r-warn {
  color: var(--win-warn);
}
.r-number {
  flex: none;
  display: grid;
  place-items: center;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  font: var(--type-caption-strong);
}
.r-row-text {
  min-width: 0;
}
.r-row-text > b,
.r-row-text > small {
  display: block;
  overflow-wrap: anywhere;
}
.r-row-text > b {
  font: var(--type-label);
}
.r-row-text > small {
  font: var(--type-body);
  color: var(--win-text-2);
}
.r-row[data-removed] .r-row-main {
  opacity: 0.62;
}
.r-row[data-removed] b {
  text-decoration: line-through;
}
.r-row-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  padding: 0 8px 10px 38px;
}
.r-ask {
  margin-bottom: 10px;
}
.r-window-row {
  width: 100%;
  border: 0;
  background: none;
}
.r-window-row[aria-selected="true"] {
  background: var(--win-selection);
}
.r-center {
  flex: 1;
  min-height: 0;
  display: grid;
  place-items: center;
  padding: 24px;
  background: var(--win-sunken);
}
.r-working {
  display: flex;
  align-items: center;
  gap: 10px;
  font: var(--type-text);
  color: var(--win-text-2);
}
.r-drag {
  position: absolute;
  pointer-events: none;
}
.r-foot {
  --statusbar-h: 48px;
  gap: 8px;
  font: var(--type-body);
}
.r-foot > .r-status {
  min-width: 0;
  white-space: normal;
}
.r-foot > [data-warn] {
  color: var(--win-warn);
}
</style>
