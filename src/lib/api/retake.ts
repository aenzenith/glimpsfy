// Retake: an older capture's window captured again (src-tauri/src/commands/retake.rs). Owner:
// history and annotation. Nothing is written before `retake_accept`, and the old entry never is.

import { call } from "./core";
import type { ColorSpace } from "./capture";
import type { EntryId } from "./history";
import type { EditorImage } from "./render";

/** To the review window: another capture is to be retaken. Payload: `RetakeSubject`. */
export const RETAKE_OPENED = "retake://opened";

export type RetakeSource = { kind: "entry"; entryId: EntryId } | { kind: "editor"; token: string; document: string | null };

/** The old capture, as the review window shows it. */
export type RetakeSubject = {
  token: string;
  entryId: EntryId;
  name: string;
  createdAtMs: number;
  appName: string | null;
  windowTitle: string | null;
  /** How to read `retake_image`, as `EditorImage.encoding` says it. */
  encoding: "rgba" | "file";
  width: number | null;
  height: number | null;
  colorSpace: ColorSpace;
  scale: number;
  /** The drawings (JSON); `null` when they are part of the pixels or there are none. */
  document: string | null;
  /** The place in the window is known; without it the user selects the area once. */
  areaKnown: boolean;
};

export type RetakeWindow = { id: number; appName: string; title: string | null; sameTitle: boolean };

export type RetakeArea = { x: number; y: number; width: number; height: number };

/** The window just captured; its pixels are `retake_frame`'s, as RGBA rows. */
export type RetakeShot = {
  width: number;
  height: number;
  colorSpace: ColorSpace;
  scale: number;
  /** The part of the window the old capture showed, in pixels; `null` when it does not say. */
  area: RetakeArea | null;
};

/** Opens the review window on a screenshot. `not_found` for an editor image the history has no
 * entry for, or a capture that is gone. */
export const retake_open = (source: RetakeSource) => call<RetakeSubject>("retake_open", { source });
/** The open retake, for a page that loads after `retake://opened`. */
export const retake_pending = () => call<RetakeSubject | null>("retake_pending");
/** The old image without its drawings. */
export const retake_image = (token: string) => call<ArrayBuffer>("retake_image", { token });
/** The windows that may be the one, the closest title first: the app's, or with `every` all. */
export const retake_windows = (token: string, every: boolean) => call<RetakeWindow[]>("retake_windows", { token, every });
/** Captures a window on its own, also when others cover it; `not_found` when it is gone. */
export const retake_capture = (token: string, windowId: number) => call<RetakeShot>("retake_capture", { token, windowId });
export const retake_frame = (token: string) => call<ArrayBuffer>("retake_frame", { token });
/** Makes `area` of the captured window with `document` an image of the editor, whose first output
 * adds an entry; with `edit` the editor window opens on it, without it the page sends the output
 * and then calls `editor_close`. */
export const retake_accept = (token: string, area: RetakeArea, document: string | null, edit: boolean) =>
  call<EditorImage>("retake_accept", { token, area, document, edit });
/** Lets the images go. */
export const retake_close = (token: string) => call<void>("retake_close", { token });
