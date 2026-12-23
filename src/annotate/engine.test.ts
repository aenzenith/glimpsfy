// Saved drawings must be the ones that are in the file. The canvas stays open while a file is
// written, so an object drawn meanwhile is not in it; if the engine counted that object as saved,
// closing the window would drop it without a question, and nothing could bring it back.

import { expect, it } from "vitest";

import { CURRENT_VERSION } from "../lib/annotate";
import { AnnotationEngine } from "./engine";
import { defaultPrefs } from "./prefs";

function draw(engine: AnnotationEngine, x: number): void {
  engine.setTool("rect");
  engine.pointerDown({ x, y: 10 }, 4, true, false);
  engine.pointerMove({ x: x + 40, y: 50 }, { shift: false, alt: false });
  engine.pointerUp();
}

it("keeps what was drawn while the file was written unsaved", () => {
  const engine = new AnnotationEngine(
    { version: CURRENT_VERSION, image: { width: 400, height: 200 }, scale: 1, objects: [], beautify: null },
    defaultPrefs(),
  );
  draw(engine, 10);
  const written = engine.snapshot();
  draw(engine, 200);
  engine.markSaved(written);
  expect(engine.drawings()).toHaveLength(2);
  expect(engine.dirty()).toBe(true);

  engine.undo();
  expect(engine.dirty()).toBe(false);
});
