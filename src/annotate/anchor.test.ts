// A retake must never let a hidden value out: these tests hold the lock on redactions. A drawing in
// the wrong place is seen and moved; a redaction in the wrong place is noticed after the image left.

import { describe, expect, it } from "vitest";

import { CURRENT_VERSION, type AnnotationDocument, type AnnotationObject } from "../lib/annotate";
import { carriedDocument, carry, locked, type Reading, type Word } from "./anchor";

const size = () => ({ width: 40, height: 16 });
const word = (text: string, x: number, y: number): Word => ({ text, bounds: { x, y, width: text.length * 8, height: 14 } });
const reading = (words: Word[], width = 800): Reading => ({ words, width, height: 600, scale: 1 });

/** A page with a heading, a table of three keys and a line below it, `dy` further down. */
function page(dy = 0, keys = ["sk_live_51HqORf", "sk_test_4eC39HP", "sk_live_9fKmQ27"]): Word[] {
  const rows = ["Production", "Staging", "Runner"].flatMap((name, i) => [
    word(name, 40, 140 + 40 * i + dy),
    word(keys[i], 240, 140 + 40 * i + dy),
    word(`${12 + i}/10/2026`, 480, 140 + 40 * i + dy),
  ]);
  return [word("Settings", 40, 20), word("Name", 40, 100 + dy), word("Secret", 240, 100 + dy), word("Created", 480, 100 + dy), ...rows, word("Documentation", 240, 280 + dy)];
}

const blur: AnnotationObject = { id: "hide", hidden: false, locked: false, kind: "blur", rect: { x: 236, y: 176, width: 128, height: 22 }, strength: "strong" };
const doc: AnnotationDocument = { version: CURRENT_VERSION, image: { width: 800, height: 600 }, scale: 1, objects: [blur], beautify: null };
const into = { width: 800, height: 600, scale: 1 };
const retake = (now: Word[], width = 800) => carry(doc, reading(page()), reading(now, width), size);

describe("a redaction in a retake", () => {
  it("moves with the value it hides, and only then lets the image out", () => {
    const rows = retake(page(30));
    expect(locked(rows)).toBe(false);
    const [moved] = carriedDocument(doc, rows, into).objects;
    const { x, y, width, height } = (moved as typeof blur & { rect: { x: number; y: number; width: number; height: number } }).rect;
    const secret = page(30).find((w) => w.text === "sk_test_4eC39HP")!.bounds;
    expect(x <= secret.x && y <= secret.y && x + width >= secret.x + secret.width && y + height >= secret.y + secret.height).toBe(true);
  });

  it.each<[string, Word[], number?]>([
    ["a longer value stands in its place", page(0, ["sk_live_51HqORf", "sk_test_4eC39HP_and_a_longer_tail", "sk_live_9fKmQ27"])],
    ["a new row stands right below it", [...page().filter((w) => w.text !== "sk_live_9fKmQ27"), word("sk_live_NEWROWxx", 240, 204)]],
    ["another page is open", [word("Invoices", 40, 20), word("Total", 300, 90)]],
    ["the words around it moved apart", page().map((w) => (w.bounds.y > 180 ? { ...w, bounds: { ...w.bounds, x: w.bounds.x + 25, y: w.bounds.y + 60 } } : w)).map((w) => (w.text === "sk_test_4eC39HP" ? word("sk_test_OTHERxx", 240, 180) : w))],
    ["its place is outside the new image", page(), 300],
    ["nothing was read in the new image", []],
  ])("blocks every output when %s", (_, now, width) => {
    const rows = retake(now, width);
    expect(locked(rows)).toBe(true);
    expect(() => carriedDocument(doc, rows, into)).toThrow();
  });

  it("blocks every output when no text was read under it", () => {
    const rows = carry(doc, reading(page().filter((w) => w.text !== "sk_test_4eC39HP")), reading(page()), size);
    expect(() => carriedDocument(doc, rows, into)).toThrow();
  });

  it.each([
    ["is flat", { x: 236, y: 188, width: 128, height: 0 }],
    ["is a sliver", { x: 236, y: 188, width: 128, height: 2 }],
    ["lies outside the image", { x: 900, y: 176, width: 128, height: 22 }],
  ])("refuses a redaction placed by hand that %s", (_, rect) => {
    const rows = retake([]).map((r) => ({ ...r, now: [{ ...blur, rect }], outcome: { state: "manual" as const } }));
    expect(() => carriedDocument(doc, rows, into)).toThrow();
  });

  it("does not write out the hidden value as the label of a drawing beside it", () => {
    const arrow = { id: "arrow", hidden: false, locked: false, kind: "arrow", from: { x: 420, y: 230 }, to: { x: 366, y: 190 }, stroke: { width: 4 } } as unknown as AnnotationObject;
    const both = { ...doc, objects: [blur, arrow] };
    const rows = carry(both, reading(page()), reading(page()), size);
    expect(rows.map((r) => r.label).join(" ")).not.toContain("sk_test");
  });
});
