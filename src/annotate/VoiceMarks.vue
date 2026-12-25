<script setup lang="ts">
// The placeholders of the voice notes that are spoken or read: the number the note will get, at
// the place where it will stand, in the ink it will have. The page's canvas is under it.
import { computed } from "vue";

import type { Rect } from "../lib/annotate";
import { t } from "../lib/i18n";
import type { AnnotationEngine } from "./engine";
import { contrastInk, cssOf, ink, STEP_BASE, STEP_SIZES } from "./style";
import type { VoiceMark } from "./useVoiceNotes";

const props = defineProps<{
  engine: AnnotationEngine;
  marks: readonly VoiceMark[];
  view: { k: number; ox: number; oy: number };
  /** The exported part of the image, in its pixels. */
  area: Rect | null;
}>();

/** The room the label needs beside the disc; with less, it goes to the other side. */
const LABEL = 150;

const shown = computed(() => {
  void props.engine.rev.value;
  const { k, ox, oy } = props.view;
  const s = props.engine.scale * k;
  const tools = props.engine.prefs.tools;
  const size = (STEP_BASE + STEP_SIZES[tools.step.width]) * s;
  const color = ink(tools.text.ink);
  const area = props.area;
  return props.marks.map((m) => {
    // The disc keeps inside the area, as the note will (`note.ts`).
    const keep = (v: number, from: number, length: number) => {
      const inset = size / k / 2 + 4 * props.engine.scale;
      return length < 2 * inset ? from + length / 2 : Math.max(from + inset, Math.min(from + length - inset, v));
    };
    const x = (area ? keep(m.at.x, area.x, area.width) : m.at.x) * k + ox;
    const y = (area ? keep(m.at.y, area.y, area.height) : m.at.y) * k + oy;
    const right = area ? (area.x + area.width) * k + ox : Infinity;
    return {
      ...m,
      flip: right - x - size / 2 < LABEL,
      style: { left: `${x}px`, top: `${y}px`, "--v-beside": `${size / 2 + 6}px` },
      disc: { width: `${size}px`, height: `${size}px`, fontSize: `${size * 0.52}px`, background: cssOf(color), color: cssOf(ink(contrastInk(color))) },
    };
  });
});
</script>

<template>
  <div v-for="m in shown" :key="m.id" class="v-mark" :data-flip="m.flip || undefined" :data-listening="m.listening || undefined" :style="m.style" aria-hidden="true">
    <span class="v-disc" :style="m.disc">{{ m.number }}</span>
    <span class="v-label">{{ m.listening ? t("voice.mark") : `${t("voice.reading")}…` }}</span>
  </div>
</template>

<style scoped>
.v-mark {
  position: absolute;
  z-index: 7;
  width: 0;
  height: 0;
  pointer-events: none;
}
.v-disc {
  position: absolute;
  translate: -50% -50%;
  display: grid;
  place-items: center;
  border-radius: 50%;
  border: 2px solid #ffffff;
  box-sizing: content-box;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.35);
  font-family: var(--font);
  font-weight: 600;
  opacity: 0.85;
}
.v-mark:not([data-listening]) .v-disc {
  opacity: 0.6;
}
.v-label {
  position: absolute;
  left: var(--v-beside);
  translate: 0 -50%;
  padding: 3px 8px;
  border-radius: 7px;
  background: #ffffff;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.3);
  font: 500 13px/18px var(--font);
  color: #5b5b66;
  white-space: nowrap;
}
.v-mark[data-flip] .v-label {
  left: auto;
  right: var(--v-beside);
}
</style>
