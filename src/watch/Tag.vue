<script setup lang="ts">
// The area watch's mark on the screen: an outline around the area for its first two seconds, and
// the tag at its corner that says how long the watch has run and stops it with a click. The core
// places the window (`session/watch/tag.rs`) and says what to draw; the page measures the tag.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";

import GIcon from "../components/GIcon.vue";
import {
  CAPTURE_WATCH,
  CAPTURE_WATCH_TAG,
  capture_watch,
  capture_watch_fit,
  capture_watch_stop,
  capture_watch_tag,
  type WatchState,
  type WatchTagView,
} from "../lib/api/capture";
import { on, onWindow } from "../lib/api/core";
import { t } from "../lib/i18n";
import { ranFor } from "../lib/watch";

const state = ref<WatchState | null>(null);
const view = ref<WatchTagView | null>(null);
/** The outline as it was last, so it can fade once the core takes it away. */
const outline = ref<WatchTagView["outline"]>(null);
const tag = ref<HTMLElement | null>(null);
const now = ref(Date.now());

const text = computed(() => (state.value?.running ? t("watch.tag", { time: ranFor((now.value - state.value.startedAtMs) / 1000) }) : ""));

function draw(next: WatchTagView | null): void {
  view.value = next;
  outline.value = next?.outline ?? null;
}

let sent = 0;
watch(
  text,
  async () => {
    await nextTick();
    const width = Math.ceil(tag.value?.scrollWidth ?? 0);
    if (!width || width === sent) return;
    sent = width;
    capture_watch_fit(width).catch((error) => console.warn("capture_watch_fit", error));
  },
  { flush: "post" },
);

function stop(): void {
  capture_watch_stop().catch((error) => console.warn("capture_watch_stop", error));
}

const stops: (() => void)[] = [];
let clock: ReturnType<typeof setInterval> | undefined;
onMounted(async () => {
  stops.push(await on<WatchState>(CAPTURE_WATCH, (next) => ((now.value = Date.now()), (state.value = next))), await onWindow<WatchTagView>(CAPTURE_WATCH_TAG, draw));
  clock = setInterval(() => (now.value = Date.now()), 1000);
  try {
    const [running, shown] = [await capture_watch(), await capture_watch_tag()];
    state.value ??= running;
    if (!view.value) draw(shown);
  } catch (error) {
    console.warn("capture_watch", error);
  }
});
onBeforeUnmount(() => {
  clearInterval(clock);
  stops.forEach((stop) => stop());
});
</script>

<template>
  <div
    v-if="outline"
    class="wt-outline"
    aria-hidden="true"
    :style="{ left: `${outline.x}px`, top: `${outline.y}px`, width: `${outline.width}px`, height: `${outline.height}px` }"
  ></div>
  <button
    v-if="state?.running && view"
    ref="tag"
    type="button"
    class="g-tag solid wt-tag"
    :style="{ right: `${view.right}px`, top: `${view.top}px` }"
    :aria-label="t('watch.stopLong')"
    :title="t('watch.stopLong')"
    @click="stop"
  >
    <GIcon name="eye" :size="12" /><span>{{ text }}</span>
  </button>
</template>

<style scoped>
.wt-outline {
  position: absolute;
  box-sizing: border-box;
  border-radius: 2px;
  box-shadow:
    0 0 0 2px var(--iris),
    0 0 0 3px rgba(255, 255, 255, 0.5);
  animation: wt-fade 2s linear both;
}
@keyframes wt-fade {
  0%,
  75% {
    opacity: 1;
  }
  100% {
    opacity: 0;
  }
}
.wt-tag {
  position: absolute;
  box-sizing: border-box;
  height: 26px;
  padding: 0 10px;
  border: 0;
  border-radius: 13px;
  gap: 6px;
  cursor: pointer;
}
</style>
