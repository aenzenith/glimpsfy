// The choices that hold for the whole capture and not for one display: window picking (Space), the
// ruler (M) and the colour picker (I) before a selection, the locked size (Tab), and beautify (F).
// Every display has its own page, so a page tells the others when the user changes one; otherwise
// the choice would seem gone on the next display while the core still applies it.

import { watch } from "vue";

import type { CaptureId } from "../lib/api/capture";
import { on, send } from "../lib/api/core";
import { OVERLAY_CHOICES_CHANGED } from "../lib/events";
import type { SizeChoice } from "../lib/sizes";
import type { SharedBeautify } from "./beautify";

export type Choices = { windowMode: boolean; ruler: boolean; picker: boolean; size: SizeChoice; beautify: SharedBeautify };
type Changed = { captureId: CaptureId; displayId: number; choices: Choices };

export function useSharedChoices(displayId: number, captureId: () => CaptureId | null, read: () => Choices, apply: (choices: Choices) => void) {
  /** What every page knows already, so only the user's own changes are sent. */
  let known = "";
  const now = () => JSON.stringify(read());

  watch(
    () => (captureId() === null ? null : now()),
    (choices) => {
      const id = captureId();
      if (id === null || choices === null || choices === known) return;
      known = choices;
      void send<Changed>(OVERLAY_CHOICES_CHANGED, { captureId: id, displayId, choices: read() });
    },
  );

  return {
    /** A new capture: every page starts it with the same choices. */
    start(): void {
      known = now();
    },
    listen: () =>
      on<Changed>(OVERLAY_CHOICES_CHANGED, (other) => {
        if (other.displayId === displayId || other.captureId !== captureId()) return;
        apply(other.choices);
        known = now();
      }),
  };
}
