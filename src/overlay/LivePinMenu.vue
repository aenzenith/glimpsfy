<script setup lang="ts">
// Pinning from the overlay beyond the plain ⌘P: the two-row menu of the Pin button (a long press
// or the right button), and the card that says why the selection cannot be pinned live, with the
// frozen pin as the way out. The page hands it its keys while it is open (`key`).
import { computed, nextTick, ref } from "vue";

import GIcon from "../components/GIcon.vue";
import { t, type Key } from "../lib/i18n";
import { chord } from "../lib/keys";
import type { Rect, Size } from "./layout";
import { besideSelection } from "./layout";

const props = defineProps<{ sel: Rect; view: Size; bar: HTMLElement | null }>();
const emit = defineEmits<{ live: []; frozen: []; again: [] }>();

type Open = "menu" | "manyWindows" | "limit";
const open = ref<Open | null>(null);
const hot = ref(1);
const at = ref({ x: -9999, y: -9999 });
const root = ref<HTMLElement | null>(null);

const rows: { icon: string; label: Key; key: string; run: () => void }[] = [
  { icon: "pin", label: "action.pin", key: "⌘P", run: () => emit("frozen") },
  { icon: "play", label: "live.pin", key: "⌥⌘P", run: () => emit("live") },
];

const card = computed(() =>
  open.value === "limit"
    ? { title: t("live.limitTitle"), text: t("live.limitText"), last: t("action.close") }
    : { title: t("live.manyTitle"), text: t("live.manyText"), last: t("live.again") },
);

async function show(what: Open): Promise<void> {
  open.value = what;
  hot.value = 1;
  at.value = { x: -9999, y: -9999 };
  await nextTick();
  const el = root.value;
  if (!el) return;
  const size = { w: el.offsetWidth, h: el.offsetHeight };
  const button = what === "menu" ? props.bar?.querySelector('.g-btn[data-id="pin"]')?.getBoundingClientRect() : null;
  if (button) {
    const right = button.right + 10;
    const x = right + size.w <= props.view.w - 8 ? right : button.left - 10 - size.w;
    at.value = { x: Math.round(Math.max(8, x)), y: Math.round(Math.min(button.top - 6, props.view.h - 8 - size.h)) };
  } else {
    at.value = besideSelection(props.sel, props.view, size);
  }
}

function close(): void {
  open.value = null;
}

function choose(run: () => void): void {
  close();
  run();
}

/** The card's main button: another selection, or, at the limit, back to the bars. */
function last(): void {
  const again = open.value === "manyWindows";
  close();
  if (again) emit("again");
}

/** A key of the page while the menu or the card is open; answers whether it was its own. */
function key(e: KeyboardEvent): boolean {
  if (!open.value) return false;
  if (e.key === "Escape" || e.key === "Tab") close();
  else if (e.metaKey || e.ctrlKey || e.altKey) return false;
  else if (open.value === "menu" && (e.key === "ArrowDown" || e.key === "ArrowUp")) hot.value = 1 - hot.value;
  else if (e.key === "Enter") {
    if (open.value === "menu") choose(rows[hot.value].run);
    else last();
  } else return false;
  return true;
}

defineExpose({ show, close, key, open });
</script>

<template>
  <div v-if="open === 'menu'" ref="root" class="g-pop lp-pop" role="menu" :aria-label="t('action.pin')" :style="{ left: `${at.x}px`, top: `${at.y}px`, '--pop-w': '276px' }" @mousedown.stop @dblclick.stop>
    <button
      v-for="(row, i) in rows"
      :key="row.key"
      type="button"
      class="g-pop-item lp-row"
      role="menuitem"
      :data-hot="hot === i ? '' : undefined"
      @mouseenter="hot = i"
      @click="choose(row.run)"
    >
      <GIcon :name="row.icon" :size="16" />
      <span class="g-pop-name">{{ t(row.label) }}</span>
      <kbd class="g-kbd">{{ chord(row.key) }}</kbd>
    </button>
  </div>
  <div v-else-if="open" ref="root" class="g-glass lp-card" role="alertdialog" aria-labelledby="lp-title" aria-describedby="lp-text" :style="{ left: `${at.x}px`, top: `${at.y}px` }" @mousedown.stop @dblclick.stop>
    <b id="lp-title">{{ card.title }}</b>
    <p id="lp-text">{{ card.text }}</p>
    <div class="lp-actions">
      <button type="button" class="g-button" @click="choose(() => emit('frozen'))">{{ t("live.frozen") }}</button>
      <button type="button" class="g-button" data-variant="primary" @click="last">{{ card.last }}</button>
    </div>
  </div>
</template>

<style scoped>
.lp-pop,
.lp-card {
  position: absolute;
  z-index: 13;
  cursor: default;
}
.lp-row {
  gap: 10px;
  padding: 0 6px 0 8px;
}
.lp-row[data-hot] {
  background: var(--iris-soft);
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
