// Where the bars, the strip and the size label go around a selection (the overlay prototype's
// `layout` and `placeTips`, DESIGN.md "Annotation bars"). Tools run along the bottom edge and
// actions stand on the right edge, so the hand travels the shortest way from where the drag
// ended. A bar never jumps to the far side of the selection: it moves inside first. The bars, the
// strip and the size label never lie on each other: a covered Blur would hand its press to Copy.

export type Rect = { x: number; y: number; w: number; h: number };
export type Size = { w: number; h: number };

/** 8 px selection to bar and bar to strip (`--gap-selection`), 40 px bars, a 36 px strip. */
const G = 8;
const B = 40;
const S = 36;
/** Distance kept from the screen edge. */
const E = 8;
/** A tooltip's height. */
const TIP = 26;

export type Placement = {
  tSide: "below" | "inside" | "above";
  aSide: "right" | "inside" | "left";
  tools: { x: number; y: number };
  actions: { x: number; y: number };
  strip: { x: number; y: number } | null;
  size: { x: number; y: number };
  toolTips: "above" | "below";
  actionTips: "left" | "right";
};

const clamp = (v: number, a: number, b: number) => Math.max(a, Math.min(b, v));

export const overlaps = (a: Rect, b: Rect) => a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;

/**
 * The place nearest to `want` that lies on none of `taken` and on the screen; `want` itself when it
 * is free, or when there is no such place. A place over `sel` is taken only when no other is left.
 * A part moves sideways rather than up or down, so it stays level with the selection.
 */
export function clear(want: Rect, taken: Rect[], view: Size, sel: Rect): Rect {
  if (!taken.some((t) => overlaps(want, t))) return want;
  const xs = [want.x, ...taken.flatMap((t) => [t.x - G - want.w, t.x + t.w + G])];
  const ys = [want.y, ...taken.flatMap((t) => [t.y - G - want.h, t.y + t.h + G])];
  let best = want;
  let least = Infinity;
  for (const x of xs) {
    for (const y of ys) {
      const r = { ...want, x, y };
      if (x < E || y < E || x + r.w > view.w - E || y + r.h > view.h - E || taken.some((t) => overlaps(r, t))) continue;
      const cost = Math.abs(x - want.x) + 2 * Math.abs(y - want.y) + (overlaps(r, sel) ? view.w + view.h : 0);
      if (cost < least) {
        least = cost;
        best = r;
      }
    }
  }
  return best;
}

/**
 * @param sel the selection in the overlay's points
 * @param view the overlay's size
 * @param tools the tool bar's size; `actions` the action bar's
 * @param strip the strip's size and the centre of the active tool inside the tool bar, if shown
 * @param widestActionTip the widest tooltip of the action bar
 * @param label the size label's size
 */
export function place(
  sel: Rect,
  view: Size,
  tools: Size,
  actions: Size,
  strip: (Size & { center: number }) | null,
  widestActionTip: number,
  label: Size,
): Placement {
  const { w: W, h: H } = view;
  const tw = tools.w;
  const { w: aw, h: ah } = actions;
  const need = G + B + G + S;
  const below = sel.y + sel.h + need + E <= H;
  const right = sel.x + sel.w + G + aw + E <= W;
  const tSide = below ? "below" : sel.h >= need + G ? "inside" : sel.y - need - E >= 0 ? "above" : "inside";
  let aSide: Placement["aSide"] = right ? "right" : sel.w >= aw + 2 * G ? "inside" : sel.x - G - aw - E >= 0 ? "left" : "inside";
  let ax = aSide === "right" ? sel.x + sel.w + G : aSide === "left" ? sel.x - G - aw : sel.x + sel.w - G - aw;
  let ay = tSide === "above" ? sel.y : aSide === "inside" ? sel.y + sel.h - G - ah : sel.y + sel.h - ah;
  ay = clamp(ay, E, H - E - ah);
  const tRight = tSide === "inside" ? (aSide === "inside" ? ax - G : sel.x + sel.w - G) : sel.x + sel.w;
  const tx = clamp(tRight - tw, E, W - E - tw);
  const ty = tSide === "below" ? sel.y + sel.h + G : tSide === "above" ? sel.y - G - B : sel.y + sel.h - G - B;

  let stripAt: Placement["strip"] = null;
  const sy = tSide === "below" ? ty + B + G : ty - G - S;
  if (strip) {
    const cx = tx + strip.center;
    stripAt = { x: clamp(clamp(cx - strip.w / 2, tx, tx + tw - strip.w), E, W - E - strip.w), y: sy };
  }

  // The strip's row is kept free even while it is closed, so choosing a tool moves no other bar
  // under the pointer.
  const gx = Math.min(tx, stripAt?.x ?? tx);
  const gr = Math.max(tx + tw, stripAt && strip ? stripAt.x + strip.w : 0);
  const group = { x: gx, y: Math.min(ty, sy), w: gr - gx, h: B + G + S };
  const free = clear({ x: ax, y: ay, w: aw, h: ah }, [group], view, sel);
  if (free.x !== ax) {
    ax = free.x;
    aSide = ax >= sel.x + sel.w ? "right" : ax + aw <= sel.x ? "left" : "inside";
  }
  ay = free.y;

  const labelAt = (x: number, y: number): Rect => ({ x: clamp(x, 0, W - E - label.w), y, w: label.w, h: label.h });
  const bars = [group, { x: ax, y: ay, w: aw, h: ah }];
  const above = labelAt(sel.x, sel.y - 6 - 24);
  const within = labelAt(sel.x + 6, sel.y + 6);
  const under = labelAt(sel.x, sel.y + sel.h + 6);
  const top = above.y >= E;
  const size =
    [top ? above : within, within, under].find((r) => r.y + r.h + E <= H && !bars.some((bar) => overlaps(r, bar))) ??
    clear(top ? above : within, bars, view, sel);

  // Tool tips open on the side away from the strip, and on the strip's side only at the screen
  // edge. Action tips open outward, over the dim, and inward only at the screen edge.
  const room = TIP + 8 + E;
  const pref = tSide === "below" ? "above" : "below";
  const fits = { above: ty - room >= 0, below: ty + B + room <= H };
  const toolTips = fits[pref] ? pref : pref === "above" ? "below" : "above";
  const fitsRight = ax + aw + 8 + widestActionTip + E <= W;
  const fitsLeft = ax - 8 - widestActionTip - E >= 0;
  const actionTips = aSide === "left" ? (fitsLeft ? "left" : "right") : fitsRight ? "right" : "left";

  return {
    tSide,
    aSide,
    tools: { x: Math.round(tx), y: Math.round(ty) },
    actions: { x: Math.round(ax), y: Math.round(ay) },
    strip: stripAt && { x: Math.round(stripAt.x), y: Math.round(stripAt.y) },
    size: { x: Math.round(size.x), y: Math.round(size.y) },
    toolTips,
    actionTips,
  };
}

/** Where the scrolling capture's parts go. */
export type ScrollPlacement = {
  /** The strip with the result beside the selection, where the action bar stood. */
  strip: { x: number; y: number };
  side: "right" | "left" | "inside";
  /** The bar with the status, Auto, Done and Cancel, where the tool bar stood. */
  bar: { x: number; y: number; w: number };
  barSide: "below" | "above" | "inside";
};

/**
 * The scrolling capture's strip goes where the action bar would (right of the selection, left of
 * it near the right edge), and its bar where the tool bar would, spanning the selection and the
 * strip beside it but never narrower than `barMin`. Both stay off the selection while there is
 * room, since the selection lets the pointer through to the app under it.
 */
export function placeScroll(sel: Rect, view: Size, strip: Size, barMin: number): ScrollPlacement {
  const { w: W, h: H } = view;
  const right = sel.x + sel.w + G + strip.w + E <= W;
  const left = sel.x - G - strip.w - E >= 0;
  const side = right ? "right" : left ? "left" : "inside";
  const sx = side === "right" ? sel.x + sel.w + G : side === "left" ? sel.x - G - strip.w : sel.x + sel.w - G - strip.w;
  const sy = clamp(sel.y, E, H - E - strip.h);
  const x0 = side === "left" ? sx : sel.x;
  const x1 = side === "right" ? sx + strip.w : sel.x + sel.w;
  const bw = Math.min(W - 2 * E, Math.max(barMin, x1 - x0));
  const bx = clamp(x0, E, W - E - bw);
  const below = sel.y + sel.h + G + B + E <= H;
  const above = sel.y - G - B - E >= 0;
  const barSide = below ? "below" : above ? "above" : "inside";
  const by = barSide === "below" ? sel.y + sel.h + G : barSide === "above" ? sel.y - G - B : sel.y + sel.h - G - B;
  return {
    strip: { x: Math.round(sx), y: Math.round(sy) },
    side,
    bar: { x: Math.round(bx), y: Math.round(by), w: Math.round(bw) },
    barSide,
  };
}

/** The loupe (148 × 192, or the colour picker's card at its own `size`) sits 20 px right of and
 * below the pointer and flips to the other side near an edge. A card too wide or too tall for
 * either side (the picker's 306 px comparison on a narrow display) stays 8 px inside the screen. */
export function placeLoupe(x: number, y: number, view: Size, size: Size = { w: 148, h: 192 }): { x: number; y: number } {
  const { w, h } = size;
  let lx = x + 20;
  let ly = y + 20;
  if (lx + w > view.w - 8) lx = x - 20 - w;
  if (lx < 8) lx = Math.max(8, Math.min(view.w - 8 - w, x + 20));
  if (ly + h > view.h - 8) ly = y - 20 - h;
  if (ly < 8) ly = Math.max(8, Math.min(view.h - 8 - h, y - h / 2));
  return { x: Math.round(lx), y: Math.round(ly) };
}

/** Where a card about the selection goes: beside it, right first, else inside its top right
 * corner, always whole on the screen. The action bar stands on the right edge, so the card
 * leaves room for it. */
export function besideSelection(sel: Rect, view: Size, card: Size): { x: number; y: number } {
  const past = G + B + G;
  const right = sel.x + sel.w + past;
  const left = sel.x - past - card.w;
  const x = right + card.w <= view.w - E ? right : left >= E ? left : sel.x + sel.w - card.w - past;
  return { x: Math.round(clamp(x, E, Math.max(E, view.w - E - card.w))), y: Math.round(clamp(sel.y, E, Math.max(E, view.h - E - card.h))) };
}
