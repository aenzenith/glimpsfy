// The overlay's marking stage: after the area for an agent is chosen the capture stays open, the
// step tool draws numbered boxes (`src/annotate/marks.ts`), and every box has a note in the panel
// (`MarkPanel.vue`). This module owns the notes, whose question the marking answers, and what
// Send hands over. Notes live only here, under the id of their box's number, so an undone box
// that comes back brings its note; the annotation document never holds them.

import { computed, nextTick, reactive, ref, shallowRef } from "vue";

import type { AnnotationEngine } from "../annotate/engine";
import type { Mark } from "../annotate/marks";
import type { CaptureId } from "../lib/api/capture";
import { marks_for, type DrawnMark, type MarkingFor } from "../lib/api/marks";
import { t } from "../lib/i18n";
import type { Placement, Rect, Size } from "./layout";
import { TOOLS, type ToolId } from "./tools";

/** The panel's width, and the least height worth opening it at. */
export const PANEL_W = 400;
const PANEL_MIN_H = 260;
const GAP = 8;
/** Esc asks before it throws notes away; a second one within this time does it. */
const ESC_AGAIN_MS = 2400;

/** The tools of the marking stage, in the bar's order. */
const MARK_TOOL_IDS: readonly ToolId[] = ["arrow", "rect", "pen", "highlighter", "text", "step", "blur", "spotlight", "undo"];
export const MARK_TOOLS = TOOLS.filter((tool) => tool === null || MARK_TOOL_IDS.includes(tool.id)).filter(
  (tool, i, all) => tool !== null || (i > 0 && i < all.length - 1 && all[i - 1] !== null),
);
export const marksWith = (tool: ToolId): boolean => MARK_TOOL_IDS.includes(tool);

export type Row = Mark & { note: string; text: string };

/**
 * What Send hands over for the image that shows `area` of the frame at `size`: each mark's
 * number, note and place in the image's own pixels, and nothing the page read from the screen.
 */
export function payload(rows: readonly Row[], area: { x: number; y: number; width: number; height: number }, size: { width: number; height: number }): DrawnMark[] {
  const kx = size.width / area.width;
  const ky = size.height / area.height;
  const place = (r: { x: number; y: number; width: number; height: number }) => ({
    x: (r.x - area.x) * kx,
    y: (r.y - area.y) * ky,
    width: r.width * kx,
    height: r.height * ky,
  });
  return rows.map((row) => ({ number: row.number, note: row.note.trim(), rect: place(row.rect), badge: place(row.badge) }));
}

/** Where the panel goes: beside the selection and the tool bar under it, right of them while it
 * fits, else left, else over the selection's right side, above the bars that stand in it. */
export function placePanel(sel: Rect, view: Size, bars: Placement | null, toolsW: number): { x: number; y: number; maxH: number } {
  const beside = bars && bars.tSide !== "inside" ? bars.tools : null;
  const right = Math.max(sel.x + sel.w, beside ? beside.x + toolsW : 0) + GAP;
  const left = Math.min(sel.x, beside ? beside.x : view.w) - GAP - PANEL_W;
  const top = Math.max(GAP, Math.min(sel.y, view.h - GAP - PANEL_MIN_H));
  if (right + PANEL_W + GAP <= view.w) return { x: right, y: top, maxH: view.h - GAP - top };
  if (left >= GAP) return { x: left, y: top, maxH: view.h - GAP - top };
  const x = Math.max(GAP, Math.min(sel.x + sel.w, view.w) - GAP - PANEL_W);
  const y = Math.max(GAP, Math.min(sel.y + GAP, view.h - GAP - PANEL_MIN_H));
  const bottom = bars?.tSide === "inside" ? Math.min(bars.tools.y, bars.strip?.y ?? Infinity) - GAP : view.h - GAP;
  return { x, y, maxH: Math.max(PANEL_MIN_H - GAP, bottom - y) };
}

export function useMarking(engine: AnnotationEngine, say: (text: string) => void) {
  const open = ref(false);
  const who = shallowRef<MarkingFor | null>(null);
  /** The mark whose note is being typed. */
  const active = ref<string | null>(null);
  const sending = ref(false);
  const notes = reactive(new Map<string, string>());
  let escAt = 0;

  const rows = computed<Row[]>(() => {
    void engine.rev.value;
    if (!open.value) return [];
    return engine.marks().map((mark) => ({ ...mark, note: notes.get(mark.id) ?? "", text: engine.markText(mark) }));
  });

  /** The area is chosen: the stage opens. Choosing the area again keeps what was written. */
  async function start(captureId: CaptureId): Promise<void> {
    if (open.value) return;
    open.value = true;
    engine.marking = {
      drawn: (id) => {
        // The row is drawn first, so its field can take the caret.
        void nextTick(() => (active.value = id));
      },
      missed: (why) => say(t(why === "full" ? "overlay.mark.full" : "overlay.mark.noText")),
    };
    try {
      who.value = await marks_for(captureId);
    } catch (error) {
      console.warn("marks_for", error);
    }
  }

  function reset(): void {
    open.value = false;
    who.value = null;
    active.value = null;
    sending.value = false;
    notes.clear();
    engine.marking = null;
    escAt = 0;
  }

  /** Whether Esc may close the capture now. With notes written the first Esc only asks. */
  function mayLeave(): boolean {
    if (!rows.value.some((row) => row.note.trim())) return true;
    const now = performance.now();
    if (escAt && now - escAt < ESC_AGAIN_MS) return true;
    escAt = now;
    say(t("overlay.mark.escAgain"));
    return false;
  }

  /** The user picked a box up on the screen: its note takes the caret. */
  function picked(): void {
    const row = rows.value.find((r) => r.box === engine.selectedId);
    if (row) active.value = row.id;
  }

  function remove(id: string): void {
    const row = rows.value.find((r) => r.id === id);
    if (active.value === id) active.value = null;
    if (row) engine.remove(row.box);
  }

  return { open, who, active, sending, rows, start, reset, mayLeave, picked, remove, write: (id: string, note: string) => void notes.set(id, note) };
}
