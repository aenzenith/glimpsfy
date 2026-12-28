// The window a click took. The core captures it on its own (`capture_pick_window`), and the outputs
// deliver that image while the selection is still the window's rectangle, within a point, which is
// the core's own test (`CaptureSession::picked_for`). The answer is asked of the selection each time
// instead of being kept beside it, so no move, resize or typed size can leave a stale window behind.

import { computed, shallowRef, type Ref } from "vue";

import { capture_pick_window, type CaptureId, type WindowId } from "../lib/api/capture";
import type { Rect } from "./layout";

type Picked = {
  id: WindowId;
  rect: Rect;
  /** The window's own image in frame pixels, shadow included: `undefined` until it is there, and
   * `null` when the window could not be captured, so the crop of the frozen frame is delivered. */
  size: { width: number; height: number } | null | undefined;
};

const near = (a: Rect, b: Rect) =>
  Math.abs(a.x - b.x) <= 1 && Math.abs(a.y - b.y) <= 1 && Math.abs(a.x + a.w - b.x - b.w) <= 1 && Math.abs(a.y + a.h - b.y - b.h) <= 1;

export function usePickedWindow(sel: Readonly<Ref<Rect | null>>, displayId: number) {
  const taken = shallowRef<Picked | null>(null);
  /** The window the selection is now, or `null`. */
  const current = computed(() => (taken.value && sel.value && near(taken.value.rect, sel.value) ? taken.value : null));
  let pending: Promise<void> = Promise.resolve();

  /** A click took window `id`. The captures run one after the other, because the core keeps the one
   * that ends last; one whose window was let go before its turn is left out. */
  function take(captureId: CaptureId, id: WindowId, rect: Rect): void {
    const picked: Picked = { id, rect, size: undefined };
    taken.value = picked;
    pending = pending.then(async () => {
      if (taken.value !== picked) return;
      let size: Picked["size"] = null;
      try {
        const { width, height } = await capture_pick_window(captureId, displayId, id);
        size = { width, height };
      } catch (error) {
        console.warn("[glimpsfy] the window could not be captured on its own", error);
      }
      if (taken.value === picked) taken.value = { ...picked, size };
    });
  }

  function drop(): void {
    taken.value = null;
  }

  /** Resolves once an output of the selection would deliver the window it still is. */
  const settled = () => (current.value ? pending : Promise.resolve());

  return { current, take, drop, settled };
}
