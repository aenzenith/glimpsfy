// What the overlay does once a selection is finished, by the capture's mode and Settings ›
// General › After a selection: stay with the bars for annotation, copy and close, save and close,
// copy the text in it ("Copy text from area"), hand it to an interval series as its area, hand it
// to the agent that asked the user to select it, scroll through it (the scrolling capture), or
// stay for the boxes and notes an agent gets (`marking.ts`). An output first waits for the clicked
// window's own image (`picked.ts`), so it delivers the window with its real transparency instead of
// the crop.
// Owner: capture (milestone 1); the page wires it in `App.vue`.

import { agents_take_selection } from "../lib/api/agents";
import {
  capture_close,
  capture_interval_area,
  overlay_failed,
  type OverlayFrame,
  type Selection,
} from "../lib/api/capture";
import { ocr_copy_text } from "../lib/api/ocr";
import { output_copy, output_save } from "../lib/api/output";

/** `stay`: the bars show and the user goes on; `done`: the capture closed; `empty`: copy text
 * found nothing, so the selection stays for another try and the page says so; `scroll`: the page
 * goes straight into the scrolling capture of the selection; `livePin`: it pins the selection
 * live, in place of the live pin whose part is chosen again; `mark`: the marking stage opens; `watch`: it asks what the area watch
 * waits for; `gone`: another selection was started before the output could leave. */
export type Finish = "gone" | "stay" | "done" | "empty" | "scroll" | "livePin" | "mark" | "watch";

/**
 * Runs the mode's action on a finished selection. An output waits for `settled`: the clicked
 * window's own image and the beautify changes sent so far (F during the drag). It answers whether
 * the selection is still there. A failure is thrown, and the page shows it and keeps the selection.
 */
export async function finish(
  frame: OverlayFrame,
  selection: Selection,
  settled: () => Promise<boolean>,
): Promise<Finish> {
  switch (frame.afterSelection) {
    case "annotate":
      return "stay";
    case "mark":
      return "mark";
    case "scroll":
      return "scroll";
    case "livePin":
      return "livePin";
    case "watch":
      return "watch";
  }
  if (!(await settled())) return "gone";
  switch (frame.afterSelection) {
    case "copy":
      await output_copy(selection);
      return "done";
    case "save":
      await output_save(selection);
      return "done";
    case "copyText": {
      const copied = await ocr_copy_text(selection);
      if (!copied.text.trim()) return "empty";
      await capture_close(frame.captureId);
      return "done";
    }
    case "interval":
      // The core closes the capture and starts the series on this area.
      await capture_interval_area(selection);
      return "done";
    case "agent":
      // An agent asked for an area the user selects; the core sends what lies in it and closes
      // the capture.
      await agents_take_selection(selection);
      return "done";
  }
}

/** Tells the core this page could not show its frame, so it reloads the page or gives up at once
 * instead of after the 5-second timeout. */
export async function reportFailure(frame: OverlayFrame, displayId: number, error: unknown): Promise<void> {
  const message = error instanceof Error ? error.message : String(error);
  try {
    await overlay_failed(frame.captureId, displayId, message);
  } catch {
    await capture_close(frame.captureId);
  }
}
