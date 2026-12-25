// The live half of a pin (src-tauri/src/pins/live.rs): it follows `pin://live`, fetches a new
// picture only after it drew the last one, and says what the picture on screen means. A picture
// it could not fetch leaves an older one on screen, which it then calls old itself.

import { computed, onUnmounted, ref, shallowRef } from "vue";

import { onWindow } from "../lib/api/core";
import { PIN_LIVE, pin_live, type LivePin } from "../lib/api/windows";

/** How long a failed fetch waits before the next try. */
const RETRY_MS = 500;

/** What the pin says about its picture: a label on the strip, and a veil over the picture where
 * the source is gone or cannot be seen. */
export type LiveLabel = "live" | "starting" | "paused" | "stale" | "moved";
export type LiveVeil = "minimised" | "hidden" | "closed" | "denied" | "failed";

export function useLive(canvas: () => HTMLCanvasElement | null, wantedWidth: () => number) {
  const now = shallowRef<LivePin | null>(null);
  /** The picture on the canvas; 0 while the still of the capture shows. */
  const drawn = ref(0);
  /** A newer picture exists that could not be fetched. */
  const behind = ref(false);
  let asked = 0;
  let loading = false;
  let ended = false;
  let timer: ReturnType<typeof setTimeout> | null = null;

  const paused = computed(() => now.value?.state === "paused");
  /** Part of the pinned area lies outside the window, which became smaller. */
  const cut = computed(() => !!now.value && (now.value.width < 1 || now.value.height < 1));
  const veil = computed<LiveVeil | null>(() => {
    const state = now.value?.state;
    return state === "minimised" || state === "hidden" || state === "closed" || state === "denied" || state === "failed" ? state : null;
  });
  const label = computed<LiveLabel>(() => {
    const state = now.value?.state;
    if (state === "paused") return "paused";
    if (veil.value || state === "stale" || state === "locked" || behind.value) return "stale";
    if (cut.value) return "moved";
    // Until the first live picture is drawn the still of the capture shows, whatever the core has.
    return state === "live" && drawn.value > 0 ? "live" : "starting";
  });

  function take(next: LivePin): void {
    if (now.value && next.version <= now.value.version) return;
    now.value = next;
    void draw();
  }

  async function draw(): Promise<void> {
    if (loading || ended) return;
    loading = true;
    try {
      while (!ended && now.value && now.value.picture > 0) {
        const { url, picture } = now.value;
        const width = Math.max(16, Math.ceil(wantedWidth()));
        if (picture === drawn.value && width <= asked) break;
        const image = new Image();
        image.src = `${url}&v=${picture}&w=${width}`;
        await image.decode();
        const target = canvas();
        const context = target?.getContext("2d");
        if (ended || !target || !context) break;
        target.width = image.naturalWidth;
        target.height = image.naturalHeight;
        context.drawImage(image, 0, 0);
        drawn.value = picture;
        asked = width;
        behind.value = false;
      }
    } catch {
      behind.value = true;
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => void draw(), RETRY_MS);
    } finally {
      loading = false;
    }
  }

  let stop: (() => void) | null = null;
  /** Starts to follow; the page calls it once it knows that its pin is a live one. */
  async function follow(): Promise<void> {
    stop = await onWindow<LivePin>(PIN_LIVE, take);
    if (ended) return stop();
    const first = await pin_live();
    if (first) take(first);
  }

  onUnmounted(() => {
    ended = true;
    stop?.();
    if (timer) clearTimeout(timer);
  });

  // A larger pin needs more pixels even when the window does not change.
  return { now, drawn, paused, cut, veil, label, follow, grown: () => void draw() };
}
