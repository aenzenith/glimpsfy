<script setup lang="ts">
// The notes of a marking for an agent (`marking.ts`), beside the selection: one row per numbered
// box with its note and the text under the box, then Cancel and Send. Return ends a note,
// ⇧Return breaks its line, Tab goes to the next one, ⌘Return sends and Esc leaves the note. The
// panel moves by its title, since over a selection as large as the screen it covers a part of it.
import { computed, nextTick, ref, watch } from "vue";

import { contrastInk, cssOf, inkHex } from "../annotate/style";
import GIcon from "../components/GIcon.vue";
import { agentName } from "../lib/agents";
import type { MarkingFor } from "../lib/api/marks";
import { t } from "../lib/i18n";
import { chord, commandHeld } from "../lib/keys";
import type { Row } from "./marking";

const props = defineProps<{
  rows: Row[];
  who: MarkingFor | null;
  /** The mark whose note is typed. */
  active: string | null;
  sending: boolean;
}>();
const emit = defineEmits<{
  "update:active": [id: string | null];
  write: [id: string, note: string];
  remove: [id: string];
  /** The box of a row to frame on the screen, or none. */
  point: [box: string | null];
  cancel: [];
  send: [];
}>();

/** The longest note the core keeps whole. */
const NOTE_MAX = 4000;

const root = ref<HTMLElement | null>(null);
const sendButton = ref<HTMLButtonElement | null>(null);

const title = computed(() => {
  const agent = props.who?.asked ? agentName(props.who.agent) : t("overlay.mark.anyAgent");
  const n = props.rows.length;
  if (n === 0) return t("overlay.mark.titleEmpty", { agent });
  return n === 1 ? t("overlay.mark.title.one", { agent }) : t("overlay.mark.title.other", { agent, n });
});

const field = (id: string) => root.value?.querySelector<HTMLTextAreaElement>(`textarea[data-mark="${CSS.escape(id)}"]`) ?? null;

watch(
  () => props.active,
  async (id) => {
    if (!id) return;
    await nextTick();
    const el = field(id);
    if (!el || document.activeElement === el) return;
    el.focus();
    el.scrollIntoView({ block: "nearest" });
  },
);

function blurred(id: string): void {
  if (props.active === id) emit("update:active", null);
}

function key(e: KeyboardEvent): void {
  // The overlay's own keys stay out of the note, and a Return that ends an input method's
  // composition belongs to the note.
  e.stopPropagation();
  if (e.isComposing || e.keyCode === 229) return;
  if (e.key === "Enter" && commandHeld(e)) {
    e.preventDefault();
    if (!e.repeat) emit("send");
  } else if (e.key === "Escape" || (e.key === "Enter" && !e.shiftKey && e.target instanceof HTMLTextAreaElement)) {
    e.preventDefault();
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  }
}

// ------------------------------------------------------------------------------------- moving

const shift = ref({ x: 0, y: 0 });
function grab(e: PointerEvent): void {
  if (e.button !== 0 || !root.value) return;
  const head = e.currentTarget as HTMLElement;
  head.setPointerCapture(e.pointerId);
  const box = root.value.getBoundingClientRect();
  const from = { x: e.clientX, y: e.clientY, ...{ left: shift.value.x, top: shift.value.y } };
  const move = (m: PointerEvent) => {
    const dx = Math.max(8 - box.left, Math.min(window.innerWidth - 8 - box.right, m.clientX - from.x));
    const dy = Math.max(8 - box.top, Math.min(window.innerHeight - 48 - box.top, m.clientY - from.y));
    shift.value = { x: from.left + dx, y: from.top + dy };
  };
  const drop = () => {
    head.removeEventListener("pointermove", move);
    head.removeEventListener("pointerup", drop);
    head.removeEventListener("pointercancel", drop);
  };
  head.addEventListener("pointermove", move);
  head.addEventListener("pointerup", drop);
  head.addEventListener("pointercancel", drop);
}

/** The Send button's place in the window, which the core checks the click against. */
function sendRect(): { x: number; y: number; width: number; height: number } {
  const r = sendButton.value?.getBoundingClientRect();
  return r ? { x: r.x, y: r.y, width: r.width, height: r.height } : { x: 0, y: 0, width: 0, height: 0 };
}

defineExpose({ sendRect });
</script>

<template>
  <div
    ref="root"
    class="g-glass m-panel"
    role="dialog"
    :aria-label="title"
    :style="{ transform: `translate(${shift.x}px, ${shift.y}px)` }"
    @mousedown.stop
    @dblclick.stop
    @keydown="key"
  >
    <div class="m-head" @pointerdown="grab">
      <div class="m-title">{{ title }}</div>
      <div v-if="who?.question" class="m-question">{{ t("agent.quote", { text: who.question }) }}</div>
    </div>
    <p v-if="!rows.length" class="m-hint">{{ t("overlay.mark.hint") }}</p>
    <ul v-else class="m-list">
      <li
        v-for="row in rows"
        :key="row.id"
        class="m-row"
        :data-active="active === row.id || undefined"
        @pointerenter="emit('point', row.box)"
        @pointerleave="emit('point', null)"
        @click="emit('update:active', row.id)"
      >
        <span class="m-num" :style="{ background: cssOf(row.color), color: inkHex(contrastInk(row.color)) }" aria-hidden="true">{{ row.number }}</span>
        <div class="m-note">
          <!-- The hidden copy of the note gives the field its height, so no line of it is cut. -->
          <div class="m-grow" :data-note="`${row.note} `">
            <textarea
              :data-mark="row.id"
              rows="1"
              :value="row.note"
              :maxlength="NOTE_MAX"
              :placeholder="t('overlay.mark.placeholder')"
              :aria-label="t('overlay.mark.note', { n: row.number })"
              autocomplete="off"
              spellcheck="false"
              @input="emit('write', row.id, ($event.target as HTMLTextAreaElement).value)"
              @focus="emit('update:active', row.id)"
              @blur="blurred(row.id)"
            />
          </div>
          <div v-if="row.text" class="m-under">{{ row.text }}</div>
        </div>
        <button
          type="button"
          class="g-btn m-remove"
          data-size="small"
          :aria-label="t('overlay.mark.remove', { n: row.number })"
          :title="t('overlay.mark.remove', { n: row.number })"
          @click.stop="emit('remove', row.id)"
        >
          <GIcon name="close" :size="16" />
        </button>
      </li>
    </ul>
    <div class="m-acts">
      <button type="button" class="g-button" @click="emit('cancel')"><span>{{ t("overlay.mark.cancel") }}</span></button>
      <button ref="sendButton" type="button" class="g-button" data-variant="primary" :disabled="!rows.length || sending" @click="emit('send')">
        <span>{{ sending ? t("overlay.mark.sending") : t("overlay.mark.send") }}</span
        ><kbd v-if="!sending" class="g-kbd">{{ chord("⌘↩") }}</kbd>
      </button>
    </div>
  </div>
</template>

<style scoped>
.m-panel {
  display: flex;
  flex-direction: column;
  width: 400px;
  min-height: 0;
  padding: 6px;
  border-radius: var(--radius-card);
}
.m-head {
  flex: none;
  padding: 8px 10px 6px;
  cursor: grab;
  touch-action: none;
}
.m-head:active {
  cursor: grabbing;
}
.m-title {
  font: var(--type-title);
  color: var(--text);
  overflow-wrap: anywhere;
}
.m-question,
.m-hint {
  font: var(--type-body);
  color: var(--text-muted);
  overflow-wrap: anywhere;
}
.m-question {
  margin-top: 2px;
}
.m-hint {
  margin: 0;
  padding: 0 10px 10px;
}
.m-list {
  flex: 1 1 auto;
  min-height: 0;
  margin: 0;
  padding: 0;
  overflow-y: auto;
  overscroll-behavior: contain;
  list-style: none;
}
.m-row {
  display: grid;
  grid-template-columns: 20px minmax(0, 1fr) 24px;
  column-gap: 4px;
  align-items: start;
  padding: 6px 4px 6px 10px;
  border-radius: var(--radius-lens);
  cursor: text;
}
.m-row:hover,
.m-row[data-active] {
  background: var(--surface-hover);
}
.m-num {
  display: grid;
  place-items: center;
  min-width: 20px;
  height: 20px;
  margin-top: 4px;
  border-radius: 10px;
  font: 700 11px/1 var(--font);
  font-variant-numeric: tabular-nums;
}
.m-note {
  min-width: 0;
}
.m-grow {
  display: grid;
}
.m-grow::after,
.m-grow > textarea {
  grid-area: 1 / 1;
  box-sizing: border-box;
  width: 100%;
  min-width: 0;
  margin: 0;
  padding: 5px 9px;
  border: 0;
  font: var(--type-label);
  letter-spacing: inherit;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.m-grow::after {
  content: attr(data-note);
  visibility: hidden;
}
.m-grow > textarea {
  height: 100%;
  overflow: hidden;
  resize: none;
  border-radius: var(--radius-field);
  background: transparent;
  color: var(--text);
  outline: 0;
  user-select: text;
  -webkit-user-select: text;
}
.m-grow > textarea::placeholder {
  color: var(--text-muted);
  opacity: 1;
}
.m-row[data-active] .m-grow > textarea {
  box-shadow: inset 0 0 0 1.5px var(--iris-text);
}
/* The text under the box takes two lines and no more. */
.m-under {
  padding: 1px 9px 2px;
  font: var(--type-body);
  color: var(--text-muted);
  overflow: hidden;
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow-wrap: anywhere;
}
.m-remove {
  margin-top: 3px;
  color: var(--text-muted);
  opacity: 0;
}
.m-row:hover .m-remove,
.m-row[data-active] .m-remove,
.m-remove:focus-visible {
  opacity: 1;
}
.m-acts {
  display: flex;
  flex: none;
  gap: 6px;
  margin-top: 8px;
}
.m-acts > .g-button {
  flex: 1;
  min-width: 0;
}
.m-acts > .g-button > span {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
