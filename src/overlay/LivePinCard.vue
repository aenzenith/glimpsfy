<script setup lang="ts">
// The card that says why the selection cannot be pinned live, with the frozen pin as the way out.
// The page hands it its keys while it is open (`key`).
import { computed, nextTick, ref } from "vue";

import { t } from "../lib/i18n";
import type { Rect, Size } from "./layout";
import { besideSelection } from "./layout";

const props = defineProps<{ sel: Rect; view: Size }>();
const emit = defineEmits<{ frozen: []; again: [] }>();

type Open = "manyWindows" | "limit";
const open = ref<Open | null>(null);
const at = ref({ x: -9999, y: -9999 });
const root = ref<HTMLElement | null>(null);

const card = computed(() =>
  open.value === "limit"
    ? { title: t("live.limitTitle"), text: t("live.limitText"), last: t("action.close") }
    : { title: t("live.manyTitle"), text: t("live.manyText"), last: t("live.again") },
);

async function show(what: Open): Promise<void> {
  open.value = what;
  at.value = { x: -9999, y: -9999 };
  await nextTick();
  const el = root.value;
  if (el) at.value = besideSelection(props.sel, props.view, { w: el.offsetWidth, h: el.offsetHeight });
}

function close(): void {
  open.value = null;
}

function frozen(): void {
  close();
  emit("frozen");
}

/** The card's main button: another selection, or, at the limit, back to the bars. */
function last(): void {
  const again = open.value === "manyWindows";
  close();
  if (again) emit("again");
}

/** A key of the page while the card is open; answers whether it was its own. */
function key(e: KeyboardEvent): boolean {
  if (!open.value) return false;
  if (e.key === "Escape" || e.key === "Tab") close();
  else if (e.metaKey || e.ctrlKey || e.altKey) return false;
  else if (e.key === "Enter") last();
  else return false;
  return true;
}

defineExpose({ show, close, key, open });
</script>

<template>
  <div v-if="open" ref="root" class="g-glass lp-card" role="alertdialog" aria-labelledby="lp-title" aria-describedby="lp-text" :style="{ left: `${at.x}px`, top: `${at.y}px` }" @mousedown.stop @dblclick.stop>
    <b id="lp-title">{{ card.title }}</b>
    <p id="lp-text">{{ card.text }}</p>
    <div class="lp-actions">
      <button type="button" class="g-button" @click="frozen">{{ t("live.frozen") }}</button>
      <button type="button" class="g-button" data-variant="primary" @click="last">{{ card.last }}</button>
    </div>
  </div>
</template>

<style scoped>
.lp-card {
  position: absolute;
  z-index: 13;
  cursor: default;
}
.lp-card {
  box-sizing: border-box;
  width: 336px;
  padding: 14px 12px 12px;
  border-radius: var(--radius-popover);
}
.lp-card > b,
.lp-card > p {
  display: block;
  margin: 0 4px;
}
.lp-card > b {
  font: var(--type-title);
}
.lp-card > p {
  margin-top: 4px;
  font: var(--type-body);
  color: var(--text-muted);
}
.lp-actions {
  display: flex;
  gap: 6px;
  margin-top: 12px;
}
.lp-actions > .g-button {
  flex: 1 1 auto;
}
</style>
