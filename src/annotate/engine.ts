// The annotation engine that the overlay and the editor share: the document, the active tool and
// its options, the selected object, the gesture under way, and the undo and redo stack.
//
// The engine knows nothing about the screen. A surface converts the pointer into image pixels,
// tells the engine how far a pointer may miss in those pixels (`reach`), and redraws whenever
// `rev` changes. Every operation, a crop included, goes through the history, so undo and redo
// cover all of them: a gesture is one step however many moves it had.
//
// Objects are never changed in place. Every change makes a new object and a new list, so a
// history entry is just the list as it was, and comparing two lists by identity tells whether
// anything changed.

import { ref } from "vue";

import { keyLetter } from "../lib/key-letter";
import { ratioBox, ratioResize } from "../lib/sizes";
import type { AnnotationDocument, AnnotationObject, BeautifyStyle, Color, MagnifyFactor, Point, Rect } from "../lib/annotate";
import { textSize } from "./draw";
import { boxTo, clamp, contains, frameOf, handlesOf, hits, moved, rectFrom, resized, snapAngle, type Handle } from "./geometry";
import { keepLoupe, keepRing, magnifyPart, placeLoupe, sizeRing, type Magnify, type MagnifyPart } from "./magnify";
import { placeNote } from "./note";
import { boxAt, fitBox, marksOf, MAX_MARKS, textIn, tieMarks, type Mark } from "./marks";
import { isRedaction } from "./redact";
import type { AnnotatePrefs, ToolId, ToolOptions } from "./prefs";
import { endWord, range, shapesFor, snaps, wordAt, type SnapShape, type SnapWord } from "./snap";
import {
  BLUR_LEVELS,
  CELL_LEVELS,
  DIM_LEVELS,
  HIGHLIGHTER_FACTOR,
  HIGHLIGHTER_INKS,
  HIGHLIGHTER_WIDTHS,
  INKS,
  STEP_BASE,
  STEP_SIZES,
  SNAP_REACH,
  STROKE_WIDTHS,
  TEXT_PAD,
  TEXT_SIZES,
  LINE_HEIGHT,
  contrastInk,
  ink,
  nearestIndex,
  type CropRatio,
} from "./style";

type Objects = readonly AnnotationObject[];
type Kind = AnnotationObject["kind"];

export const CROP_ID = "crop";

/** The crop is measured in image pixels, so `lib/sizes` counts one pixel per point here. */
const ONE: Point = { x: 1, y: 1 };

/** The object kind a tool draws. */
export const KIND_OF: Record<ToolId, Kind> = {
  arrow: "arrow",
  line: "line",
  rect: "rectangle",
  ellipse: "ellipse",
  pen: "pen",
  highlighter: "highlighter",
  text: "text",
  step: "step",
  magnify: "magnify",
  blur: "blur",
  pixelate: "pixelate",
  spotlight: "spotlight",
  crop: "crop",
};

/** The tool that draws an object kind, for its options. */
export const TOOL_OF: Record<Kind, ToolId> = Object.fromEntries(Object.entries(KIND_OF).map(([tool, kind]) => [kind, tool])) as Record<Kind, ToolId>;

/** What a press started. `none` leaves the press to the surface (the overlay moves its
 * selection, the editor clears the selection). */
export type PressResult = "handle" | "object" | "draw" | "text" | "none";

export type Modifiers = { shift?: boolean; alt?: boolean };

type DrawGesture = {
  kind: "draw";
  tool: ToolId;
  start: Point;
  id: string;
  travelled: number;
  /** The object as the pointer draws it freely. */
  drawn: AnnotationObject;
  /** Whether the tool snaps to words (`snap.ts`). */
  snaps: boolean;
  /** The word the press landed on; while there is one and ⌥ is up, the drag covers words. */
  anchor: SnapWord | null;
  /** The objects the drag shows now: `id` alone, or one per covered run, the first being `id`. */
  shown: string[];
  /** The ids of the runs after the first, kept from move to move. */
  pieces: string[];
  /** Whether the drag shows covered words rather than the free object. */
  snapped: boolean;
  /** What the drag shows: the last word covered, or the free object; a move that changes neither
   * redraws nothing. */
  showing: SnapWord | AnnotationObject | null;
  last: Point;
  /** ⌥ is held: the drawing stays free. */
  free: boolean;
};

type Gesture =
  | DrawGesture
  /** `part` is the part of a magnifier that was pressed: its ring or its loupe moves alone, and
   * `null` moves the whole object. */
  | { kind: "move"; id: string; start: Point; origin: AnnotationObject; part: Exclude<MagnifyPart, "link"> | null }
  /** `last` is the pointer, where a magnifier shows its ring's diameter. */
  | { kind: "handle"; id: string; handle: string; origin: AnnotationObject; last: Point | null }
  /** The whole group follows the pointer; `id` is the member that was pressed. */
  | { kind: "group"; id: string; start: Point; origins: ReadonlyMap<string, AnnotationObject> };

const isLayer = (o: AnnotationObject): boolean => o.kind !== "crop" && !isRedaction(o);

let counter = 0;
function newId(kind: string): string {
  counter += 1;
  const random = typeof crypto !== "undefined" && "randomUUID" in crypto ? crypto.randomUUID().slice(0, 8) : Math.random().toString(36).slice(2, 10);
  return `${kind}-${random}${counter}`;
}

/** The undo and redo stack: each entry is a whole object list. */
/** One state of the history: the drawings, the image under them (`AnnotationEngine.base`) and the
 * beautify style around it, so a change in the beautify panel is a step like a drawing. */
type Step = { objects: Objects; base: string | null; beautify: BeautifyStyle | null };

class History {
  past: Step[] = [];
  future: Step[] = [];
  static readonly LIMIT = 200;

  push(before: Step): void {
    this.past.push(before);
    if (this.past.length > History.LIMIT) this.past.shift();
    this.future = [];
  }

  clear(): void {
    this.past = [];
    this.future = [];
  }

  /** Changes the crop in every entry, for a crop change that is not a step of its own. */
  rewriteCrop(crop: AnnotationObject | null): void {
    const swap = (step: Step): Step => {
      const rest = step.objects.filter((o) => o.kind !== "crop");
      return { ...step, objects: crop ? [crop, ...rest] : rest };
    };
    this.past = this.past.map(swap);
    this.future = this.future.map(swap);
  }

  /** Changes one base into another in every entry, for a base change that is not a step of its own. */
  rewriteBase(from: string | null, to: string | null): void {
    const swap = (step: Step): Step => (step.base === from ? { ...step, base: to } : step);
    this.past = this.past.map(swap);
    this.future = this.future.map(swap);
  }
}

export type EngineOptions = {
  /** The overlay's selection is the crop, so the crop tool draws a new crop even inside it. */
  cropDrawsInside?: boolean;
};

/** The parts of the engine an output writes, as `markSaved` remembers them. */
export type SavedState = { objects: AnnotationDocument["objects"]; base: string | null; beautify: BeautifyStyle | null };

/** `object` with the fields that differ between `before` and `after`; a stroke's colour and width
 * count on their own. The same object comes back when nothing differs. */
function carry(object: AnnotationObject, before: AnnotationObject, after: AnnotationObject): AnnotationObject {
  const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
  if (same(before, after)) return object;
  const changed = Object.fromEntries(Object.entries(after).filter(([key, value]) => !same(value, before[key as keyof AnnotationObject])));
  if ("stroke" in object && "stroke" in before && "stroke" in after) {
    changed.stroke = {
      ...object.stroke,
      ...(same(before.stroke.color, after.stroke.color) ? {} : { color: after.stroke.color }),
      ...(before.stroke.width === after.stroke.width ? {} : { width: after.stroke.width }),
    };
  }
  return { ...object, ...changed } as AnnotationObject;
}

export class AnnotationEngine {
  /** Counts every change the surfaces show; read it to subscribe. */
  readonly rev = ref(0);
  /** The object a press would pick up, framed before the press. A ref of its own, apart from
   * `rev`, so that the pointer passing over objects does not recompose the canvas. */
  readonly hovered = ref<string | null>(null);
  doc: AnnotationDocument;
  tool: ToolId | null = null;
  selectedId: string | null = null;
  /** The objects ⌘A picked, two or more, moved and deleted together. While it holds anything,
   * `selectedId` is null, so the strip, the handles and the single-object keys stay out of it. */
  groupIds: readonly string[] = [];
  /** The text object being typed into, which the surface's text field shows instead of the
   * canvas. */
  editingId: string | null = null;
  prefs: AnnotatePrefs;
  /** Called after any change to `prefs`, so the surface can save them. */
  onPrefs: (prefs: AnnotatePrefs) => void = () => {};
  /** Called when a blur or pixelate is drawn and the notice was never dismissed. */
  onRedaction: () => void = () => {};
  /** The image under the drawings, named by the surface: `null` is the image itself, any other
   * name an image the surface made of it (Remove background). Undo and redo step through it with
   * the drawings, so it is part of the history and not of the document. */
  base: string | null = null;
  /** The surface marks for an agent: the step tool draws numbered boxes (`marks.ts`). `drawn`
   * hears of a new mark, and `missed` of a click with no text near it or a box too many. */
  marking: { drawn: (id: string) => void; missed: (why: "noText" | "full") => void } | null = null;
  /** The marks' boxes by the id of their step marker. Undone marks stay in it, so a redo brings
   * the pair back as one. */
  private badges = new Map<string, string>();
  /** Called when undo, redo or Esc in crop mode changes `base`, so the surface shows that image. */
  onBase: (base: string | null) => void = () => {};

  private history = new History();
  private gesture: Gesture | null = null;
  /** The recognised words of the image in image pixels, which the snapping tools cover; `null`
   * while the text is still being read, could not be read, or holds no word. They belong to the
   * image, not the document, so the surface replaces them (`setWords`) and clears them for a new
   * image. */
  private words: readonly SnapWord[] | null = null;
  /** The object list when the current gesture or text edit began. */
  private before: Objects | null = null;
  private saved: Objects;
  private savedBase: string | null = null;
  private savedBeautify: BeautifyStyle | null;
  private cropSession: (Step & { past: Step[]; future: Step[] }) | null = null;

  constructor(
    doc: AnnotationDocument,
    prefs: AnnotatePrefs,
    private readonly options: EngineOptions = {},
  ) {
    this.doc = doc;
    this.prefs = prefs;
    this.saved = doc.objects;
    this.savedBeautify = doc.beautify;
  }

  // ------------------------------------------------------------------------------- reading

  private bump(): void {
    this.rev.value += 1;
  }

  get scale(): number {
    return this.doc.scale;
  }

  get(id: string | null): AnnotationObject | null {
    return id === null ? null : (this.doc.objects.find((o) => o.id === id) ?? null);
  }

  selected(): AnnotationObject | null {
    return this.get(this.selectedId);
  }

  /** Whether a press or ⌘A can pick the object up. */
  private selectable(o: AnnotationObject | null): o is AnnotationObject {
    return o !== null && o.kind !== "crop" && !o.hidden && !o.locked;
  }

  inGroup(id: string): boolean {
    return this.groupIds.includes(id);
  }

  /** The group's members, bottom first. */
  group(): AnnotationObject[] {
    return this.doc.objects.filter((o) => this.groupIds.includes(o.id));
  }

  /** The drawn objects, without the crop, bottom first. */
  drawings(): AnnotationObject[] {
    return this.doc.objects.filter((o) => o.kind !== "crop");
  }

  /** The drawings that cover one another, bottom first. A redaction is written into the image under
   * all of them (`compose.ts`), so its place in the stack changes nothing. */
  layers(): AnnotationObject[] {
    return this.doc.objects.filter(isLayer);
  }

  /** The redactions, bottom first. */
  redactions(): AnnotationObject[] {
    return this.doc.objects.filter(isRedaction);
  }

  hasDrawings(): boolean {
    return this.doc.objects.some((o) => o.kind !== "crop");
  }

  crop(): Rect | null {
    const crop = this.doc.objects.find((o) => o.kind === "crop");
    return crop && crop.kind === "crop" ? crop.rect : null;
  }

  canUndo(): boolean {
    return this.history.past.length > 0;
  }

  canRedo(): boolean {
    return this.history.future.length > 0;
  }

  /** Whether the document or the base differs from the last `markSaved`. */
  dirty(): boolean {
    return this.doc.objects !== this.saved || this.base !== this.savedBase || this.doc.beautify !== this.savedBeautify;
  }

  /** Whether only the base differs from the last `markSaved`. */
  baseDirty(): boolean {
    return this.doc.objects === this.saved && this.doc.beautify === this.savedBeautify && this.base !== this.savedBase;
  }

  /** What an output is about to write, for `markSaved` once it has been written. */
  snapshot(): SavedState {
    return { objects: this.doc.objects, base: this.base, beautify: this.doc.beautify };
  }

  /** Marks `state` as saved. Writing a file takes a moment, so a caller that waited for it passes
   * the snapshot it took before: what was drawn meanwhile is not in the file and stays unsaved. */
  markSaved(state: SavedState = this.snapshot()): void {
    this.saved = state.objects;
    this.savedBase = state.base;
    this.savedBeautify = state.beautify;
    this.bump();
  }

  /**
   * Sets the beautify style around the image, or `null` for none. With `step`, the change is one
   * undo step; without it, it joins the step before, so a slider dragged through many values is
   * one ⌘Z.
   */
  setBeautify(style: BeautifyStyle | null, step = true): void {
    this.finishText();
    if (style === this.doc.beautify) return;
    if (step) {
      this.dropGesture();
      this.history.push(this.step(this.doc.objects));
    }
    this.doc = { ...this.doc, beautify: style };
    this.bump();
  }

  /** The handles the surface draws: the selected object's, or the crop's in crop mode. */
  handles(): Handle[] {
    const object = this.tool === "crop" && !this.options.cropDrawsInside ? this.get(CROP_ID) : this.selected();
    return object ? handlesOf(object, textSize) : [];
  }

  /** The box the selection outline is drawn around. */
  frame(id: string): Rect | null {
    const object = this.get(id);
    return object ? frameOf(object, textSize) : null;
  }

  // ------------------------------------------------------------------------------ changing

  private set(objects: Objects): void {
    objects = tieMarks(objects, this.badges, this.scale, this.areaOf(objects));
    this.doc = { ...this.doc, objects: objects as AnnotationObject[] };
    if (this.selectedId && !this.get(this.selectedId)) this.selectedId = null;
    if (this.groupIds.length) {
      // Undo can take members away, and a lock or a hide drops one; a group of one is no group.
      const left = this.groupIds.filter((id) => this.selectable(this.get(id)));
      this.groupIds = left.length > 1 ? left : [];
    }
    if (this.editingId && !this.get(this.editingId)) this.editingId = null;
    this.bump();
  }

  /** Applies one operation as one history step. */
  private apply(change: (objects: Objects) => Objects): void {
    this.dropGesture();
    const before = this.doc.objects;
    const after = change(before);
    if (after === before) return;
    this.history.push(this.step(before));
    this.set(after);
  }

  /** A change that arrives during a drag ends the drag first: its half-made objects are in the
   * document but in no history entry, and a step taken from them would break the order of undo. */
  private dropGesture(): boolean {
    if (!this.gesture) return false;
    this.cancelGesture();
    return true;
  }

  /** The history entry of `objects` over the current base. */
  private step(objects: Objects): Step {
    return { objects, base: this.base, beautify: this.doc.beautify };
  }

  /** Goes back or forward to a history entry. */
  private restore(step: Step): void {
    if (step.base !== this.base) {
      this.base = step.base;
      this.onBase(step.base);
    }
    if (step.beautify !== this.doc.beautify) this.doc = { ...this.doc, beautify: step.beautify };
    this.set(step.objects);
  }

  /** Makes `base` the image under the drawings, as one undo step (Remove background, and the
   * same button again to bring the background back). */
  setBase(base: string | null): void {
    this.finishText();
    if (base === this.base) return;
    this.dropGesture();
    this.history.push(this.step(this.doc.objects));
    this.base = base;
    this.bump();
  }

  /** Changes the base without a step of its own: every entry that held the current base holds
   * `base` now, so picking which subjects stay is no extra ⌘Z, and the one ⌘Z that brings the
   * background back stays one. */
  replaceBase(base: string | null): void {
    if (base === this.base) return;
    this.history.rewriteBase(this.base, base);
    this.base = base;
    this.bump();
  }

  private replace(id: string, next: AnnotationObject): Objects {
    return this.doc.objects.map((o) => (o.id === id ? next : o));
  }

  /** The object after a move that knows nothing of the image: a magnifier's ring goes back inside
   * the image, the only pixels its loupe can show. */
  private inImage(o: AnnotationObject): AnnotationObject {
    return o.kind === "magnify" ? keepRing(o, this.doc.image.width, this.doc.image.height) : o;
  }

  /** The exported part of the image, which a loupe stays inside: the crop (the overlay's
   * selection) within the image, or all of it. */
  private exportRect(): Rect {
    const image = { x: 0, y: 0, width: this.doc.image.width, height: this.doc.image.height };
    const crop = this.crop();
    if (!crop) return image;
    const x0 = Math.max(0, crop.x);
    const y0 = Math.max(0, crop.y);
    const x1 = Math.min(image.width, crop.x + crop.width);
    const y1 = Math.min(image.height, crop.y + crop.height);
    return x1 > x0 && y1 > y0 ? { x: x0, y: y0, width: x1 - x0, height: y1 - y0 } : image;
  }

  /** Starts a fresh document (a new capture or a new image); the history goes with the old one.
   * `unsaved` marks drawings that exist nowhere else yet, such as the overlay's hand-over. */
  load(doc: AnnotationDocument, unsaved = false): void {
    this.cancelGesture();
    this.doc = doc;
    this.saved = unsaved ? [] : doc.objects;
    this.savedBeautify = unsaved ? null : doc.beautify;
    this.base = null;
    this.savedBase = null;
    this.selectedId = null;
    this.groupIds = [];
    this.editingId = null;
    this.cropSession = null;
    this.badges.clear();
    this.history.clear();
    this.bump();
  }

  /** During a drag ⌘Z takes back the drag alone. */
  undo(): void {
    this.finishText();
    if (this.dropGesture()) return;
    const previous = this.history.past.pop();
    if (!previous) return;
    this.history.future.push(this.step(this.doc.objects));
    this.restore(previous);
  }

  redo(): void {
    this.finishText();
    this.dropGesture();
    const next = this.history.future.pop();
    if (!next) return;
    this.history.past.push(this.step(this.doc.objects));
    this.restore(next);
  }

  setTool(tool: ToolId | null): void {
    this.finishText();
    if (this.tool === "crop" && tool !== "crop") this.cropSession = null;
    // The strip shows the selected object's choices before the tool's, so a new tool lets the
    // object go, or its choices would restyle the old drawing.
    if (tool && tool !== this.tool) {
      this.selectedId = null;
      this.groupIds = [];
    }
    this.tool = tool;
    if (tool === "crop") {
      this.cropSession = { ...this.step(this.doc.objects), past: [...this.history.past], future: [...this.history.future] };
    }
    if (tool && (tool === "blur" || tool === "pixelate") && !this.prefs.redactionNoticeSeen) this.onRedaction();
    this.bump();
  }

  select(id: string | null): void {
    if (id !== this.editingId) this.finishText();
    this.selectedId = id;
    this.groupIds = [];
    this.bump();
  }

  /** ⌘A: every object a press could pick up. One object is an ordinary selection, two or more a
   * group. Crop mode has no objects to pick. */
  selectAll(): void {
    if (this.tool === "crop") return;
    this.finishText();
    const ids = this.doc.objects.filter((o) => this.selectable(o)).map((o) => o.id);
    if (ids.length < 2) return this.select(ids[0] ?? null);
    this.selectedId = null;
    this.groupIds = ids;
    this.bump();
  }

  /**
   * Sets the crop. A change the user makes as a crop (`record`) is one undo step; a change that
   * only follows something else, such as the overlay's selection before anything is drawn, is
   * written into every history entry instead, so undoing a drawing never moves the crop back.
   */
  setCrop(rect: Rect | null, record: boolean): void {
    const current = this.crop();
    if (current && rect && current.x === rect.x && current.y === rect.y && current.width === rect.width && current.height === rect.height) return;
    if (!current && !rect) return;
    const crop: AnnotationObject | null = rect ? { id: CROP_ID, hidden: false, locked: false, kind: "crop", rect } : null;
    const without = this.doc.objects.filter((o) => o.kind !== "crop");
    const next = crop ? [crop, ...without] : without;
    if (record) this.apply(() => next);
    else {
      const clean = this.saved === this.doc.objects;
      this.history.rewriteCrop(crop);
      if (clean) this.saved = next;
      this.set(next);
    }
  }

  /** Leaves crop mode keeping the crop (Return). */
  applyCrop(): void {
    this.cropSession = null;
    this.setTool(null);
  }

  /** Leaves crop mode and puts back the crop and the undo steps it started with (Esc). */
  cancelCrop(): void {
    const session = this.cropSession;
    this.cancelGesture();
    if (session) {
      this.history.past = session.past;
      this.history.future = session.future;
      this.restore({ objects: session.objects, base: session.base, beautify: session.beautify });
    }
    this.cropSession = null;
    this.setTool(null);
  }

  remove(id: string): void {
    this.removeAll([id]);
  }

  /** Removes the objects as one undo step. */
  private removeAll(ids: readonly string[]): void {
    const gone = new Set(ids);
    const steps = this.doc.objects.flatMap((o) => (gone.has(o.id) && o.kind === "step" ? [o.number] : []));
    this.apply((objects) => {
      const rest = objects.filter((o) => !gone.has(o.id));
      if (rest.length === objects.length) return objects;
      // Removing step markers closes the gaps in the sequence.
      if (!steps.length) return rest;
      return rest.map((o) => {
        if (o.kind !== "step") return o;
        const below = steps.filter((n) => n < o.number).length;
        return below ? { ...o, number: o.number - below } : o;
      });
    });
  }

  deleteSelected(): void {
    if (this.groupIds.length) this.removeAll(this.groupIds);
    else if (this.selectedId) this.remove(this.selectedId);
  }

  /** Smart redaction (D28): one blur or pixelate per rectangle, at the tool's level, as one undo
   * step, so ⌘Z takes all of them back together. The objects carry no word of what they hide,
   * because the document is written to disk with the capture's history. */
  addRedactions(rects: readonly Rect[], kind: "blur" | "pixelate"): void {
    if (!rects.length) return;
    this.finishText();
    const level = this.prefs.tools[kind].level;
    const made: AnnotationObject[] = rects.map((r) => {
      const base = { id: newId(kind), hidden: false, locked: false, rect: { x: r.x, y: r.y, width: r.width, height: r.height } };
      return kind === "blur" ? { ...base, kind, strength: BLUR_LEVELS[level] } : { ...base, kind, cell: CELL_LEVELS[level] };
    });
    this.apply((objects) => [...objects, ...made]);
    this.selectedId = null;
    this.groupIds = [];
    if (!this.prefs.redactionNoticeSeen) this.onRedaction();
    this.bump();
  }

  /** A voice note (`useVoiceNotes.ts`): a step with the next number at `p` and `text` beside it,
   * in the text tool's ink and size, as one undo step. Both are ordinary objects from then on. */
  addNote(p: Point, text: string): void {
    const words = text.trim();
    if (!words) return;
    this.finishText();
    const s = this.scale;
    const o = this.prefs.tools.text;
    const area = this.exportRect();
    const diameter = (STEP_BASE + STEP_SIZES[this.prefs.tools.step.width]) * s;
    const step = { id: newId("step"), hidden: false, locked: false, kind: "step" as const, number: this.nextStep(), color: ink(o.ink), diameter };
    const blank = { id: newId("text"), hidden: false, locked: false, kind: "text" as const, origin: p, text: words, fontSize: TEXT_SIZES[o.size] * s, color: ink(o.ink), background: null, maxWidth: null };
    const styled = this.styled(blank, o) as typeof blank;
    const placed = placeNote(p, diameter, area, s, styled.fontSize, (maxWidth) => textSize({ ...styled, maxWidth }));
    this.apply((objects) => [...objects, { ...step, center: placed.center }, { ...styled, origin: placed.origin, maxWidth: placed.maxWidth }]);
    this.selectedId = null;
    this.groupIds = [];
    this.bump();
  }

  duplicate(): void {
    const source = this.selected();
    if (!source || source.kind === "crop") return;
    const offset = 10 * this.scale;
    let copy = { ...this.inImage(moved(source, offset, offset)), id: newId(source.kind) } as AnnotationObject;
    if (copy.kind === "step") copy = { ...copy, number: this.nextStep() };
    const at = this.doc.objects.indexOf(source) + 1;
    this.apply((objects) => [...objects.slice(0, at), copy, ...objects.slice(at)]);
    this.selectedId = copy.id;
    this.bump();
  }

  /** Moves a drawing to `index` in the layers (0 is the bottom); the redactions keep their places
   * in the document, so every step moves the drawing past another one. */
  reorder(id: string, index: number): void {
    this.apply((objects) => {
      const object = objects.find((o) => o.id === id);
      if (!object || !isLayer(object)) return objects;
      const order = objects.filter((o) => isLayer(o) && o.id !== id);
      order.splice(clamp(index, 0, order.length), 0, object);
      let at = 0;
      const next = objects.map((o) => (isLayer(o) ? order[at++] : o));
      return next.every((o, i) => o === objects[i]) ? objects : next;
    });
  }

  /** One step up (`+1`) or down (`-1`) the stack. */
  shift(id: string, by: 1 | -1): void {
    const i = this.layers().findIndex((o) => o.id === id);
    if (i < 0) return;
    this.reorder(id, i + by);
  }

  setHidden(id: string, hidden: boolean): void {
    const object = this.get(id);
    if (!object || object.hidden === hidden) return;
    this.apply(() => this.replace(id, { ...object, hidden }));
    if (hidden && this.selectedId === id) this.select(null);
  }

  setLocked(id: string, locked: boolean): void {
    const object = this.get(id);
    if (!object || object.locked === locked) return;
    this.apply(() => this.replace(id, { ...object, locked }));
    if (locked && this.selectedId === id) this.select(null);
  }

  nudge(dx: number, dy: number): void {
    if (this.groupIds.length) {
      this.apply((objects) => objects.map((o) => (this.inGroup(o.id) ? this.inImage(moved(o, dx, dy)) : o)));
      return;
    }
    const object = this.selected();
    if (!object || object.locked) return;
    this.apply(() => this.replace(object.id, this.inImage(moved(object, dx, dy))));
  }

  // ----------------------------------------------------------------------- tool options

  /** The tool whose options the strip or the object bar shows: the selected object's tool,
   * or the active tool. */
  optionsTool(): ToolId | null {
    const object = this.selected();
    return object ? TOOL_OF[object.kind] : this.tool;
  }

  /** The strip's current choices for `tool`, read from the selected object when it is one of
   * that tool's. */
  current(tool: ToolId): ToolOptions {
    const saved = this.prefs.tools[tool];
    const object = this.selected();
    if (!object || TOOL_OF[object.kind] !== tool) return saved;
    const s = this.scale;
    const inkOf = (c: Color | null) => (c && c.kind === "ink" ? c.name : saved.ink);
    switch (object.kind) {
      case "arrow":
      case "line":
      case "rectangle":
      case "ellipse":
      case "pen":
        return { ...saved, ink: inkOf(object.stroke.color), width: nearestIndex(STROKE_WIDTHS, object.stroke.width / s) };
      case "highlighter":
        return { ...saved, ink: inkOf(object.color), width: nearestIndex(HIGHLIGHTER_WIDTHS, object.width / s / HIGHLIGHTER_FACTOR) };
      case "text":
        return {
          ...saved,
          ink: inkOf(object.background ?? object.color),
          size: nearestIndex(TEXT_SIZES, object.fontSize / s),
          background: object.background !== null,
        };
      case "step":
        return { ...saved, ink: inkOf(object.color), width: nearestIndex(STEP_SIZES, object.diameter / s - STEP_BASE) };
      case "magnify":
        return { ...saved, ink: inkOf(object.color), factor: object.factor, smooth: object.smooth };
      case "blur":
        return { ...saved, level: BLUR_LEVELS.indexOf(object.strength) };
      case "pixelate":
        return { ...saved, level: CELL_LEVELS.indexOf(object.cell) };
      case "spotlight":
        return { ...saved, level: DIM_LEVELS.indexOf(object.dim) };
      default:
        return saved;
    }
  }

  /** Changes a choice: the tool remembers it, and the selected object of that tool takes it. The
   * object takes only the choice that changed, so a new ink keeps the width it has; a magnifier's
   * new factor grows or shrinks its loupe around the loupe's centre. */
  choose(tool: ToolId, change: Partial<ToolOptions>): void {
    const shown = this.current(tool);
    this.prefs = { ...this.prefs, tools: { ...this.prefs.tools, [tool]: { ...this.prefs.tools[tool], ...change } } };
    this.onPrefs(this.prefs);
    const object = this.selected();
    if (object && TOOL_OF[object.kind] === tool) {
      // The strip shows the nearest preset of a size in between, so the object is compared as
      // the strip shows it before and after, and keeps everything that comes out the same.
      const next = carry(object, this.styled(object, shown), this.styled(object, { ...shown, ...change }));
      // While a text is being typed, its style belongs to the same undo step as its words.
      if (object.id === this.editingId) this.set(this.replace(object.id, next));
      else if (next !== object) this.apply(() => this.replace(object.id, next));
    }
    if (tool === "crop" && change.ratio) this.applyRatio(change.ratio);
    this.bump();
  }

  dismissRedactionNotice(): void {
    this.prefs = { ...this.prefs, redactionNoticeSeen: true };
    this.onPrefs(this.prefs);
    this.bump();
  }

  /** The next ink of the palette for the selected object (⌥C). */
  cycleInk(): void {
    const tool = this.optionsTool();
    if (!tool || ["blur", "pixelate", "spotlight", "crop"].includes(tool)) return;
    const list = tool === "highlighter" ? HIGHLIGHTER_INKS : INKS;
    const at = list.indexOf(this.current(tool).ink);
    this.choose(tool, { ink: list[(at + 1) % list.length] });
  }

  /** The object with a tool's options applied to its style; its geometry stays. */
  private styled(object: AnnotationObject, o: ToolOptions): AnnotationObject {
    const s = this.scale;
    switch (object.kind) {
      case "arrow":
      case "line":
      case "rectangle":
      case "ellipse":
      case "pen":
        return { ...object, stroke: { color: ink(o.ink), width: STROKE_WIDTHS[o.width] * s } };
      case "highlighter":
        return { ...object, color: ink(o.ink), width: HIGHLIGHTER_WIDTHS[o.width] * HIGHLIGHTER_FACTOR * s };
      case "text":
        return {
          ...object,
          fontSize: TEXT_SIZES[o.size] * s,
          color: o.background ? ink(contrastInk(ink(o.ink))) : ink(o.ink),
          background: o.background ? ink(o.ink) : null,
        };
      case "step":
        return { ...object, color: ink(o.ink), diameter: (STEP_BASE + STEP_SIZES[o.width]) * s };
      case "magnify":
        return object.factor === o.factor && object.smooth === o.smooth && object.color.kind === "ink" && object.color.name === o.ink
          ? object
          : { ...object, color: ink(o.ink), factor: o.factor, smooth: o.smooth };
      case "blur":
        return { ...object, strength: BLUR_LEVELS[o.level] };
      case "pixelate":
        return { ...object, cell: CELL_LEVELS[o.level] };
      case "spotlight":
        return { ...object, dim: DIM_LEVELS[o.level] };
      default:
        return object;
    }
  }

  /** The width / height a crop keeps, or `null` for a free crop. */
  ratio(): number | null {
    const choice: CropRatio = this.prefs.tools.crop.ratio;
    switch (choice) {
      case "free":
        return null;
      case "original":
        return this.doc.image.width / this.doc.image.height;
      default: {
        const [w, h] = choice.split(":").map(Number);
        return w / h;
      }
    }
  }

  /** Reshapes the crop to the chosen ratio around its centre, inside the crop it had. */
  private applyRatio(choice: CropRatio): void {
    const crop = this.crop();
    const r = choice === "free" ? null : this.ratio();
    if (!crop || !r) return;
    let width = crop.width;
    let height = width / r;
    if (height > crop.height) {
      height = crop.height;
      width = height * r;
    }
    const next = { x: Math.round(crop.x + (crop.width - width) / 2), y: Math.round(crop.y + (crop.height - height) / 2), width: Math.round(width), height: Math.round(height) };
    this.setCrop(next, true);
  }

  // ------------------------------------------------------------------------- new objects

  /** The number the next step gets, which the placeholder of a voice note shows too. */
  nextStep(): number {
    return this.doc.objects.reduce((n, o) => (o.kind === "step" ? Math.max(n, o.number) : n), 0) + 1;
  }

  private create(tool: ToolId, p: Point): AnnotationObject {
    const id = newId(KIND_OF[tool]);
    const o = this.prefs.tools[tool];
    const s = this.scale;
    const base = { id, hidden: false, locked: false };
    const stroke = { color: ink(o.ink), width: STROKE_WIDTHS[o.width] * s };
    const box = { x: p.x, y: p.y, width: 0, height: 0 };
    switch (tool) {
      case "arrow":
        return { ...base, kind: "arrow", from: p, to: p, stroke };
      case "line":
        return { ...base, kind: "line", from: p, to: p, stroke };
      case "rect":
        return { ...base, kind: "rectangle", rect: box, stroke, fill: null };
      case "ellipse":
        return { ...base, kind: "ellipse", rect: box, stroke, fill: null };
      case "pen":
        return { ...base, kind: "pen", points: [p], stroke };
      case "highlighter":
        return { ...base, kind: "highlighter", points: [p], color: ink(o.ink), width: HIGHLIGHTER_WIDTHS[o.width] * HIGHLIGHTER_FACTOR * s };
      case "text": {
        const fontSize = TEXT_SIZES[o.size] * s;
        // The caret lands where the user clicked: the block starts one padding up and left.
        const origin = { x: p.x - TEXT_PAD.x * fontSize, y: p.y - TEXT_PAD.top * fontSize - (LINE_HEIGHT * fontSize) / 2 };
        return this.styled({ ...base, kind: "text", origin, text: "", fontSize, color: ink(o.ink), background: null, maxWidth: null }, o);
      }
      case "step":
        return { ...base, kind: "step", center: p, number: this.nextStep(), color: ink(o.ink), diameter: (STEP_BASE + STEP_SIZES[o.width]) * s };
      case "magnify": {
        // The press is the centre of the source; the ring starts at its smallest and the drag
        // grows it.
        const ring = sizeRing(p, 0, this.doc.image.width, this.doc.image.height, s);
        return { ...base, kind: "magnify", ...ring, ...placeLoupe(ring.source, ring.radius, o.factor, this.exportRect(), s), smooth: o.smooth, color: ink(o.ink) };
      }
      case "blur":
        return { ...base, kind: "blur", rect: box, strength: BLUR_LEVELS[o.level] };
      case "pixelate":
        return { ...base, kind: "pixelate", rect: box, cell: CELL_LEVELS[o.level] };
      case "spotlight":
        return { ...base, kind: "spotlight", rect: box, dim: DIM_LEVELS[o.level] };
      case "crop":
        return { ...base, id: CROP_ID, kind: "crop", rect: box };
    }
  }

  /** The box of a new mark, in the step tool's colour and weight. */
  private markBox(p: Point): AnnotationObject {
    const o = this.prefs.tools.step;
    const stroke = { color: ink(o.ink), width: STROKE_WIDTHS[o.width] * this.scale };
    return { id: newId("rectangle"), hidden: false, locked: false, kind: "rectangle", rect: { x: p.x, y: p.y, width: 0, height: 0 }, stroke, fill: null };
  }

  // ------------------------------------------------------------------------------ pointer

  private clampToImage(p: Point): Point {
    return { x: clamp(p.x, 0, this.doc.image.width), y: clamp(p.y, 0, this.doc.image.height) };
  }

  // ------------------------------------------------------------------------- the words

  /** The words a drag of the highlighter, blur, pixelate or spotlight covers, or `null`. Words
   * that arrive during such a drag try its press again, so a drag that began before the reading
   * ended snaps the moment they come; a drawing that was let go stays as it is. */
  setWords(words: readonly SnapWord[] | null): void {
    this.words = words?.length ? words : null;
    // The marks' rows show the text under their boxes.
    if (this.marking) this.bump();
    const g = this.gesture;
    if (g?.kind !== "draw" || !g.snaps) return;
    g.anchor = this.wordUnder(g.start);
    g.showing = null;
    if (g.travelled > 0) this.showDraft(g);
  }

  /** ⌥ went down or up during a drag: the drawing turns free, or covers words again. */
  setFree(free: boolean): void {
    const g = this.gesture;
    if (g?.kind !== "draw" || !g.snaps || g.free === free) return;
    g.free = free;
    if (g.travelled > 0) this.showDraft(g);
  }

  /** The part of the image the words are cut to: the crop (the overlay's selection), or all of it. */
  private snapArea(): Rect {
    return this.areaOf(this.doc.objects);
  }

  private areaOf(objects: Objects): Rect {
    const crop = objects.find((o) => o.kind === "crop");
    return crop?.kind === "crop" ? crop.rect : { x: 0, y: 0, width: this.doc.image.width, height: this.doc.image.height };
  }

  /** Whether the active tool covers words, so the surface reads the text. */
  usesWords(): boolean {
    return snaps(this.tool) || this.marksNow();
  }

  /** The step tool draws a mark for an agent now. */
  private marksNow(): boolean {
    return this.marking !== null && this.tool === "step";
  }

  /** The marks for an agent, in the order of their numbers. */
  marks(): Mark[] {
    return marksOf(this.doc.objects, this.badges, this.scale);
  }

  /** The text under a mark's box, as its row shows it. */
  markText(mark: Mark): string {
    return this.words ? textIn(mark.rect, this.words, this.doc.objects) : "";
  }

  /** Ends the drag or the click of a new mark: the box fits the text under it, and its number
   * joins it as part of the same undo step. */
  private finishMark(g: DrawGesture, before: Objects): void {
    const box = this.get(g.id);
    if (box?.kind !== "rectangle") return;
    const area = this.snapArea();
    const min = 3 * this.scale;
    const words = this.words ?? [];
    const small = box.rect.width < min || box.rect.height < min;
    const rect = small ? boxAt(g.start, words, this.scale, area) : g.free ? box.rect : fitBox(box.rect, words, this.scale, area);
    const full = this.marks().length >= MAX_MARKS;
    if (!rect || full) {
      this.set(before);
      this.marking?.missed(full ? "full" : "noText");
      return;
    }
    const badge = this.create("step", g.start);
    this.badges.set(badge.id, box.id);
    this.set([...before, { ...box, rect }, badge]);
    this.history.push(this.step(before));
    this.bump();
    this.marking?.drawn(badge.id);
  }

  /** The word a press at `p` starts on; none outside the area. */
  private wordUnder(p: Point): SnapWord | null {
    if (!this.words || !contains(this.snapArea(), p)) return null;
    return wordAt(this.words, p, SNAP_REACH * this.scale);
  }

  /** Shows what a drag of a snapping tool draws now: one object per run of the words from the
   * pressed one to the one under the pointer, or the free object. All of them stay one gesture,
   * so the drag is one undo step. */
  private showDraft(g: DrawGesture): void {
    const end = g.anchor && !g.free && this.words ? endWord(this.words, g.last) : null;
    const showing = end ?? g.drawn;
    if (showing === g.showing) return;
    g.showing = showing;
    let objects: AnnotationObject[] = [g.drawn];
    if (end && g.anchor && this.words) {
      const shapes = shapesFor(g.tool, range(this.words, g.anchor, end), this.scale, this.snapArea());
      objects = shapes.map((shape, i) => this.shaped(g.drawn, shape, i === 0 ? g.id : (g.pieces[i - 1] ??= newId(g.drawn.kind))));
    }
    const gone = new Set(g.shown);
    g.shown = objects.map((o) => o.id);
    g.snapped = end !== null;
    this.set([...this.doc.objects.filter((o) => !gone.has(o.id)), ...objects]);
  }

  /** The free object reshaped to a snapped run. */
  private shaped(object: AnnotationObject, shape: SnapShape, id: string): AnnotationObject {
    if (shape.kind === "bar" && object.kind === "highlighter") return { ...object, id, points: [shape.from, shape.to], width: shape.width };
    if (shape.kind === "box" && (object.kind === "blur" || object.kind === "pixelate" || object.kind === "spotlight")) return { ...object, id, rect: shape.rect };
    return { ...object, id };
  }

  /** The topmost object under `p` that can be selected. */
  objectAt(p: Point, reach: number, interior: boolean): AnnotationObject | null {
    const list = this.doc.objects;
    for (let i = list.length - 1; i >= 0; i--) {
      const o = list[i];
      if (o.hidden || o.locked || o.kind === "crop") continue;
      // A mark's number picks up its box, which it follows.
      if (hits(o, p, reach, interior, textSize)) return this.get(this.badges.get(o.id) ?? null) ?? o;
    }
    return null;
  }

  /** The handle of the selected object (or of the crop in crop mode) under `p`. */
  handleAt(p: Point, reach: number): Handle | null {
    for (const h of this.handles()) if (Math.hypot(p.x - h.x, p.y - h.y) <= reach) return h;
    return null;
  }

  /** Whether a press at `p` in crop mode moves the crop. One that is still the whole image has
   * nowhere to go, so a press inside it draws the new crop, as in the overlay. */
  private cropMovesAt(p: Point): boolean {
    const crop = this.crop();
    const whole = crop && crop.width >= this.doc.image.width && crop.height >= this.doc.image.height;
    return crop !== null && !whole && contains(crop, p);
  }

  /** What a press at `p` would do, for the surface's cursor. `over` is a press that only draws
   * (⌘ held), so it ignores objects and handles. `free` is ⌥ held, when a snapping tool draws
   * freely; otherwise such a tool shows the text cursor over a word, where its drag covers words. */
  cursorAt(p: Point, reach: number, over = false, free = false): string | null {
    const onWord = () => !free && snaps(this.tool) && this.wordUnder(p) !== null;
    if (over) return this.tool === "text" || onWord() ? "text" : this.tool ? "crosshair" : null;
    const handle = this.handleAt(p, reach);
    if (handle) return handle.kind === "point" ? "crosshair" : handle.id === "0,0" || handle.id === "1,1" ? "nwse-resize" : handle.id === "1,0" || handle.id === "0,1" ? "nesw-resize" : handle.kind === "x" ? "ns-resize" : "ew-resize";
    if (this.tool === "crop" && !this.options.cropDrawsInside) {
      return this.cropMovesAt(p) ? "move" : "crosshair";
    }
    if (this.objectAt(p, reach, this.tool === null)) return "move";
    if (this.tool === "text" || onWord()) return "text";
    return this.tool ? "crosshair" : null;
  }

  /** Notes the object a press at `p` would pick up, by the same rules as `pointerDown`; `null`
   * means the pointer is somewhere a press picks up nothing. */
  hover(p: Point | null, reach: number): void {
    const free = p !== null && !this.gesture && !this.editingId && this.tool !== "crop" && !this.handleAt(p, reach);
    const object = free ? this.objectAt(p, reach, this.tool === null) : null;
    const id = object && object.id !== this.selectedId && !this.inGroup(object.id) ? object.id : null;
    if (this.hovered.value !== id) this.hovered.value = id;
  }

  /** A press at `p` in image pixels. With `over` (⌘ held) the press only draws: it starts a new
   * object with the active tool even on top of another, and never picks one up. With `free` (⌥
   * held) a snapping tool draws freely even when the press is on a word. */
  pointerDown(p: Point, reach: number, over = false, free = false): PressResult {
    if (this.editingId) {
      this.finishText();
    }
    const handle = over ? null : this.handleAt(p, reach);
    const crop = this.tool === "crop" && !this.options.cropDrawsInside;
    if (handle) {
      const target = crop ? this.get(CROP_ID) : this.selected();
      if (target && !target.locked) {
        this.begin({ kind: "handle", id: target.id, handle: handle.id, origin: target, last: null });
        return "handle";
      }
    }
    // A press that only draws skips both pick-ups below, so nothing stays selected either.
    if (crop && !over) {
      if (this.cropMovesAt(p)) {
        const object = this.get(CROP_ID)!;
        this.begin({ kind: "move", id: CROP_ID, start: p, origin: object, part: null });
        return "object";
      }
    } else if (this.tool !== "crop" && !over) {
      const object = this.objectAt(p, reach, this.tool === null);
      if (object && this.inGroup(object.id)) {
        const origins = new Map(this.group().map((o) => [o.id, o]));
        this.begin({ kind: "group", id: object.id, start: p, origins });
        return "object";
      }
      // Any other press ends the group, as a click beside a selection ends it.
      this.groupIds = [];
      if (object) {
        this.selectedId = object.id;
        const part = object.kind === "magnify" ? magnifyPart(object, p, reach, this.tool === null) : null;
        this.begin({ kind: "move", id: object.id, start: p, origin: object, part: part === "link" ? null : part });
        return "object";
      }
    }
    this.selectedId = null;
    this.groupIds = [];
    if (!this.tool) {
      this.bump();
      return "none";
    }
    const at = this.clampToImage(p);
    const object = this.marksNow() ? this.markBox(at) : this.create(this.tool, at);
    this.before = this.doc.objects;
    if (object.kind === "crop") this.set([object, ...this.doc.objects.filter((o) => o.kind !== "crop")]);
    else this.set([...this.doc.objects, object]);
    if (object.kind === "text") {
      this.editingId = object.id;
      this.selectedId = object.id;
      this.bump();
      return "text";
    }
    const snapping = snaps(this.tool);
    this.gesture = {
      kind: "draw",
      tool: this.tool,
      start: at,
      id: object.id,
      travelled: 0,
      drawn: object,
      snaps: snapping,
      // Only a press on a word snaps; one beside the text draws as it always did.
      anchor: snapping ? this.wordUnder(at) : null,
      shown: [object.id],
      pieces: [],
      snapped: false,
      showing: object,
      last: at,
      free,
    };
    return "draw";
  }

  private begin(gesture: Gesture): void {
    this.before = this.doc.objects;
    this.gesture = gesture;
    this.bump();
  }

  pointerMove(p: Point, mods: Modifiers = {}): void {
    const g = this.gesture;
    if (!g) return;
    if (g.kind === "draw") return this.drawTo(g, p, mods);
    const object = this.get(g.id);
    if (!object) return;
    if (g.kind === "group") {
      const dx = p.x - g.start.x;
      const dy = p.y - g.start.y;
      this.set(this.doc.objects.map((o) => {
        const origin = g.origins.get(o.id);
        return origin ? this.inImage(moved(origin, dx, dy)) : o;
      }));
      return;
    }
    if (g.kind === "move") {
      let dx = p.x - g.start.x;
      let dy = p.y - g.start.y;
      if (object.kind === "crop") {
        const r = (g.origin as Extract<AnnotationObject, { kind: "crop" }>).rect;
        dx = clamp(dx, -r.x, this.doc.image.width - r.x - r.width);
        dy = clamp(dy, -r.y, this.doc.image.height - r.y - r.height);
      }
      if (g.origin.kind === "magnify" && g.part) {
        this.set(this.replace(g.id, this.movedPart(g.origin, g.part, dx, dy)));
        return;
      }
      this.set(this.replace(g.id, this.inImage(moved(g.origin, dx, dy))));
      return;
    }
    if (g.kind === "handle") {
      g.last = p;
      if (g.origin.kind === "magnify") {
        const ring = resized(g.origin, g.handle, p, null, textSize) as Magnify;
        this.set(this.replace(g.id, { ...ring, ...sizeRing(ring.source, ring.radius, this.doc.image.width, this.doc.image.height, this.scale) }));
        return;
      }
      const cropRatio = object.kind === "crop" ? this.ratio() : null;
      if (cropRatio && g.origin.kind === "crop") {
        const r = g.origin.rect;
        const handle = g.handle.split(",").map(Number) as [number, number];
        const box = ratioResize({ x: r.x, y: r.y, w: r.width, h: r.height }, handle, this.clampToImage(p), cropRatio, this.imageArea(), ONE);
        this.set(this.replace(g.id, { ...g.origin, rect: { x: box.x, y: box.y, width: box.w, height: box.h } }));
        return;
      }
      const ratio = object.kind === "crop" ? null : mods.shift && object.kind !== "pen" && object.kind !== "highlighter" ? 1 : null;
      let to = object.kind === "crop" ? this.clampToImage(p) : p;
      if ((object.kind === "arrow" || object.kind === "line") && mods.shift && g.origin.kind === object.kind) {
        to = snapAngle(g.handle === "from" ? g.origin.to : g.origin.from, p);
      }
      this.set(this.replace(g.id, resized(g.origin, g.handle, to, ratio, textSize)));
    }
  }

  /** A magnifier with only its ring or only its loupe moved: the ring stays inside the image, the
   * loupe inside the exported area. */
  private movedPart(origin: Magnify, part: "source" | "loupe", dx: number, dy: number): Magnify {
    if (part === "source") return keepRing({ ...origin, source: { x: origin.source.x + dx, y: origin.source.y + dy } }, this.doc.image.width, this.doc.image.height);
    return { ...origin, at: keepLoupe(origin, { x: origin.at.x + dx, y: origin.at.y + dy }, this.exportRect(), this.scale) };
  }

  /** The diameter chip beside the pointer while a magnifier's ring is drawn or resized: where the
   * pointer is, in image pixels, and the ring's diameter in points. */
  sizeHint(): { at: Point; points: number } | null {
    const g = this.gesture;
    if (!g || (g.kind !== "draw" && g.kind !== "handle")) return null;
    const at = g.kind === "draw" ? (g.travelled > 0 ? g.last : null) : g.last;
    const object = this.get(g.id);
    if (!at || !object || object.kind !== "magnify") return null;
    return { at, points: Math.round((2 * object.radius) / this.scale) };
  }

  /** A drawing gesture's move: the free object follows the pointer, and a snapping tool shows it
   * or the words it covers. */
  private drawTo(g: DrawGesture, p: Point, mods: Modifiers): void {
    const at = this.clampToImage(p);
    g.travelled = Math.max(g.travelled, Math.hypot(at.x - g.start.x, at.y - g.start.y));
    g.last = at;
    g.free = mods.alt === true;
    const object = g.drawn;
    let next: AnnotationObject = object;
    switch (object.kind) {
      case "arrow":
      case "line":
        next = { ...object, to: mods.shift ? snapAngle(g.start, at) : at };
        break;
      case "pen":
      case "highlighter": {
        const last = object.points[object.points.length - 1];
        // Points closer than a point apart add weight and no shape.
        if (Math.hypot(at.x - last.x, at.y - last.y) >= this.scale) next = { ...object, points: [...object.points, at] };
        break;
      }
      case "step":
        next = { ...object, center: at };
        break;
      case "magnify": {
        // The ring grows from its centre to the pointer, and the loupe opens live where it would
        // when let go, at the remembered factor or the largest that fits.
        const { width, height } = this.doc.image;
        const ring = sizeRing(object.source, Math.hypot(at.x - object.source.x, at.y - object.source.y), width, height, this.scale);
        next = { ...object, ...ring, ...placeLoupe(ring.source, ring.radius, this.prefs.tools.magnify.factor, this.exportRect(), this.scale) };
        break;
      }
      case "crop":
        next = { ...object, rect: this.cropTo(g.start, at) };
        break;
      case "rectangle":
      case "ellipse":
      case "blur":
      case "pixelate":
      case "spotlight":
        next = { ...object, rect: boxTo(g.start, at, mods.shift ? 1 : null) };
        break;
      default:
        break;
    }
    g.drawn = next;
    if (g.snaps) this.showDraft(g);
    else if (next !== object) this.set(this.replace(g.id, next));
  }

  pointerUp(): void {
    const g = this.gesture;
    if (!g) return;
    this.gesture = null;
    const object = this.get(g.id);
    const before = this.before;
    this.before = null;
    if (!before) return;
    if (g.kind === "draw" && g.tool === "step" && this.marking) return this.finishMark(g, before);
    if (g.kind === "draw" && g.snapped) {
      // Covered words are kept once the pointer moved, as a free drawing is; a click without a
      // drag covers nothing.
      if (g.travelled < 3 * this.scale || g.shown.length === 0) {
        this.set(before);
        return;
      }
      if ((g.tool === "blur" || g.tool === "pixelate") && !this.prefs.redactionNoticeSeen) this.onRedaction();
    } else if (g.kind === "draw" && object) {
      // A click without a drag draws nothing, except a step marker, which a click places, and a
      // pen dot.
      const min = 3 * this.scale;
      const keep =
        object.kind === "step" ||
        object.kind === "pen" ||
        (object.kind === "highlighter" && g.travelled >= min) ||
        ((object.kind === "arrow" || object.kind === "line" || object.kind === "magnify") && g.travelled >= min) ||
        ("rect" in object && object.rect.width >= min && object.rect.height >= min);
      if (!keep) {
        this.set(before);
        return;
      }
      let final = object;
      if (object.kind === "crop") final = { ...object, rect: this.roundRect(object.rect) };
      if (final !== object) this.set(this.replace(object.id, final));
      if ((object.kind === "blur" || object.kind === "pixelate") && !this.prefs.redactionNoticeSeen) this.onRedaction();
    }
    if (object && object.kind === "crop" && g.kind !== "draw") {
      const rect = this.roundRect(object.rect);
      const was = (g.kind === "group" ? null : g.origin) as Extract<AnnotationObject, { kind: "crop" }> | null;
      // A click on the crop or its handle leaves it as it was, which is no edit and no undo step. A
      // handle let go on the opposite side leaves no crop at all, which nothing could export.
      if (!rect.width || !rect.height) {
        this.set(before);
        return;
      }
      if (was && was.rect.x === rect.x && was.rect.y === rect.y && was.rect.width === rect.width && was.rect.height === rect.height) {
        this.set(before);
        return;
      }
      this.set(this.replace(object.id, { ...object, rect }));
    }
    if (this.doc.objects !== before) {
      this.history.push(this.step(before));
      this.bump();
    }
  }

  /** The image as the area a crop at a ratio has to stay in. */
  private imageArea(): { w: number; h: number } {
    return { w: this.doc.image.width, h: this.doc.image.height };
  }

  /** The crop drawn from `start` to `p`: at a chosen ratio it is as large as the image allows on
   * that side, so its edges never cut the ratio away. */
  private cropTo(start: Point, p: Point): Rect {
    const ratio = this.ratio();
    if (!ratio) return rectFrom(start, p);
    const box = ratioBox(start, p, ratio, this.imageArea(), ONE);
    return { x: box.x, y: box.y, width: box.w, height: box.h };
  }

  /** A crop in whole pixels inside the image. */
  private roundRect(r: Rect): Rect {
    const x0 = clamp(Math.round(r.x), 0, this.doc.image.width);
    const y0 = clamp(Math.round(r.y), 0, this.doc.image.height);
    const x1 = clamp(Math.round(r.x + r.width), 0, this.doc.image.width);
    const y1 = clamp(Math.round(r.y + r.height), 0, this.doc.image.height);
    return rectFrom({ x: x0, y: y0 }, { x: x1, y: y1 });
  }

  /** Ends a gesture without keeping it (Esc during a drag, a lost pointer). */
  cancelGesture(): void {
    if (this.gesture && this.before) this.set(this.before);
    this.gesture = null;
    this.before = null;
  }

  busy(): boolean {
    return this.gesture !== null;
  }

  // --------------------------------------------------------------------------------- text

  /** Starts typing into an existing text object (a double click). */
  editText(id: string): void {
    const object = this.get(id);
    if (!object || object.kind !== "text" || object.locked) return;
    this.finishText();
    this.before = this.doc.objects;
    this.editingId = id;
    this.selectedId = id;
    this.bump();
  }

  /** The text field changed. */
  typeText(text: string): void {
    const object = this.get(this.editingId);
    if (!object || object.kind !== "text" || object.text === text) return;
    this.set(this.replace(object.id, { ...object, text }));
  }

  /** Ends typing: an empty text goes away, any other change is one undo step. */
  finishText(): void {
    const id = this.editingId;
    if (!id) return;
    this.editingId = null;
    const before = this.before ?? this.doc.objects;
    this.before = null;
    const object = this.get(id);
    if (object && object.kind === "text" && object.text.trim() === "") {
      this.selectedId = null;
      this.set(this.doc.objects.filter((o) => o.id !== id));
    }
    if (this.doc.objects !== before) {
      // A text that was created and emptied again leaves the list as it was.
      const same = before.length === this.doc.objects.length && before.every((o, i) => o === this.doc.objects[i]);
      if (!same) this.history.push(this.step(before));
      else this.set(before);
    }
    this.bump();
  }

  // ------------------------------------------------------------------------------ keyboard

  /**
   * The keys the engine answers, whichever surface it is on: ⌫ deletes, ⌘D duplicates, ⌘] and ⌘[
   * change the order, ⌘L locks, ⇧⌘H hides, ⌥C changes the colour, the arrows nudge (⇧ by ten),
   * ⌘A picks every object up as a group, 2, 3 and 4 set the magnifier's factor, and Esc ends a
   * gesture or drops the selection. A group answers only to ⌫, the arrows and Esc. Returns whether
   * the key was used.
   */
  key(e: KeyboardEvent): boolean {
    if (this.editingId) return false;
    const command = e.metaKey || e.ctrlKey;
    if (e.key === "Escape") {
      if (this.gesture) {
        this.cancelGesture();
        return true;
      }
      if (this.selectedId || this.groupIds.length) {
        this.select(null);
        return true;
      }
      return false;
    }
    // ⌘A is always the engine's, even with nothing drawn, so the page never selects its own text.
    if (command && !e.shiftKey && !e.altKey && e.code === "KeyA") {
      if (!this.gesture) this.selectAll();
      return true;
    }
    // 2, 3 and 4 set the magnifier's factor while its tool is on or one is selected; a layout that
    // types other characters on those keys is read by their place.
    const digit = command || e.altKey ? 0 : /^[234]$/.test(e.key) ? Number(e.key) : /^Digit[234]$/.test(e.code) ? Number(e.code.slice(5)) : 0;
    if (digit && this.optionsTool() === "magnify" && (!this.gesture || this.gesture.kind === "draw")) {
      this.choose("magnify", { factor: digit as MagnifyFactor });
      // A ring being drawn opens its loupe at the new factor at once.
      const g = this.gesture;
      if (g?.kind === "draw" && g.travelled > 0) this.drawTo(g, g.last, {});
      return true;
    }
    const arrows: Record<string, [number, number]> = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
    const step = arrows[e.key];
    if (this.groupIds.length) {
      if ((e.key === "Backspace" || e.key === "Delete") && !command) {
        this.deleteSelected();
        return true;
      }
      if (step && !command) {
        const by = (e.shiftKey ? 10 : 1) * this.scale;
        this.nudge(step[0] * by, step[1] * by);
        return true;
      }
      return false;
    }
    if (e.altKey && !command && e.code === "KeyC") {
      this.cycleInk();
      return true;
    }
    const object = this.selected();
    if (!object) return false;
    if ((e.key === "Backspace" || e.key === "Delete") && !command) {
      this.deleteSelected();
      return true;
    }
    if (command && !e.shiftKey && keyLetter(e) === "d") {
      this.duplicate();
      return true;
    }
    if (command && (e.key === "]" || e.key === "[")) {
      this.shift(object.id, e.key === "]" ? 1 : -1);
      return true;
    }
    if (command && !e.shiftKey && keyLetter(e) === "l") {
      this.setLocked(object.id, !object.locked);
      return true;
    }
    if (command && e.shiftKey && keyLetter(e) === "h") {
      this.setHidden(object.id, !object.hidden);
      return true;
    }
    if (step && !command) {
      const by = (e.shiftKey ? 10 : 1) * this.scale;
      this.nudge(step[0] * by, step[1] * by);
      return true;
    }
    if (object.kind === "text" && e.key === "Enter" && !command) {
      this.editText(object.id);
      return true;
    }
    return false;
  }

}
