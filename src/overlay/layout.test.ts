// Two parts of the overlay on the same place: a press on a covered Blur would reach Copy, and the
// picture would leave uncensored without anyone seeing it.
import { expect, test } from "vitest";

import { overlaps, place, type Rect } from "./layout";

const TOOLS = { w: 588, h: 40 };
const ACTIONS = { w: 40, h: 355 };
const LABEL = { w: 170, h: 24 };
const STRIP = { w: 488, h: 36, center: 325 };

test.each([
  [1280, 800],
  [1440, 900],
  [1512, 982],
  [1920, 1080],
])("no bar, strip or size label covers another or leaves a %i × %i screen", (w, h) => {
  const wrong: string[] = [];
  const along = (size: number) => [0, 8, 60, 0.25, 0.5, 0.75].map((v) => (v > 0 && v < 1 ? v * size : v)).concat(size - 60, size - 8);
  for (const x0 of along(w)) {
    for (const x1 of [...along(w), w]) {
      for (const y0 of along(h)) {
        for (const y1 of [...along(h), h]) {
          if (x1 - x0 < 6 || y1 - y0 < 6) continue;
          for (const strip of [null, STRIP]) {
            const at = place({ x: x0, y: y0, w: x1 - x0, h: y1 - y0 }, { w, h }, TOOLS, ACTIONS, strip, 160, LABEL);
            const parts: Rect[] = [{ ...at.tools, ...TOOLS }, { ...at.actions, ...ACTIONS }, { ...at.size, ...LABEL }];
            if (at.strip) parts.push({ ...at.strip, w: STRIP.w, h: STRIP.h });
            const off = parts.some((p) => p.x < 0 || p.y < 0 || p.x + p.w > w || p.y + p.h > h);
            const covered = parts.some((p, i) => parts.slice(i + 1).some((q) => overlaps(p, q)));
            if (off || covered) wrong.push(`${x0},${y0} ${x1},${y1} ${strip ? "strip" : ""}`);
          }
        }
      }
    }
  }
  expect(wrong).toEqual([]);
});
