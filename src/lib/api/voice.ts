// Voice notes (src-tauri/src/commands/voice.rs): V held in the overlay or the editor listens, and
// its release turns what was said into the text of a note. Owner: annotation.
//
// The page names every note with an `id` of its own and keeps its place; the core sends where the
// note stands, and its text, with `voice://state`.

import type { Selection } from "./capture";
import { call, onWindow, type ErrorCode } from "./core";

export { voice_keep_capture_rendered } from "./render";

/** To the window that holds the note: it is read, written, not understood or failed. Payload:
 * `VoiceState`. */
export const VOICE_STATE = "voice://state";
/** To the same window while the microphone listens. Payload: `VoiceLevel`. */
export const VOICE_LEVEL = "voice://level";

/** What the user holds down to speak: V, or the microphone button. */
export type Held = "key" | "pointer";

export type VoiceStart =
  | { kind: "listening" }
  | { kind: "noModel"; bytes: number; downloading: boolean; offline: boolean }
  /** `canAsk`: the system can still ask. `keeps`: the history records captures. */
  | { kind: "noPermission"; canAsk: boolean; keeps: boolean };

export type VoiceState = {
  id: number;
  phase: "preparing" | "reading" | "written" | "unclear" | "failed";
  text: string | null;
  error: ErrorCode | null;
};
export type VoiceLevel = { id: number; level: number };

/** V went down: listens for the note `id`, or answers what is missing. */
export const voice_start = (id: number, held: Held) => call<VoiceStart>("voice_start", { id, held });
/** V was released: the microphone closes and the note is read. */
export const voice_stop = (id: number) => call<void>("voice_stop", { id });
/** Takes the note `id` back, or every note of this window that is not written yet. */
export const voice_cancel = (id: number | null = null) => call<void>("voice_cancel", { id });
/** Downloads the speech model; it goes on when the capture closes, and a toast says how it ended. */
export const voice_download_model = () => call<void>("voice_download_model");
/** Records the selection in the history, closes the capture and asks for the microphone. */
export const voice_keep_capture = (selection: Selection) => call<void>("voice_keep_capture", { selection });
/** Asks the system for the microphone, or opens its settings once it refused. */
export const voice_ask_permission = () => call<void>("voice_ask_permission");

export const onVoiceState = (handler: (state: VoiceState) => void) => onWindow<VoiceState>(VOICE_STATE, handler);
export const onVoiceLevel = (handler: (level: VoiceLevel) => void) => onWindow<VoiceLevel>(VOICE_LEVEL, handler);
