// Marking for an agent (src-tauri/src/commands/marks.rs): whom an open marking is for, Send in its
// two steps, and the marks that wait to be collected. Owner: agents. What an agent gets leaves
// only through `marks_send`, after `marks_confirm` found the user's own click or key behind it.

import { call } from "./core";
import type { CaptureId } from "./capture";
import { rendered, type RenderedImage } from "./render";

/** Whom a marking is for. */
export type MarkingFor = {
  /** An agent asked for it; otherwise the user started it. */
  asked: boolean;
  /** The name the agent gave itself. */
  agent: string | null;
  question: string | null;
};

/** The marks that wait for an agent to collect them. */
export type WaitingMarks = { count: number; leftMs: number };

type Box = { x: number; y: number; width: number; height: number };

/** One mark as it is sent, in pixels of the image that goes with it. It holds nothing the page
 * read from the screen: the core reads the text under `rect` from the drawn image itself. `badge`
 * is where the number is drawn, so its digit is not read as text. */
export type DrawnMark = { number: number; note: string; rect: Box; badge: Box };

export const marks_for = (captureId: CaptureId) => call<MarkingFor>("marks_for", { captureId });
/** The user pressed Send. Call it straight from the click or the key, before rendering: the core
 * checks the very input that led to it. `button` is the Send button's place in the window; anything
 * but the user's own click in it, or ⌘↩, answers `not_confirmed`. */
export const marks_confirm = (captureId: CaptureId, button: Box) => call<void>("marks_confirm", { captureId, button });
/** Sends the drawn image with its notes, within 30 seconds of `marks_confirm`, and closes the
 * capture. */
export const marks_send = (image: RenderedImage, marks: DrawnMark[]) => rendered<void>("marks_send", image, null, { marks });
/** Copies the waiting marks as text with the path of their image; `not_found` once an agent
 * collected them or their 10 minutes are over. */
export const marks_copy = () => call<void>("marks_copy");
/** Deletes the waiting marks. */
export const marks_delete = () => call<void>("marks_delete");
