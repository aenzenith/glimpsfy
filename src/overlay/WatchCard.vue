<script setup lang="ts">
// The card of the area watch beside the selection: what to wait for, what to do then, and, while
// another watch runs, whether this area takes its place. It starts from the last watch's plan
// (Settings › general.watch); the core closes the capture once the watch runs.
import { computed, nextTick, ref } from "vue";

import GIcon from "../components/GIcon.vue";
import SwitchControl from "../components/SwitchControl.vue";
import { capture_watch, capture_watch_start, type CaptureId, type DisplayId, type OverlayWindow } from "../lib/api/capture";
import { ApiError } from "../lib/api/core";
import { settings_get } from "../lib/api/settings";
import { t, type Key } from "../lib/i18n";
import { can } from "../lib/platform";
import type { WatchCondition, WatchPlan } from "../lib/settings";
import { ranFor } from "../lib/watch";
import type { Rect, Size } from "./layout";
import { besideSelection } from "./layout";

const props = defineProps<{ sel: Rect; view: Size; captureId: CaptureId; displayId: DisplayId; windows: OverlayWindow[] }>();
const emit = defineEmits<{ cancel: []; failed: [error: unknown] }>();

const CONDITIONS: { id: WatchCondition; label: Key }[] = [
  { id: "text", label: "watch.card.text" },
  { id: "change", label: "watch.card.change" },
  { id: "still", label: "watch.card.still" },
];
/** The times without movement the arrows step through. */
const STILL = [5, 10, 15, 30, 60, 120, 300, 600];
const MAX_TEXT = 120;

/** `replace` asks whether the watch on `running` gives way. */
const open = ref<"card" | "replace" | null>(null);
const plan = ref<WatchPlan>({ condition: "text", text: "", stillSeconds: 30, capture: true, sound: true });
const running = ref("");
const starting = ref(false);
const at = ref({ x: -9999, y: -9999 });
const root = ref<HTMLElement | null>(null);
/** The text's field, which comes and goes with its condition. */
let field: HTMLInputElement | null = null;
const keepField = (el: unknown) => void (field = el instanceof HTMLInputElement ? el : null);

const ready = computed(() => plan.value.condition !== "text" || plan.value.text.trim() !== "");

/** Whether the area lies in one window, as the core decides it (`retake::holding`): the frontmost
 * window it touches has to hold all of it. */
const inWindow = computed(() => {
  if (!can("livePin")) return false;
  const { x, y, w, h } = props.sel;
  const edge = 2;
  const [ix, iy] = [Math.min(edge, w / 4), Math.min(edge, h / 4)];
  const touched = props.windows.find(
    ({ rect: r }) => r.x < x + w - ix && r.x + r.width > x + ix && r.y < y + h - iy && r.y + r.height > y + iy,
  )?.rect;
  return !!touched && x >= touched.x - edge && y >= touched.y - edge && x + w <= touched.x + touched.width + edge && y + h <= touched.y + touched.height + edge;
});
const hints = computed(() => [
  ...(plan.value.condition === "text" ? [] : [t("watch.card.narrow")]),
  ...(inWindow.value ? [] : [t("watch.card.screen")]),
]);

/** Counts the openings, so an answer for a card that was closed meanwhile opens nothing. */
let opening = 0;
async function show(): Promise<void> {
  const mine = ++opening;
  try {
    const { watch } = (await settings_get()).general;
    if (mine === opening && watch) plan.value = { ...watch };
  } catch (error) {
    console.warn("settings_get", error);
  }
  if (mine !== opening) return;
  open.value = "card";
  await place(true);
  focusCard();
}

/** Puts the card beside the selection. `fresh` hides it until it was measured. */
async function place(fresh = false): Promise<void> {
  if (fresh) at.value = { x: -9999, y: -9999 };
  await nextTick();
  if (root.value) at.value = besideSelection(props.sel, props.view, { w: root.value.offsetWidth, h: root.value.offsetHeight });
}

function focusCard(): void {
  if (plan.value.condition === "text" && open.value === "card") {
    field?.focus({ preventScroll: true });
    field?.select();
  } else root.value?.focus({ preventScroll: true });
}

function close(): void {
  opening++;
  open.value = null;
}

function cancel(): void {
  // "No" to the second watch goes back to the card, whose choices are still there.
  if (open.value === "replace") {
    open.value = "card";
    void place().then(focusCard);
    return;
  }
  close();
  emit("cancel");
}

async function choose(condition: WatchCondition): Promise<void> {
  plan.value.condition = condition;
  await place();
  focusCard();
}

/** The steps are whole minutes from one on. */
const stillFor = (seconds: number) => (seconds >= 60 && seconds % 60 === 0 ? t("watch.time.m", { m: seconds / 60 }) : ranFor(seconds));

function step(by: number): void {
  const now = STILL.findIndex((s) => s >= plan.value.stillSeconds);
  plan.value.stillSeconds = STILL[Math.min(STILL.length - 1, Math.max(0, (now < 0 ? STILL.length - 1 : now) + by))];
}

async function start(replace = false): Promise<void> {
  if (starting.value || !ready.value) return;
  starting.value = true;
  const { x, y, w, h } = props.sel;
  try {
    if (!replace) {
      const watch = await capture_watch();
      if (watch?.running) return await ask(watch.label);
    }
    await capture_watch_start({ captureId: props.captureId, displayId: props.displayId, rect: { x, y, width: w, height: h } }, { ...plan.value }, replace);
    close();
  } catch (error) {
    // Another watch began since it was asked.
    if (error instanceof ApiError && error.code === "busy") return await ask((await capture_watch().catch(() => null))?.label ?? "");
    open.value = "card";
    await place();
    emit("failed", error);
  } finally {
    starting.value = false;
  }
}

async function ask(label: string): Promise<void> {
  running.value = label;
  open.value = "replace";
  await place();
  root.value?.focus({ preventScroll: true });
}

/** A key while the card is open; answers whether the card used it. The page's own one-letter
 * keys rest meanwhile. */
function key(e: KeyboardEvent): boolean {
  const target = e.target;
  if (e.key === "Escape") cancel();
  else if (e.isComposing) return false;
  else if (e.key === "Enter") {
    // A focused button is pressed, not the card.
    if (target instanceof HTMLButtonElement && root.value?.contains(target)) return false;
    void start(open.value === "replace");
  } else if (open.value === "card" && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
    const now = CONDITIONS.findIndex((c) => c.id === plan.value.condition);
    const next = CONDITIONS[now + (e.key === "ArrowDown" ? 1 : -1)];
    if (next) void choose(next.id);
  } else if (open.value === "card" && plan.value.condition === "still" && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
    step(e.key === "ArrowRight" ? 1 : -1);
  } else return false;
  return true;
}
/** Keys pressed inside the card never reach the page behind it. */
function onKey(e: KeyboardEvent): void {
  e.stopPropagation();
  if (key(e)) e.preventDefault();
}

defineExpose({ show, close, key, open });
</script>

<template>
  <div
    v-if="open"
    ref="root"
    class="g-glass wc-card"
    :role="open === 'replace' ? 'alertdialog' : 'dialog'"
    aria-labelledby="wc-title"
    :aria-describedby="open === 'replace' ? 'wc-text' : undefined"
    tabindex="-1"
    :style="{ left: `${at.x}px`, top: `${at.y}px` }"
    @mousedown.stop
    @dblclick.stop
    @keydown="onKey"
  >
    <template v-if="open === 'replace'">
      <b id="wc-title" class="wc-title">{{ t("watch.replace.title") }}</b>
      <p id="wc-text" class="wc-text">{{ t("watch.replace.text", { label: running }) }}</p>
      <div class="wc-actions">
        <button type="button" class="g-button" @click="cancel">{{ t("watch.card.cancel") }}</button>
        <button type="button" class="g-button" data-variant="primary" :disabled="starting" @click="start(true)">{{ t("watch.replace.yes") }}</button>
      </div>
    </template>
    <template v-else>
      <b id="wc-title" class="wc-title">{{ t("watch.card.title") }}</b>
      <div role="radiogroup" aria-labelledby="wc-title">
        <template v-for="condition in CONDITIONS" :key="condition.id">
          <div class="wc-line">
            <button type="button" class="g-pop-item wc-row" role="radio" :aria-checked="plan.condition === condition.id" @click="choose(condition.id)">
              <GIcon class="g-pop-check" name="check" :size="16" />
              <span class="g-pop-name">{{ t(condition.label) }}</span>
              <span v-if="condition.id === 'still' && plan.condition !== 'still'" class="wc-time">{{ stillFor(plan.stillSeconds) }}</span>
            </button>
            <span v-if="condition.id === 'still' && plan.condition === 'still'" class="wc-step">
              <button type="button" class="g-btn" data-size="small" :aria-label="t('watch.card.less')" :disabled="plan.stillSeconds <= STILL[0]" @click="step(-1)"><GIcon name="minus" :size="16" /></button>
              <span class="wc-time" role="status">{{ stillFor(plan.stillSeconds) }}</span>
              <button type="button" class="g-btn" data-size="small" :aria-label="t('watch.card.more')" :disabled="plan.stillSeconds >= STILL[STILL.length - 1]" @click="step(1)"><GIcon name="plus" :size="16" /></button>
            </span>
          </div>
          <input
            v-if="condition.id === 'text' && plan.condition === 'text'"
            :ref="keepField"
            v-model="plan.text"
            class="wc-field"
            type="text"
            spellcheck="false"
            autocomplete="off"
            :maxlength="MAX_TEXT"
            :placeholder="t('watch.card.textLabel')"
            :aria-label="t('watch.card.textLabel')"
          />
        </template>
      </div>
      <p v-for="hint in hints" :key="hint" class="wc-hint">{{ hint }}</p>
      <div class="g-pop-sep" role="separator"></div>
      <label class="g-pop-row">
        <span class="g-pop-label">{{ t("watch.card.capture") }}</span>
        <SwitchControl v-model="plan.capture" />
      </label>
      <label v-if="can('shutterSound')" class="g-pop-row">
        <span class="g-pop-label">{{ t("watch.card.sound") }}</span>
        <SwitchControl v-model="plan.sound" />
      </label>
      <div class="wc-actions">
        <button type="button" class="g-button" @click="cancel">{{ t("watch.card.cancel") }}</button>
        <button type="button" class="g-button" data-variant="primary" :disabled="!ready || starting" @click="start()">{{ t("watch.card.start") }}</button>
      </div>
    </template>
  </div>
</template>

<style scoped>
.wc-card {
  position: absolute;
  z-index: 13;
  box-sizing: border-box;
  width: 340px;
  padding: 14px 12px 12px;
  border-radius: var(--radius-popover);
  cursor: default;
  outline: 0;
}
.wc-title {
  display: block;
  margin: 0 4px 6px;
  font: var(--type-title);
}
.wc-text {
  margin: -2px 4px 0;
  font: var(--type-body);
  color: var(--text-muted);
}
.wc-line {
  position: relative;
  display: flex;
  align-items: center;
}
.wc-row {
  flex: 1;
  min-width: 0;
  padding: 0 6px 0 4px;
}
.wc-row[aria-checked="true"] .g-pop-check {
  color: var(--text);
}
.wc-time {
  font: var(--type-num);
  color: var(--text-muted);
  white-space: nowrap;
}
.wc-step {
  position: absolute;
  right: 0;
  display: inline-flex;
  align-items: center;
  gap: 2px;
}
.wc-step > .wc-time {
  min-width: 44px;
  text-align: center;
}
.wc-field {
  display: block;
  box-sizing: border-box;
  width: calc(100% - 32px);
  height: 32px;
  margin: 4px 4px 8px 28px;
  padding: 0 11px;
  border: 0;
  border-radius: var(--radius-field);
  background: rgba(0, 0, 0, 0.28);
  color: var(--text);
  font: var(--type-text);
  box-shadow: inset 0 0 0 var(--hairline) rgba(255, 255, 255, 0.28);
  outline: 0;
  user-select: text;
  -webkit-user-select: text;
}
.wc-field:focus {
  box-shadow: inset 0 0 0 1.5px var(--iris-text);
}
.wc-field::placeholder {
  color: var(--text-muted);
  opacity: 1;
}
.wc-hint {
  margin: 4px 4px 6px 28px;
  font: var(--type-body);
  color: var(--text-muted);
}
.wc-actions {
  display: flex;
  gap: 6px;
  margin-top: 10px;
}
.wc-actions > .g-button {
  flex: 1 1 0;
}
</style>
