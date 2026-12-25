// The numbered boxes of a marking for an agent (`src/overlay/marking.ts`): a mark is two drawings,
// a rectangle and a step marker on its top right corner, which stay one thing to the user. This
// module keeps the two together after every change of the drawings, fits a drawn box to the words
// under it, and says which words lie in a box. It touches no DOM; the engine (`engine.ts`) calls
// it while the surface marks.

import type { AnnotationObject, Color, Point, Rect } from "../lib/annotate";
import { STEP_RING } from "./style";
import type { SnapWord } from "./snap";

type Objects = readonly AnnotationObject[];
type Box = Extract<AnnotationObject, { kind: "rectangle" }>;
type Step = Extract<AnnotationObject, { kind: "step" }>;

/** The most boxes one marking takes; the core refuses a set with more. */
export const MAX_MARKS = 200;
/** The room between a box and the words it stands around, in points. */
const PAD = 5;
/** An edge this close to the words' edge, in line heights, moves onto it. */
const NEAR = 1;
/** How far from a click the nearest text may lie, in points. */
const CLICK_REACH = 40;

/** One mark as the drawings hold it. `id` is its step marker's, under which its note is kept. */
export type Mark = { id: string; box: string; number: number; rect: Rect; badge: Rect; color: Color };

const clamp = (v: number, a: number, b: number) => Math.max(a, Math.min(Math.max(a, b), v));

function corner(rect: Rect, diameter: number, scale: number, area: Rect): Point {
  // The whole disc stays inside the image that is sent, where a cut digit could not be read.
  const r = diameter / 2 + STEP_RING * scale;
  // Half out of the box, so that the disc does not cover the end of the text in it.
  const out = r / 2;
  return {
    x: clamp(rect.x + rect.width + out, area.x + r, area.x + area.width - r),
    y: clamp(rect.y - out, area.y + r, area.y + area.height - r),
  };
}

/**
 * Keeps the two drawings of every mark together: the marker sits on its box's corner in the box's
 * colour and above every other drawing, one that lost its partner goes with it, and the numbers
 * close the gap. `badges` leads from a marker's id to its box's. Answers the same list when nothing had to change.
 */
export function tieMarks(objects: Objects, badges: ReadonlyMap<string, string>, scale: number, area: Rect): Objects {
  if (!badges.size) return objects;
  const byId = new Map(objects.map((o) => [o.id, o]));
  const gone = new Set<string>();
  for (const [badge, box] of badges) {
    if (byId.has(badge) !== byId.has(box)) gone.add(byId.has(badge) ? badge : box);
  }
  const left = gone.size ? objects.filter((o) => !gone.has(o.id)) : objects;
  const order = left
    .filter((o): o is Step => o.kind === "step")
    .sort((a, b) => a.number - b.number)
    .map((o) => o.id);
  let changed = gone.size > 0;
  const next = left.map((o) => {
    if (o.kind !== "step") return o;
    const box = byId.get(badges.get(o.id) ?? "");
    const number = order.indexOf(o.id) + 1;
    if (box?.kind !== "rectangle") {
      if (number === o.number) return o;
      changed = true;
      return { ...o, number };
    }
    const center = corner(box.rect, o.diameter, scale, area);
    const same =
      number === o.number &&
      center.x === o.center.x &&
      center.y === o.center.y &&
      box.stroke.color === o.color &&
      box.hidden === o.hidden &&
      box.locked === o.locked;
    if (same) return o;
    changed = true;
    return { ...o, number, center, color: box.stroke.color, hidden: box.hidden, locked: box.locked };
  });
  const on = (o: AnnotationObject) => badges.has(o.id);
  const first = next.findIndex(on);
  // A box drawn later must not cross out another one's number.
  if (first >= 0 && next.slice(first).some((o) => !on(o))) return [...next.filter((o) => !on(o)), ...next.filter(on)];
  return changed ? next : objects;
}

/** The marks the drawings show, in the order of their numbers. */
export function marksOf(objects: Objects, badges: ReadonlyMap<string, string>, scale: number): Mark[] {
  const boxes = new Map(objects.filter((o): o is Box => o.kind === "rectangle").map((o) => [o.id, o]));
  const marks: Mark[] = [];
  for (const o of objects) {
    const box = o.kind === "step" ? boxes.get(badges.get(o.id) ?? "") : undefined;
    if (o.kind !== "step" || !box || box.hidden) continue;
    const r = o.diameter / 2 + STEP_RING * scale;
    marks.push({
      id: o.id,
      box: box.id,
      number: o.number,
      rect: box.rect,
      badge: { x: o.center.x - r, y: o.center.y - r, width: 2 * r, height: 2 * r },
      color: o.color,
    });
  }
  return marks.sort((a, b) => a.number - b.number);
}

function around(words: readonly SnapWord[]): Rect {
  const x0 = Math.min(...words.map((w) => w.box.x));
  const y0 = Math.min(...words.map((w) => w.box.y));
  const x1 = Math.max(...words.map((w) => w.box.x + w.box.width));
  const y1 = Math.max(...words.map((w) => w.box.y + w.box.height));
  return { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
}

function within(r: Rect, area: Rect): Rect {
  const x0 = clamp(r.x, area.x, area.x + area.width);
  const y0 = clamp(r.y, area.y, area.y + area.height);
  const x1 = clamp(r.x + r.width, area.x, area.x + area.width);
  const y1 = clamp(r.y + r.height, area.y, area.y + area.height);
  return { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
}

const padded = (r: Rect, by: number): Rect => ({ x: r.x - by, y: r.y - by, width: r.width + 2 * by, height: r.height + 2 * by });

const overlap = (a: Rect, b: Rect) =>
  Math.max(0, Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x)) * Math.max(0, Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y));

/** The words a box covers: those with more than half of them in it. */
export const wordsIn = (words: readonly SnapWord[], rect: Rect): SnapWord[] =>
  words.filter((w) => overlap(w.box, rect) > (w.box.width * w.box.height) / 2);

/** A drawn box fitted to the words under it: no covered word is cut, and an edge that lies about
 * a line away from the words moves onto them. An edge further out stays where it was drawn, since
 * the box may be around more than text. */
export function fitBox(rect: Rect, words: readonly SnapWord[], scale: number, area: Rect): Rect {
  const covered = wordsIn(words, rect);
  if (!covered.length) return rect;
  const text = padded(around(covered), PAD * scale);
  const near = NEAR * Math.max(...covered.map((w) => w.line.height));
  /** `out` points away from the words: -1 for the left and the top edge. */
  const edge = (drawn: number, fitted: number, out: 1 | -1) => ((drawn - fitted) * out <= near ? fitted : drawn);
  const x0 = edge(rect.x, text.x, -1);
  const y0 = edge(rect.y, text.y, -1);
  const x1 = edge(rect.x + rect.width, text.x + text.width, 1);
  const y1 = edge(rect.y + rect.height, text.y + text.height, 1);
  return within({ x: x0, y: y0, width: x1 - x0, height: y1 - y0 }, area);
}

/** The box of a click: the text nearest to it, as far as its line runs without a wide gap; `null`
 * where there is none near. */
export function boxAt(p: Point, words: readonly SnapWord[], scale: number, area: Rect): Rect | null {
  const away = (r: Rect) => Math.hypot(Math.max(r.x - p.x, 0, p.x - r.x - r.width), Math.max(r.y - p.y, 0, p.y - r.y - r.height));
  let best: SnapWord | null = null;
  let near = CLICK_REACH * scale;
  for (const word of words) {
    const d = away(word.box);
    if (d < near) {
      best = word;
      near = d;
    }
  }
  if (!best) return null;
  const { lineIndex, run } = best;
  return within(padded(around(words.filter((w) => w.lineIndex === lineIndex && w.run === run)), PAD * scale), area);
}

/** The words in `rect` as one line, for the note's row: a wide gap on a line becomes a comma, and
 * a word that a blur or a pixelation touches is left out, as it is from what is sent. */
export function textIn(rect: Rect, words: readonly SnapWord[], objects: Objects): string {
  const covers = objects.flatMap((o) => ((o.kind === "blur" || o.kind === "pixelate") && !o.hidden ? [o.rect] : []));
  let text = "";
  let last: SnapWord | null = null;
  for (const word of wordsIn(words, rect)) {
    if (covers.some((c) => overlap(c, word.box) > 0)) continue;
    if (last) text += last.lineIndex === word.lineIndex && last.run !== word.run ? ", " : " ";
    text += word.text;
    last = word;
  }
  return text;
}
