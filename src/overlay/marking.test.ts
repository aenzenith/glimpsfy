// What leaves the page on Send, and the boxes it is about: a wrong place, or a word the user
// covered, would reach the agent without anyone seeing it.
import { expect, test } from "vitest";

import { AnnotationEngine } from "../annotate/engine";
import { defaultPrefs } from "../annotate/prefs";
import type { SnapWord } from "../annotate/snap";
import { CURRENT_VERSION } from "../lib/annotate";
import { payload } from "./marking";

function marking() {
  const engine = new AnnotationEngine(
    { version: CURRENT_VERSION, image: { width: 1000, height: 800 }, scale: 2, objects: [], beautify: null },
    defaultPrefs(),
    { cropDrawsInside: true },
  );
  engine.marking = { drawn: () => {}, missed: () => {} };
  engine.setCrop({ x: 100, y: 200, width: 600, height: 400 }, false);
  engine.setTool("step");
  const line = { x: 200, y: 300, width: 240, height: 20 };
  const word = (text: string, x: number, order: number): SnapWord => ({ text, box: { x, y: 300, width: 100, height: 20 }, line, lineIndex: 0, run: 0, order });
  engine.setWords([word("sk_live", 200, 0), word("secret", 320, 1)]);
  const drag = (x0: number, y0: number, x1: number, y1: number) => {
    engine.pointerDown({ x: x0, y: y0 }, 4);
    engine.pointerMove({ x: x1, y: y1 });
    engine.pointerUp();
  };
  const rows = () => engine.marks().map((m) => ({ ...m, note: " a note ", text: engine.markText(m) }));
  return { engine, drag, rows };
}

test("the sent marks lie in the image's pixels and hold no text of the screen", () => {
  const { drag, rows } = marking();
  drag(196, 296, 424, 324);
  expect(rows()[0].text).toBe("sk_live secret");
  const sent = payload(rows(), { x: 100, y: 200, width: 600, height: 400 }, { width: 300, height: 200 });
  expect(sent).toHaveLength(1);
  expect(Object.keys(sent[0]).sort()).toEqual(["badge", "note", "number", "rect"]);
  expect(sent[0].note).toBe("a note");
  expect(sent[0].rect).toEqual({ x: 45, y: 45, width: 120, height: 20 });
  expect(JSON.stringify(sent)).not.toContain("secret");
});

test("a covered word leaves the row's text too", () => {
  const { engine, drag, rows } = marking();
  drag(196, 296, 424, 324);
  engine.addRedactions([{ x: 316, y: 296, width: 110, height: 28 }], "blur");
  expect(rows()[0].text).toBe("sk_live");
});

test("a mark's box and number go and come back as one", () => {
  const { engine, drag, rows } = marking();
  drag(120, 220, 180, 260);
  drag(500, 500, 600, 560);
  const [first, second] = rows();
  engine.remove(first.box);
  expect(rows().map((r) => [r.id, r.number])).toEqual([[second.id, 1]]);
  engine.undo();
  expect(rows().map((r) => [r.id, r.number])).toEqual([[first.id, 1], [second.id, 2]]);
  engine.undo();
  engine.undo();
  expect(engine.hasDrawings()).toBe(false);
});
