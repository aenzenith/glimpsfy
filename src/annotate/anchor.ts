// Moving drawings between images: cutting a document to its crop, and carrying the drawings of an
// older capture to the same place in a newer one (Retake). Pure functions, no canvas.

import type { AnnotationDocument, AnnotationObject, Point, Rect } from "../lib/annotate";
import { exportArea } from "./compose";
import { frameOf, moved, type TextSize } from "./geometry";
import { sourceBox } from "./magnify";
import { isRedaction, type PixelRect } from "./redact";

/**
 * The document cut to what its export shows: the image is `area` of the old one and every
 * drawing moved with it. A magnifier may look at a spot outside the crop, which it needs to stay
 * editable; the area then holds that spot too, and the crop stays in the document.
 */
export function cutToCrop(doc: AnnotationDocument): { document: AnnotationDocument; area: PixelRect } | null {
  const crop = exportArea(doc);
  if (!crop) return null;
  let [x0, y0, x1, y1] = [crop.x, crop.y, crop.x + crop.width, crop.y + crop.height];
  for (const o of doc.objects) {
    if (o.kind !== "magnify") continue;
    const box = sourceBox(o);
    x0 = Math.min(x0, Math.max(0, Math.floor(box.x)));
    y0 = Math.min(y0, Math.max(0, Math.floor(box.y)));
    x1 = Math.max(x1, Math.min(doc.image.width, Math.ceil(box.x + box.width)));
    y1 = Math.max(y1, Math.min(doc.image.height, Math.ceil(box.y + box.height)));
  }
  const area = { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
  const same = area.width === crop.width && area.height === crop.height;
  const objects = doc.objects
    .filter((o) => o.kind !== "crop" || !same)
    .map((o) => moved(o.kind === "crop" ? { ...o, rect: { ...crop } } : o, -area.x, -area.y));
  return { document: { ...doc, image: { width: area.width, height: area.height }, objects }, area };
}

/** The document cut to its export area alone, which is what a retake compares: what the magnifier
 * sees outside the crop is not in the new capture either. */
export function cutToExport(doc: AnnotationDocument): { document: AnnotationDocument; area: PixelRect } | null {
  const area = exportArea(doc);
  if (!area) return null;
  // A redaction outside the crop hides nothing that is exported, and the user could not see what
  // the review asks about.
  const inside = (r: Rect) => overlap(r, area) > 0;
  const objects = doc.objects.filter((o) => o.kind !== "crop" && (!isRedaction(o) || inside(o.rect))).map((o) => moved(o, -area.x, -area.y));
  return { document: { ...doc, image: { width: area.width, height: area.height }, objects }, area };
}

// ------------------------------------------------------------------------- matching the words
//
// Everything below works in points, so a capture from a Retina display matches one from an
// ordinary display. A word of the old image is paired with the same word of the new one; a word
// that occurs more than once is told apart by the words around it, which moved the same way.

export type Word = { text: string; bounds: Rect };

export type Pair = {
  old: Word;
  now: Word;
  /** How far the word moved, in points, measured at its left edge and its middle line. */
  dx: number;
  dy: number;
  /** No other place in the new image is nearly as likely. */
  sure: boolean;
};

/** How many of a word's neighbours vote on where it went. */
const VOTERS = 10;
/** Two moves this close, in points, are the same move: a text's box differs by about this much
 * between two readings of the same pixels. */
const SAME = 5;

const mid = (r: Rect): Point => ({ x: r.x + r.width / 2, y: r.y + r.height / 2 });
const right = (r: Rect) => r.x + r.width;
const bottom = (r: Rect) => r.y + r.height;
const distance = (a: Point, b: Point) => Math.hypot(a.x - b.x, a.y - b.y);

/** The distance from `p` to the nearest point of `r`; 0 inside it. */
function reach(r: Rect, p: Point): number {
  return Math.hypot(Math.max(r.x - p.x, 0, p.x - right(r)), Math.max(r.y - p.y, 0, p.y - bottom(r)));
}

function overlap(a: Rect, b: Rect): number {
  const w = Math.min(right(a), right(b)) - Math.max(a.x, b.x);
  const h = Math.min(bottom(a), bottom(b)) - Math.max(a.y, b.y);
  return w > 0 && h > 0 ? w * h : 0;
}

const coverage = (word: Rect, by: Rect) => overlap(word, by) / Math.max(word.width * word.height, 1e-6);

function union(rects: readonly Rect[]): Rect {
  const x = Math.min(...rects.map((r) => r.x));
  const y = Math.min(...rects.map((r) => r.y));
  return { x, y, width: Math.max(...rects.map(right)) - x, height: Math.max(...rects.map(bottom)) - y };
}

/** A word as it is compared: without case, without the marks around it and, in a word with digits
 * (a key, a number), without the marks in it. Text recognition reads all of these differently
 * from one capture to the next. */
export function plain(text: string): string {
  const folded = text.normalize("NFKC").toLowerCase();
  const bare = folded.replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, "");
  return (/\p{N}/u.test(bare) && /\p{L}/u.test(bare) ? bare.replace(/[^\p{L}\p{N}]+/gu, "") : bare) || folded.trim();
}

const move = (a: Word, b: Word): Point => ({ x: b.bounds.x - a.bounds.x, y: mid(b.bounds).y - mid(a.bounds).y });

/** Pairs the words of two readings. */
export function matchWords(old: readonly Word[], now: readonly Word[]): Pair[] {
  const places = new Map<string, number[]>();
  now.forEach((w, i) => {
    const key = plain(w.text);
    if (key) places.set(key, [...(places.get(key) ?? []), i]);
  });
  const keys = old.map((w) => plain(w.text));
  const centers = old.map((w) => mid(w.bounds));
  type Candidate = { a: number; b: number; score: number; sure: boolean };
  const candidates: Candidate[] = [];
  old.forEach((word, a) => {
    const targets = places.get(keys[a]);
    if (!targets) return;
    // The nearest words that exist in the new image at all; a changed neighbour has no vote.
    const voters = old
      .map((_, i) => i)
      .filter((i) => i !== a && places.has(keys[i]))
      .sort((i, j) => distance(centers[i], centers[a]) - distance(centers[j], centers[a]))
      .slice(0, VOTERS);
    const scored = targets.map((b) => {
      const d = move(word, now[b]);
      let votes = 0;
      for (const i of voters) {
        const agrees = (places.get(keys[i]) ?? []).some((j) => {
          if (j === b) return false;
          const e = move(old[i], now[j]);
          return Math.abs(e.x - d.x) <= SAME && Math.abs(e.y - d.y) <= SAME;
        });
        if (agrees) votes++;
      }
      return { b, d, score: voters.length ? votes / voters.length : 0 };
    });
    const best = Math.max(...scored.map((s) => s.score));
    for (const s of scored) {
      const rival = Math.max(0, ...scored.filter((o) => o.b !== s.b).map((o) => o.score));
      // A repeated word needs neighbours that clearly prefer one place. A word that occurs once
      // on each side can only be itself, unless it is so short that a stray mark reads like it.
      const once = scored.length === 1 && keys.filter((k) => k === keys[a]).length === 1;
      const sure = once ? s.score >= 0.2 || keys[a].length >= 4 : s.score === best && s.score >= 0.4 && s.score - rival >= 0.2;
      candidates.push({ a, b: s.b, score: s.score + (once ? 1 : 0), sure });
    }
  });
  // The best supported pairs first; each word is used once. Equal votes prefer the shorter way.
  const way = (c: Candidate) => {
    const d = move(old[c.a], now[c.b]);
    return Math.hypot(d.x, d.y);
  };
  candidates.sort((x, y) => y.score - x.score || way(x) - way(y));
  const usedOld = new Set<number>();
  const usedNow = new Set<number>();
  const pairs: Pair[] = [];
  for (const c of candidates) {
    if (usedOld.has(c.a) || usedNow.has(c.b)) continue;
    // Without one neighbour that moved along, a repeated word is a guess.
    if (c.score <= 0) continue;
    usedOld.add(c.a);
    usedNow.add(c.b);
    const d = move(old[c.a], now[c.b]);
    pairs.push({ old: old[c.a], now: now[c.b], dx: d.x, dy: d.y, sure: c.sure });
  }
  return pairs;
}

// ------------------------------------------------------------------------- moving the drawings

/** Why a drawing is where it is, which the review says in a sentence. */
export type Outcome =
  /** It moved with the words it marks; `dx`, `dy` in points. */
  | { state: "placed"; how: "word" | "resized" | "between"; dx: number; dy: number }
  /** Its word is not in the new image, or a redaction's place is not certain. */
  | { state: "lost"; why: "word" | "unsure" | "outside" }
  /** The user put it there. */
  | { state: "manual" };

/** One row of the review: a drawing, with the step marker or the text that belongs to it. */
export type Carried = {
  id: string;
  /** The old objects, in the old image's pixels. */
  old: AnnotationObject[];
  /** The objects in the new image's pixels. For a lost drawing this is only a guess to start
   * from; it is not part of the result until the user places it. */
  now: AnnotationObject[];
  /** The words it marks, as they were read. */
  label: string;
  redaction: boolean;
  outcome: Outcome;
};

/** One of the two images: its words in pixels, its size in pixels and its pixels per point. */
export type Reading = { words: readonly Word[]; width: number; height: number; scale: number };

/** Up to here, in points, a word is what an arrow, a number or a note points at. */
const NEAR = 48;
/** Words up to here, in points, say how the empty place between them moved. */
const FAR = 480;

/** Words up to here, in points, may vouch for a redaction. */
const REDACTION_NEAR = 220;
/** The witnesses of a redaction must have moved this much alike, in points: a line set in another
 * font shifts by a few, which already lets the edge of a letter out. */
const HELD = 3;

function scaledRect(r: Rect, k: number): Rect {
  return { x: r.x * k, y: r.y * k, width: r.width * k, height: r.height * k };
}

/** The object with every coordinate and length `k` times as large. */
export function scaled(o: AnnotationObject, k: number): AnnotationObject {
  if (k === 1) return o;
  const at = (p: Point) => ({ x: p.x * k, y: p.y * k });
  switch (o.kind) {
    case "arrow":
    case "line":
      return { ...o, from: at(o.from), to: at(o.to), stroke: { ...o.stroke, width: o.stroke.width * k } };
    case "rectangle":
    case "ellipse":
      return { ...o, rect: scaledRect(o.rect, k), stroke: { ...o.stroke, width: o.stroke.width * k } };
    case "pen":
      return { ...o, points: o.points.map(at), stroke: { ...o.stroke, width: o.stroke.width * k } };
    case "highlighter":
      return { ...o, points: o.points.map(at), width: o.width * k };
    case "text":
      return { ...o, origin: at(o.origin), fontSize: o.fontSize * k, maxWidth: o.maxWidth === null ? null : o.maxWidth * k };
    case "step":
      return { ...o, center: at(o.center), diameter: o.diameter * k };
    case "magnify":
      return { ...o, source: at(o.source), at: at(o.at), radius: o.radius * k };
    default:
      return { ...o, rect: scaledRect(o.rect, k) };
  }
}

const isBox = (o: AnnotationObject) => o.kind === "rectangle" || o.kind === "ellipse" || o.kind === "spotlight" || isRedaction(o);

/** The drawings that go together: a number on a frame's corner, a note at an arrow's tail. The
 * first object of a group is the one that is looked up. */
function groups(objects: readonly AnnotationObject[], size: TextSize): AnnotationObject[][] {
  const out: AnnotationObject[][] = [];
  const attached = new Set<string>();
  const extra = new Map<string, AnnotationObject[]>();
  for (const o of objects) {
    let host: AnnotationObject | undefined;
    if (o.kind === "step") {
      host = objects.find((h) => {
        if (h.kind !== "rectangle" && h.kind !== "ellipse" && h.kind !== "arrow") return false;
        if (h.kind === "arrow") return distance(h.from, o.center) <= o.diameter * 0.8;
        const r = h.rect;
        const inside = o.center.x > r.x + o.diameter && o.center.y > r.y + o.diameter && o.center.x < right(r) - o.diameter && o.center.y < bottom(r) - o.diameter;
        return !inside && reach(r, o.center) <= o.diameter * 0.8;
      });
    } else if (o.kind === "text") {
      const box = frameOf(o, size);
      host = objects.find((h) => h.kind === "arrow" && reach(box, h.from) <= Math.max(o.fontSize, 12));
    }
    if (!host || attached.has(host.id)) continue;
    attached.add(o.id);
    extra.set(host.id, [...(extra.get(host.id) ?? []), o]);
  }
  for (const o of objects) if (!attached.has(o.id)) out.push([o, ...(extra.get(o.id) ?? [])]);
  return out;
}

/** The spot a drawing means: an arrow's tip, a number's middle, a frame's middle. */
function focus(o: AnnotationObject, size: TextSize): Point {
  if (o.kind === "arrow" || o.kind === "line") return o.to;
  if (o.kind === "magnify") return o.source;
  return mid(frameOf(o, size));
}

/** The words a drawing marks: those under a frame, a marker or a loupe, else the nearest one. */
function marks(o: AnnotationObject, words: readonly Word[], size: TextSize): Word[] {
  if (isBox(o) || o.kind === "highlighter" || o.kind === "magnify" || o.kind === "pen") {
    const frame = o.kind === "highlighter" ? grow(frameOf(o, size), o.width / 2) : frameOf(o, size);
    const under = words.filter((w) => coverage(w.bounds, frame) >= (isRedaction(o) ? 0.1 : 0.5));
    if (under.length || isRedaction(o)) return under;
  }
  const p = focus(o, size);
  const near = words
    .map((word) => ({ word, d: reach(word.bounds, p) }))
    .filter((n) => n.d <= NEAR)
    .sort((a, b) => a.d - b.d);
  return near.length ? [near[0].word] : [];
}

const grow = (r: Rect, by: number): Rect => ({ x: r.x - by, y: r.y - by, width: r.width + 2 * by, height: r.height + 2 * by });

const agree = (pairs: readonly Pair[], within = SAME) =>
  pairs.every((p) => Math.abs(p.dx - pairs[0].dx) <= within && Math.abs(p.dy - pairs[0].dy) <= within);

function middle(values: number[]): number {
  const v = [...values].sort((a, b) => a - b);
  const n = v.length >> 1;
  return v.length % 2 ? v[n] : (v[n - 1] + v[n]) / 2;
}

type Shift = { rect: Rect | null; dx: number; dy: number; how: "word" | "resized" | "between" };

/** Where a drawing between words went: in proportion to the two nearest ones that are certain. */
function between(p: Point, pairs: readonly Pair[]): Shift | null {
  const near = pairs
    .filter((q) => q.sure)
    .map((q) => ({ q, d: reach(q.old.bounds, p) }))
    .filter((n) => n.d <= FAR)
    .sort((a, b) => a.d - b.d);
  if (near.length < 2) return null;
  const [a, b] = near;
  const share = a.d + b.d > 0 ? b.d / (a.d + b.d) : 1;
  return { rect: null, dx: a.q.dx * share + b.q.dx * (1 - share), dy: a.q.dy * share + b.q.dy * (1 - share), how: "between" };
}

/** A drawing that is no redaction. */
function place(o: AnnotationObject, marked: readonly Word[], pairs: readonly Pair[], size: TextSize): Shift | null {
  if (marked.length === 0) return between(focus(o, size), pairs);
  const found = marked.map((w) => pairs.find((p) => p.old === w)).filter((p): p is Pair => !!p);
  // A frame around several words holds on to the ones that are left; a mark on one word needs it.
  if (found.length === 0 || found.length < marked.length / 2) return null;
  const dx = middle(found.map((p) => p.dx));
  const dy = middle(found.map((p) => p.dy));
  if (!isBox(o) || found.length < marked.length) return { rect: null, dx, dy, how: "word" };
  const before = union(found.map((p) => p.old.bounds));
  const after = union(found.map((p) => p.now.bounds));
  const changed = Math.abs(after.width - before.width) > SAME || Math.abs(after.height - before.height) > SAME;
  if (!changed) return { rect: null, dx, dy, how: "word" };
  // The words were set anew; the frame keeps its distance from them on every side.
  const f = frameOf(o, size);
  const x = after.x - (before.x - f.x);
  const y = after.y - (before.y - f.y);
  const rect = {
    x,
    y,
    width: right(after) + (right(f) - right(before)) - x,
    height: bottom(after) + (bottom(f) - bottom(before)) - y,
  };
  return rect.width > 4 && rect.height > 4 ? { rect, dx: mid(rect).x - mid(f).x, dy: mid(rect).y - mid(f).y, how: "resized" } : null;
}

/**
 * A redaction's place, or `null` whenever anything speaks against it: a redaction in the wrong
 * place shows what the user hid, so a doubt goes to the user.
 *
 * The place is certain only when words on two opposite sides moved by the same distance, which
 * holds what lies between them; when every hidden word that is still there moved with them; and
 * when nothing new lies half under the moved area or right beside it, where a longer list or a
 * longer secret would stick out.
 */
function placeRedaction(rect: Rect, hidden: readonly Word[], before: readonly Word[], pairs: readonly Pair[], now: Reading): Shift | null {
  // Text recognition read nothing under it, so nothing can tell whether what it hides has grown.
  if (hidden.length === 0) return null;
  const around = pairs.filter((p) => p.sure && coverage(p.old.bounds, rect) < 0.1);
  const c = mid(rect);
  const inRow = (r: Rect) => Math.min(bottom(r), bottom(rect)) - Math.max(r.y, rect.y) > Math.min(r.height, rect.height) * 0.3;
  const inColumn = (r: Rect) => Math.min(right(r), right(rect)) - Math.max(r.x, rect.x) > Math.min(r.width, rect.width) * 0.2;
  const nearest = (side: (r: Rect) => boolean) =>
    around
      .filter((p) => side(p.old.bounds))
      .map((p) => ({ p, d: reach(rect, mid(p.old.bounds)) }))
      .filter((n) => n.d <= REDACTION_NEAR)
      .sort((a, b) => a.d - b.d)
      .slice(0, 2)
      .map((n) => n.p);
  const above = nearest((r) => bottom(r) <= rect.y + 2 && inColumn(r));
  const below = nearest((r) => r.y >= bottom(rect) - 2 && inColumn(r));
  const left = nearest((r) => right(r) <= rect.x + 2 && inRow(r));
  const beside = nearest((r) => r.x >= right(rect) - 2 && inRow(r));

  const known = hidden.map((w) => pairs.find((p) => p.old === w));
  const kept = known.filter((p): p is Pair => !!p && p.sure);
  // Every hidden word is still there and certain: they hold the place themselves, with one more
  // word from outside, because a list of equal secrets reads the same in every row.
  const byThemselves = kept.length === hidden.length;
  const pinned = (above.length > 0 && below.length > 0 ? [...above, ...below] : null) ?? (left.length > 0 && beside.length > 0 ? [...left, ...beside] : null);
  const outside = [...left, ...beside, ...above, ...below];
  let witnesses = pinned ?? (byThemselves && outside.length > 0 ? outside : null);
  if (!witnesses) return null;
  if (byThemselves && !agree([...witnesses, ...kept], HELD)) {
    // Something new was set between two blocks, and only one of them moved. The hidden words say
    // which block is theirs, and two words of it have to say the same. Text set in another size
    // is another case: there every word moved on its own.
    const resized = kept.some((p) => Math.abs(p.now.bounds.width - p.old.bounds.width) > 1.5);
    witnesses = outside.filter((p) => agree([kept[0], p], HELD));
    if (resized || witnesses.length < 2) return null;
  }
  const all = [...witnesses, ...kept];
  if (!agree(all, HELD)) return null;
  // A hidden word that went somewhere else is still a secret, in a place nobody covers.
  if (known.some((p) => p && !p.sure && (Math.abs(p.dx - all[0].dx) > SAME || Math.abs(p.dy - all[0].dy) > SAME))) return null;

  // The area covers every place a witness names, so the last points of doubt stay hidden.
  let next: Rect = union(all.map((p) => ({ ...rect, x: rect.x + p.dx, y: rect.y + p.dy })));
  if (next.x < -1 || next.y < -1 || right(next) > now.width / now.scale + 1 || bottom(next) > now.height / now.scale + 1) return null;
  const line = Math.max(8, middle([...hidden, ...around.map((p) => p.old)].map((w) => w.bounds.height)));
  const partners = new Set(pairs.map((p) => p.now));
  const matched = new Set(pairs.map((p) => p.old));
  // With the hidden words found, a word of the same size where an unmatched one stood before is
  // that one, read differently this time or changed, and was never hidden. Only a changed
  // secret has to fear it.
  const { dx, dy } = all[0];
  const stood = (w: Word) =>
    byThemselves &&
    before.some((o) => {
      if (matched.has(o) || coverage(o.bounds, rect) > 0) return false;
      const near = (a: number, b: number) => Math.abs(a - b) <= SAME;
      return near(o.bounds.x + dx, w.bounds.x) && near(right(o.bounds) + dx, right(w.bounds)) && near(mid(o.bounds).y + dy, mid(w.bounds).y);
    });
  const fresh = now.words.filter((w) => !partners.has(w) && !stood(w));
  for (const w of now.words) {
    const share = coverage(w.bounds, next);
    if (share === 0) continue;
    const pair = pairs.find((p) => p.now === w);
    if (pair && coverage(pair.old.bounds, rect) < 0.1 && share < 0.35) continue;
    // The reading's boxes are a little loose; the area grows over that, and over no more. Text
    // that is not the old text and reaches past the area is a longer secret.
    const grown = union([next, w.bounds]);
    const slack = pair ? line * 0.4 : 1;
    if (grown.width - next.width > slack || grown.height - next.height > slack) return null;
    if (pair && coverage(pair.old.bounds, rect) < 0.1) return null;
    next = grown;
  }
  // A changed secret must be there with as many words as before; fewer mean that the rest of it
  // went on somewhere else, such as on the next line.
  if (!byThemselves && now.words.filter((w) => coverage(w.bounds, next) >= 0.85).length < hidden.length) return null;
  // Something new right beside the area: a row more, or a secret that grew past it.
  const rim = { x: next.x - line * 1.2, y: next.y - line * 2.4, width: next.width + line * 2.4, height: next.height + line * 4.8 };
  if (fresh.some((w) => coverage(w.bounds, next) < 0.85 && overlap(w.bounds, rim) > 0)) return null;
  // The same words elsewhere in the new image would be the secret, shown.
  const secrets = new Set(hidden.map((w) => plain(w.text)).filter((k) => k.length >= 4));
  const visible = new Set(around.map((p) => plain(p.old.text)));
  if (fresh.some((w) => secrets.has(plain(w.text)) && !visible.has(plain(w.text)) && coverage(w.bounds, next) < 0.85)) return null;
  return { rect: next, dx: mid(next).x - c.x, dy: mid(next).y - c.y, how: "word" };
}

/** The mark's words as the list names them, short enough for one line. */
function labelOf(marked: readonly Word[]): string {
  const text = marked.map((w) => w.text).join(" ").replace(/\s+/g, " ").trim();
  return text.length > 34 ? `${text.slice(0, 33).trimEnd()}…` : text;
}

/** Text recognition sometimes cuts one long word in two whose boxes overlap ("sk_test." and
 * "_4eC39HPd9"), in one capture and not in the next. Put together again they read alike. */
function joined(words: readonly Word[]): Word[] {
  const out: Word[] = [];
  const inOrder = [...words].sort((a, b) => a.bounds.x - b.bounds.x);
  for (const w of inOrder) {
    const h = w.bounds.height;
    const at = out.findIndex((o) => {
      const over = right(o.bounds) - w.bounds.x;
      return over > h * 0.15 && over < Math.min(o.bounds.width, w.bounds.width) * 0.5 && Math.abs(mid(o.bounds).y - mid(w.bounds).y) < h * 0.35;
    });
    if (at < 0) out.push(w);
    else out[at] = { text: out[at].text + w.text, bounds: union([out[at].bounds, w.bounds]) };
  }
  return out;
}

/** The words of the line a word stands in, close enough to be one label ("Create key"). */
function phrase(word: Word, words: readonly Word[]): Word[] {
  const line = words.filter((w) => Math.abs(mid(w.bounds).y - mid(word.bounds).y) < word.bounds.height * 0.5).sort((a, b) => a.bounds.x - b.bounds.x);
  const at = line.indexOf(word);
  let [from, to] = [at, at];
  const near = (a: Word, b: Word) => b.bounds.x - right(a.bounds) < word.bounds.height * 0.7;
  while (from > 0 && at - from < 3 && near(line[from - 1], line[from])) from--;
  while (to < line.length - 1 && to - at < 3 && near(line[to], line[to + 1])) to++;
  return line.slice(from, to + 1);
}

/**
 * Carries the drawings of `doc` (cut to its export, `cutToExport`) from the old image to the new
 * one. `size` measures a text object, in the document's pixels.
 */
export function carry(doc: AnnotationDocument, old: Reading, now: Reading, size: TextSize): Carried[] {
  const points = (r: Reading): Word[] =>
    r.words.filter((w) => plain(w.text) !== "").map((w) => ({ text: w.text, bounds: scaledRect(w.bounds, 1 / r.scale) }));
  const before = joined(points(old));
  const after = joined(points(now));
  const pairs = matchWords(before, after);
  const here: Reading = { ...now, words: after };
  const measure: TextSize = (o) => {
    const s = size(scaled(o, old.scale) as typeof o);
    return { width: s.width / old.scale, height: s.height / old.scale };
  };
  const visible = doc.objects.filter((o) => o.kind !== "crop");
  const inPoints = visible.map((o) => scaled(o, 1 / old.scale));
  const own = new Map(visible.map((o) => [o.id, o]));
  const secrets = inPoints.filter(isRedaction).map((o) => o.rect);
  // A label is written out in the list, so no word that a redaction hides may be in it.
  const shown = (words: readonly Word[]) => words.filter((w) => !secrets.some((r) => coverage(w.bounds, r) > 0.05));
  return groups(inPoints, measure).map((group): Carried => {
    const [main] = group;
    const redaction = isRedaction(main);
    const marked = marks(main, before, measure);
    const shift = isRedaction(main) ? placeRedaction(main.rect, marked, before, pairs, here) : place(main, marked, pairs, measure);
    const label = redaction ? "" : labelOf(shown(marked.length === 1 ? phrase(marked[0], before) : marked));
    const base = { id: main.id, old: group.map((o) => own.get(o.id) as AnnotationObject), label, redaction };
    const guess = () => {
      const near = between(focus(main, measure), pairs);
      return group.map((o) => scaled(near ? moved(o, near.dx, near.dy) : o, now.scale));
    };
    if (!shift) return { ...base, now: guess(), outcome: { state: "lost", why: redaction || marked.length === 0 ? "unsure" : "word" } };
    const objects = group.map((o) => {
      if (o === main && shift.rect && "rect" in o) return { ...o, rect: shift.rect } as AnnotationObject;
      if (o.kind === "step" && shift.rect && "rect" in main) {
        // The number keeps to the corner of the frame it sits on.
        const from = main.rect;
        const x = o.center.x > mid(from).x ? right(shift.rect) - right(from) : shift.rect.x - from.x;
        const y = o.center.y > mid(from).y ? bottom(shift.rect) - bottom(from) : shift.rect.y - from.y;
        return moved(o, x, y);
      }
      return moved(o, shift.dx, shift.dy);
    });
    const p = focus(objects[0], measure);
    const outside = p.x < 0 || p.y < 0 || p.x > now.width / now.scale || p.y > now.height / now.scale;
    if (outside) return { ...base, now: guess(), outcome: { state: "lost", why: "outside" } };
    return { ...base, now: objects.map((o) => scaled(o, now.scale)), outcome: { state: "placed", how: shift.how, dx: shift.dx, dy: shift.dy } };
  });
}

/** Whether nothing may leave yet: a redaction whose place is not certain waits for the user. There
 * is no setting that turns this off. */
export function locked(carried: readonly Carried[]): boolean {
  return carried.some((c) => c.redaction && c.outcome.state === "lost");
}

/** The least width and height, in points, that hides a line of text. */
const LEAST = 6;

/** Whether a redaction at `rect` covers something of an image: a flat or an outside one would open
 * the lock and hide nothing. */
export function covers(rect: Rect, now: { width: number; height: number; scale: number }): boolean {
  const width = Math.min(right(rect), now.width) - Math.max(rect.x, 0);
  const height = Math.min(bottom(rect), now.height) - Math.max(rect.y, 0);
  return width >= LEAST * now.scale && height >= LEAST * now.scale;
}

/** The new image's objects as they stand, a lost drawing left out: what the review shows. */
export function standing(doc: AnnotationDocument, carried: readonly Carried[]): AnnotationObject[] {
  const placed = new Map(carried.filter((c) => c.outcome.state !== "lost").flatMap((c) => c.now.map((o) => [o.id, o] as const)));
  return doc.objects.map((o) => placed.get(o.id)).filter((o): o is AnnotationObject => !!o);
}

/** The new image's document: the drawings that have a place, in their old stacking order. */
export function carriedDocument(doc: AnnotationDocument, carried: readonly Carried[], now: { width: number; height: number; scale: number }): AnnotationDocument {
  if (locked(carried)) throw new Error("a redaction has no place yet");
  for (const c of carried) {
    // One the user placed by hand must hide something. One that was drawn that thin before is as it was.
    if (!c.redaction || c.outcome.state !== "manual") continue;
    if (!c.now.some((o) => isRedaction(o) && covers(o.rect, now))) throw new Error("a redaction hides nothing where it was placed");
  }
  return { ...doc, image: { width: now.width, height: now.height }, scale: now.scale, objects: standing(doc, carried) };
}
