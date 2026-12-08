// Where the text layer's chips go: each chip keeps its own spot unless something already stands
// there (the page's bars, a chip placed before it) or the spot leaves the layer, and then moves to
// the free spot nearest to it.

export type Box = { left: number; top: number; right: number; bottom: number };

/** Room kept between a chip and whatever it moved away from. */
const GAP = 8;

const hits = (a: Box, b: Box) => a.left < b.right + GAP && a.right + GAP > b.left && a.top < b.bottom + GAP && a.bottom + GAP > b.top;

/**
 * The spot for a chip whose own spot is `home`: `home` itself when it stays inside `bounds` and
 * clear of every box of `taken`, otherwise the nearest spot that does. On each axis the nearest
 * free spot either keeps `home`'s coordinate, as far as `bounds` allow, or touches a box of
 * `taken`, so only those are tried. When no spot is free (a layer too small for the chip), the
 * chip stays at `home`.
 */
export function freeSpot(home: Box, taken: Box[], bounds: Box): Box {
  const w = home.right - home.left;
  const h = home.bottom - home.top;
  const at = (left: number, top: number): Box => ({ left, top, right: left + w, bottom: top + h });
  const fits = (b: Box) =>
    b.left >= bounds.left && b.top >= bounds.top && b.right <= bounds.right && b.bottom <= bounds.bottom && !taken.some((t) => hits(b, t));
  if (fits(home)) return home;

  const inside = (v: number, low: number, high: number) => Math.min(Math.max(v, low), high);
  const xs = [inside(home.left, bounds.left, bounds.right - w), ...taken.flatMap((t) => [t.right + GAP, t.left - GAP - w])];
  const ys = [inside(home.top, bounds.top, bounds.bottom - h), ...taken.flatMap((t) => [t.bottom + GAP, t.top - GAP - h])];
  let best: Box | null = null;
  let bestDistance = Infinity;
  for (const x of xs) {
    for (const y of ys) {
      const distance = (x - home.left) ** 2 + (y - home.top) ** 2;
      if (distance >= bestDistance) continue;
      const spot = at(x, y);
      if (!fits(spot)) continue;
      best = spot;
      bestDistance = distance;
    }
  }
  return best ?? home;
}
