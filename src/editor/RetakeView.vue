<script setup lang="ts">
// One of the two images of the retake review: the image with its drawings, fitted into its room,
// and the outlines of the drawings the list points at. The page owns what a press means; this
// component only turns the pointer into image pixels.
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";

import { Composer, type ImageSource } from "../annotate/compose";
import type { AnnotationDocument, Point, Rect } from "../lib/annotate";

export type Mark = { id: string; rect: Rect; tone: "on" | "warn" };

const props = defineProps<{ source: ImageSource; document: AnnotationDocument | null; marks: readonly Mark[]; label: string; cursor?: string }>();
const emit = defineEmits<{ down: [p: Point]; move: [p: Point]; up: [p: Point]; cancel: []; leave: [] }>();

const root = ref<HTMLElement | null>(null);
const canvas = ref<HTMLCanvasElement | null>(null);
const room = reactive({ width: 0, height: 0, ratio: 1 });
let composer: Composer | null = null;
let frame = 0;

const scale = computed(() => props.document?.scale ?? 1);
/** Screen points per image pixel: the image fits its room and is never enlarged. */
const k = computed(() => {
  const { width, height } = props.source.pixels;
  return Math.max(0.01, Math.min(1 / scale.value, room.width / width, room.height / height));
});
const box = computed(() => ({ width: `${props.source.pixels.width * k.value}px`, height: `${props.source.pixels.height * k.value}px` }));
const px = (v: number) => `${v}px`;
const markStyle = (r: Rect) => ({ left: px(r.x * k.value - 4), top: px(r.y * k.value - 4), width: px(r.width * k.value + 8), height: px(r.height * k.value + 8) });

function draw(): void {
  frame = 0;
  const el = canvas.value;
  if (!el) return;
  const { width, height } = props.source.pixels;
  if (el.width !== width) el.width = width;
  if (el.height !== height) el.height = height;
  const ctx = el.getContext("2d", { colorSpace: props.source.colorSpace });
  if (!ctx) return;
  if (!props.document) {
    ctx.clearRect(0, 0, width, height);
    ctx.drawImage(props.source.canvas, 0, 0);
    return;
  }
  if (composer?.source !== props.source) composer = new Composer(props.source);
  composer.draw(ctx, props.document, { x: 0, y: 0, width, height });
}
watch(
  () => [props.source, props.document, canvas.value],
  () => {
    if (!frame) frame = requestAnimationFrame(draw);
  },
  { immediate: true },
);

const resize = new ResizeObserver(([entry]) => {
  room.width = entry.contentRect.width;
  room.height = entry.contentRect.height;
});
onMounted(() => root.value && resize.observe(root.value));
onBeforeUnmount(() => {
  resize.disconnect();
  cancelAnimationFrame(frame);
});

function at(event: PointerEvent): Point {
  const r = canvas.value!.getBoundingClientRect();
  return { x: (event.clientX - r.left) / k.value, y: (event.clientY - r.top) / k.value };
}
function down(event: PointerEvent): void {
  if (event.button !== 0) return;
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  emit("down", at(event));
}
</script>

<template>
  <div ref="root" class="rv">
    <div
      class="rv-image"
      :style="{ ...box, cursor }"
      @pointerdown="down"
      @pointermove="emit('move', at($event))"
      @pointerup="emit('up', at($event))"
      @pointercancel="emit('cancel')"
      @pointerleave="emit('leave')"
    >
      <canvas :key="source.colorSpace" ref="canvas" role="img" :aria-label="label" />
      <i v-for="mark in marks" :key="mark.id" class="rv-mark" :data-tone="mark.tone" :data-mark="mark.id" :style="markStyle(mark.rect)" aria-hidden="true" />
      <slot :k="k" />
    </div>
  </div>
</template>

<style scoped>
.rv {
  flex: 1;
  min-width: 0;
  min-height: 0;
}
.rv-image {
  position: relative;
  box-shadow: var(--win-shadow-lift);
  touch-action: none;
}
.rv-image > canvas {
  display: block;
  width: 100%;
  height: 100%;
}
.rv-mark {
  position: absolute;
  border: 2px solid var(--iris);
  border-radius: 6px;
  box-shadow: 0 0 0 1px rgba(255, 255, 255, 0.7);
  pointer-events: none;
}
.rv-mark[data-tone="warn"] {
  border: 2px dashed var(--win-warn);
  background: color-mix(in srgb, var(--win-warn) 14%, transparent);
}
</style>
