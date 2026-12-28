<script setup lang="ts">
// The capture shelf (src-tauri/src/shelf.rs): a dark glass panel at the screen's edge that holds
// the captures taken one after another. The core owns the list and the window's place; this page
// draws what `shelf://changed` brings, measures its glass (`shelf_fit`) and sends the gestures
// back.
//
// A thumbnail that is dragged inside the panel changes its place, and one that leaves the panel
// goes on as a file; the count in the header drags them all, and the rest of the header moves the
// panel. ⌘-click selects, and the buttons at the bottom then act on the selected ones only. From
// the keyboard ↑ ↓ walk, ⌥↑ ⌥↓ move an image, Space selects, ⌫ takes off, ⌘A ⌘C ⌘S do what they
// say, and Esc drops the selection and then gives the keyboard back. A click takes the keyboard
// from the app in front, so every action that is over gives it back.
import { Menu, MenuItem, PredefinedMenuItem } from "@tauri-apps/api/menu";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { computed, nextTick, onMounted, onUnmounted, reactive, ref } from "vue";

import GIcon from "../components/GIcon.vue";
import { on } from "../lib/api/core";
import { send_copy_path, send_list_targets, send_to_app, type SendSource } from "../lib/api/send";
import {
  onShelfChanged,
  shelf_close,
  shelf_collapse,
  shelf_combine,
  shelf_copy,
  shelf_drag_out,
  shelf_drop,
  shelf_fit,
  shelf_grab,
  shelf_image,
  shelf_move,
  shelf_pull,
  shelf_release,
  shelf_remove,
  shelf_save,
  shelf_state,
  type ShelfItem,
  type ShelfView,
} from "../lib/api/shelf";
import { window_open_settings } from "../lib/api/windows";
import { SETTINGS_CHANGED } from "../lib/events";
import { language, t } from "../lib/i18n";
import { keyLetter } from "../lib/key-letter";
import { can, isMac } from "../lib/platform";

/** The pointer moves this far with the button down before a press becomes a drag. */
const SLOP = 4;
/** A thumbnail dragged this far past the panel's edge leaves it as a file. */
const LEAVE = 10;
/** A thumbnail's height with the gap above it, which is one place in the list. */
const PITCH = 104;
/** How long the pointer rests on a button before its name shows (the kit's tip delay). */
const TIP_MS = 500;
const DONE_MS = 1200;

if (can("nativeGlass")) document.documentElement.dataset.glass = "native";
else document.documentElement.classList.add("no-blur");

const view = ref<ShelfView | null>(null);
const glass = ref<HTMLElement | null>(null);
const list = ref<HTMLElement | null>(null);
const pictures = reactive(new Map<number, string>());
const selected = ref<ReadonlySet<number>>(new Set());
/** The image the keyboard is on. */
const current = ref<number | null>(null);
const copied = ref(false);

const items = computed(() => view.value?.items ?? []);
const collapsed = computed(() => !!view.value?.collapsed);
/** What the buttons act on: the selected images, in the shelf's order, or all of them. */
const chosen = computed(() => {
  const picked = items.value.filter((item) => selected.value.has(item.id));
  return picked.length ? picked : items.value;
});
const ids = (list: ShelfItem[]) => list.map((item) => item.id);
/** An empty list stands for the whole shelf, also for what is added while the call is on its way. */
const target = () => (selected.value.size ? ids(chosen.value) : []);

const title = computed(() => {
  const n = items.value.length;
  if (!n) return t("shelf.empty");
  if (selected.value.size) return t("shelf.selected", { n: selected.value.size, total: n });
  return n === 1 ? t("shelf.count.one") : t("shelf.count.other", { n });
});

// ------------------------------------------------------------------------------------ the view

function show(next: ShelfView): void {
  const before = view.value?.items.length ?? 0;
  view.value = next;
  const there = new Set(ids(next.items));
  if ([...selected.value].some((id) => !there.has(id))) selected.value = new Set([...selected.value].filter((id) => there.has(id)));
  if (current.value !== null && !there.has(current.value)) current.value = null;
  if (lift.value && !there.has(lift.value.id)) endLift();
  // Images that left from above moved the held one up, and its drop counts from where it is now.
  if (press) {
    const index = next.items.findIndex((item) => item.id === press!.id);
    if (index >= 0) {
      press.index = index;
      if (lift.value) {
        lift.value = { ...lift.value, from: index };
        void nextTick(follow);
      }
    }
  }
  for (const [id, url] of pictures) {
    if (there.has(id)) continue;
    URL.revokeObjectURL(url);
    pictures.delete(id);
  }
  for (const item of next.items) void load(item.id);
  void fit().then(() => {
    // A capture that has just come shows itself, whatever part of the list is in view. A list that
    // was not there before starts at its first image.
    if (before && next.items.length > before && list.value && !lift.value) list.value.scrollTop = list.value.scrollHeight;
  });
}

const loading = new Set<number>();
async function load(id: number): Promise<void> {
  if (pictures.has(id) || loading.has(id)) return;
  loading.add(id);
  try {
    const bytes = await shelf_image(id);
    // A picture with transparency is a PNG, any other a JPEG.
    const type = new Uint8Array(bytes, 0, 1)[0] === 0x89 ? "image/png" : "image/jpeg";
    const url = URL.createObjectURL(new Blob([bytes], { type }));
    if (items.value.some((item) => item.id === id)) pictures.set(id, url);
    else URL.revokeObjectURL(url);
  } catch (error) {
    console.warn("shelf_image", error);
  } finally {
    loading.delete(id);
  }
}

/** Measures the glass. The core puts the window under it, and shows it the first time. */
async function fit(): Promise<void> {
  await nextTick();
  const box = glass.value;
  if (!box || !view.value?.open) return;
  const radius = parseFloat(getComputedStyle(box).borderTopLeftRadius) || 0;
  await shelf_fit(box.offsetWidth, box.offsetHeight, radius).catch((error) => console.warn("shelf_fit", error));
}

// ------------------------------------------------------------------------------------ the tip

/** The name of the button under the pointer. It lies across the panel, over the last images,
 * because the window is too narrow for a tip beside a button. */
const tip = ref<string | null>(null);
let tipTimer: ReturnType<typeof setTimeout> | undefined;

function hint(text: string, now = false): void {
  clearTimeout(tipTimer);
  if (now) tip.value = text;
  else tipTimer = setTimeout(() => (tip.value = text), TIP_MS);
}

function unhint(): void {
  clearTimeout(tipTimer);
  tip.value = null;
}

// --------------------------------------------------------------------------------- the buttons

/** The core tells a failure in a toast of its own. */
function run(what: string, call: Promise<unknown>): Promise<boolean> {
  return call.then(
    () => true,
    (error) => {
      console.warn(what, error);
      return false;
    },
  );
}

let copiedTimer: ReturnType<typeof setTimeout> | undefined;
async function copy(list = target()): Promise<void> {
  if (!(await run("shelf_copy", shelf_copy(list)))) return;
  copied.value = true;
  clearTimeout(copiedTimer);
  copiedTimer = setTimeout(() => (copied.value = false), DONE_MS);
}

let saving = false;
async function save(list = target()): Promise<void> {
  // A second click would save every image twice.
  if (saving) return;
  saving = true;
  await run("shelf_save", shelf_save(list));
  saving = false;
}

/** Why the images cannot be combined, or `null` when they can. */
const combineOff = computed(() => {
  if (chosen.value.some((item) => !item.inHistory)) return t(view.value?.historyOn ? "shelf.combineOther" : "shelf.combineHistoryOff");
  return chosen.value.length < 2 ? t("shelf.combineTwo") : null;
});

function combine(): void {
  if (combineOff.value) return hint(combineOff.value, true);
  void run("shelf_combine", shelf_combine(ids(chosen.value)));
}

function clear(): void {
  const list = target();
  selected.value = new Set();
  void run("shelf_remove", shelf_remove(list, true));
}

function takeOff(list: number[]): void {
  if (list.length) void run("shelf_remove", shelf_remove(list, false));
}

/** The send list as a menu of the system, which can be wider than the panel. */
async function openSend(): Promise<void> {
  const source: SendSource = { kind: "shelf", ids: ids(chosen.value) };
  try {
    const targets = await send_list_targets();
    const rows: (MenuItem | PredefinedMenuItem)[] = [await MenuItem.new({ text: t("send.copyPath"), action: () => void run("send_copy_path", send_copy_path(source, true)) })];
    if (targets.targets.length) rows.push(await PredefinedMenuItem.new({ item: "Separator" }));
    for (const app of targets.targets) {
      const text = app.installed ? app.name : `${app.name} · ${t("send.missing")}`;
      rows.push(await MenuItem.new({ text, enabled: app.installed, action: () => void run("send_to_app", send_to_app(source, app.bundleId, true)) }));
    }
    rows.push(await PredefinedMenuItem.new({ item: "Separator" }));
    rows.push(await MenuItem.new({ text: t("send.editTargets"), action: () => void run("window_open_settings", window_open_settings("output")) }));
    await (await Menu.new({ items: rows })).popup();
  } catch (error) {
    console.warn("shelf send", error);
  }
}

type Button = { key: string; icon: string; label: string; off?: boolean; run: () => void };
const buttons = computed<Button[]>(() => {
  const some = selected.value.size > 0;
  return [
    { key: "copy", icon: copied.value ? "check" : "copy", label: t(copied.value ? "shelf.copied" : some ? "shelf.copySelected" : "shelf.copyAll"), run: () => void copy() },
    { key: "combine", icon: "combine", label: combineOff.value ?? t("shelf.combine"), off: !!combineOff.value, run: combine },
    can("sendToApp")
      ? { key: "send", icon: "send", label: t("send.send"), run: () => void openSend() }
      : { key: "path", icon: "path", label: t("send.copyPath"), run: () => void run("send_copy_path", send_copy_path({ kind: "shelf", ids: ids(chosen.value) }, true)) },
    { key: "save", icon: "save", label: t("shelf.save"), run: () => void save() },
    { key: "clear", icon: "trash", label: t(some ? "shelf.remove" : "shelf.clear"), run: clear },
  ];
});

// ------------------------------------------------------------------------------- the thumbnails

/** The image being moved: how far the pointer took it, and the place it would take. */
const lift = ref<{ id: number; from: number; to: number; dy: number } | null>(null);
let press: { id: number; index: number; x: number; y: number; scroll: number; mod: boolean; pointer: number; at: { x: number; y: number } } | null = null;
let scroller = 0;

const modifier = (event: MouseEvent | KeyboardEvent) => (isMac() ? event.metaKey : event.ctrlKey);

function toggle(id: number): void {
  const next = new Set(selected.value);
  if (!next.delete(id)) next.add(id);
  selected.value = next;
}

function thumbDown(event: PointerEvent, item: ShelfItem, index: number): void {
  // On a Mac ⌃-click is the right button.
  if (event.button !== 0 || (isMac() && event.ctrlKey)) return;
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  const at = { x: event.clientX, y: event.clientY };
  press = { id: item.id, index, ...at, scroll: list.value?.scrollTop ?? 0, mod: modifier(event), pointer: event.pointerId, at };
}

function thumbMove(event: PointerEvent): void {
  if (!press || !(event.buttons & 1)) return endLift();
  press.at = { x: event.clientX, y: event.clientY };
  if (!lift.value && Math.hypot(event.clientX - press.x, event.clientY - press.y) <= SLOP) return;
  unhint();
  const box = glass.value!.getBoundingClientRect();
  const out = event.clientX < box.left - LEAVE || event.clientX > box.right + LEAVE || event.clientY < box.top - LEAVE || event.clientY > box.bottom + LEAVE;
  if (out && can("dragOut")) {
    // One of the selected images brings the others with it.
    const taken = selected.value.has(press.id) ? target() : [press.id];
    endLift();
    // The native drag takes over while the button is still down.
    void run("shelf_drag_out", shelf_drag_out(taken));
    return;
  }
  lift.value ??= { id: press.id, from: press.index, to: press.index, dy: 0 };
  follow();
  if (!scroller) scroller = requestAnimationFrame(scroll);
}

/** Where the lifted image is, from the pointer and what the list scrolled meanwhile. */
function follow(): void {
  if (!press || !lift.value || !list.value) return;
  const dy = press.at.y - press.y + (list.value.scrollTop - press.scroll);
  const to = Math.min(items.value.length - 1, Math.max(0, lift.value.from + Math.round(dy / PITCH)));
  lift.value = { ...lift.value, dy, to };
}

/** The list scrolls while an image is held at its end. */
function scroll(): void {
  scroller = 0;
  if (!press || !lift.value || !list.value) return;
  const box = list.value.getBoundingClientRect();
  const step = press.at.y < box.top + 24 ? -6 : press.at.y > box.bottom - 24 ? 6 : 0;
  if (step) {
    list.value.scrollTop += step;
    follow();
  }
  scroller = requestAnimationFrame(scroll);
}

function endLift(): void {
  press = null;
  lift.value = null;
  cancelAnimationFrame(scroller);
  scroller = 0;
}

function thumbUp(event: PointerEvent): void {
  if (!press) return;
  const { id, mod } = press;
  const moved = lift.value;
  endLift();
  if (event.type === "pointercancel") return;
  if (moved) {
    if (moved.to !== moved.from) moveTo(id, moved.to);
    // The gesture is over, and the user goes on in the app in front.
    void shelf_release().catch(() => {});
    return;
  }
  current.value = id;
  if (mod) toggle(id);
  else selected.value = new Set();
}

/** Puts an image at a place; the list shows it at once and the core's answer confirms it. */
function moveTo(id: number, to: number): void {
  const now = view.value;
  if (!now) return;
  const rest = now.items.filter((item) => item.id !== id);
  const item = now.items.find((item) => item.id === id);
  if (!item) return;
  const before = rest[to]?.id ?? null;
  rest.splice(to, 0, item);
  view.value = { ...now, items: rest };
  void run("shelf_move", shelf_move(id, before));
}

/** How far an image stands from its place while another one is moved over it. */
function shift(index: number, id: number): string | undefined {
  const l = lift.value;
  if (!l) return undefined;
  if (l.id === id) return `translateY(${l.dy}px) rotate(-1.5deg)`;
  if (l.from < index && index <= l.to) return `translateY(${-PITCH}px)`;
  if (l.to <= index && index < l.from) return `translateY(${PITCH}px)`;
  return undefined;
}

/** The number an image has now, or would have where it is held. */
function numberOf(index: number, id: number): number {
  const l = lift.value;
  if (!l) return index + 1;
  if (l.id === id) return l.to + 1;
  if (l.from < index && index <= l.to) return index;
  if (l.to <= index && index < l.from) return index + 2;
  return index + 1;
}

async function thumbMenu(event: MouseEvent, item: ShelfItem, index: number): Promise<void> {
  event.preventDefault();
  endLift();
  const inside = selected.value.has(item.id);
  const list = inside ? ids(chosen.value) : [item.id];
  try {
    const menu = await Menu.new({
      items: [
        await MenuItem.new({ text: t(list.length > 1 ? "shelf.copySelected" : "shelf.copyOne"), action: () => void copy(list) }),
        await MenuItem.new({ text: t("shelf.save"), action: () => void save(list) }),
        await PredefinedMenuItem.new({ item: "Separator" }),
        await MenuItem.new({ text: t("shelf.moveUp"), enabled: index > 0, action: () => moveTo(item.id, index - 1) }),
        await MenuItem.new({ text: t("shelf.moveDown"), enabled: index < items.value.length - 1, action: () => moveTo(item.id, index + 1) }),
        await PredefinedMenuItem.new({ item: "Separator" }),
        await MenuItem.new({ text: t("shelf.remove"), action: () => takeOff(list) }),
      ],
    });
    await menu.popup();
  } catch (error) {
    console.warn("shelf menu", error);
  }
}

// ---------------------------------------------------------------------------------- the header

type Hold = { x: number; y: number; what: "all" | "panel" | "tab"; state: "pressed" | "asking" | "moving" };
let hold: Hold | null = null;
let pulling = false;

function headDown(event: PointerEvent, what: Hold["what"]): void {
  if (event.button !== 0) return;
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  hold = { x: event.screenX, y: event.screenY, what, state: "pressed" };
}

async function headMove(event: PointerEvent): Promise<void> {
  const held = hold;
  if (!held) return;
  if (!(event.buttons & 1)) return headUp();
  if (held.state === "moving") return pull();
  if (held.state !== "pressed" || Math.hypot(event.screenX - held.x, event.screenY - held.y) <= SLOP) return;
  unhint();
  held.state = "asking";
  if (held.what === "all" && can("dragOut")) {
    hold = null;
    void run("shelf_drag_out", shelf_drag_out(target()));
    return;
  }
  const grabbed = await shelf_grab().catch(() => false);
  if (!grabbed) {
    // Wayland tells no app where its windows are; the system moves the panel itself.
    if (hold === held) hold = null;
    void getCurrentWindow().startDragging().catch((error) => console.warn("startDragging", error));
    return;
  }
  if (hold === held) held.state = "moving";
  else void run("shelf_drop", shelf_drop());
}

/** One call is on its way at a time; the core reads where the pointer is itself. */
async function pull(): Promise<void> {
  if (pulling) return;
  pulling = true;
  await shelf_pull().catch((error) => console.warn("shelf_pull", error));
  pulling = false;
}

function headUp(): void {
  const held = hold;
  hold = null;
  if (!held) return;
  if (held.state === "moving") {
    void run("shelf_drop", shelf_drop()).then(() => shelf_release().catch(() => {}));
  } else if (held.state === "pressed" && held.what === "tab") {
    void run("shelf_collapse", shelf_collapse(false));
  }
}

// --------------------------------------------------------------------------------- the keyboard

function focusOn(index: number): void {
  const item = items.value[Math.min(items.value.length - 1, Math.max(0, index))];
  if (!item) return;
  current.value = item.id;
  void nextTick(() => {
    const thumb = list.value?.querySelector<HTMLElement>(`[data-id="${item.id}"]`);
    thumb?.focus();
    thumb?.scrollIntoView({ block: "nearest" });
  });
}

function onKey(event: KeyboardEvent): void {
  if (event.key === "Escape") {
    event.preventDefault();
    if (lift.value) endLift();
    else if (selected.value.size) selected.value = new Set();
    else void shelf_release().catch(() => {});
    return;
  }
  if (collapsed.value || !items.value.length) return;
  const index = items.value.findIndex((item) => item.id === current.value);
  if (event.key === "ArrowUp" || event.key === "ArrowDown") {
    event.preventDefault();
    const step = event.key === "ArrowUp" ? -1 : 1;
    const next = index + step;
    if (event.altKey) {
      if (index < 0 || next < 0 || next >= items.value.length) return;
      moveTo(items.value[index].id, next);
      focusOn(next);
    } else focusOn(index < 0 ? (step > 0 ? 0 : items.value.length - 1) : next);
    return;
  }
  const onThumb = (event.target as HTMLElement).closest?.("[data-id]");
  if (event.key === " " && onThumb && index >= 0) {
    event.preventDefault();
    toggle(items.value[index].id);
    return;
  }
  if (event.key === "Backspace" || event.key === "Delete") {
    event.preventDefault();
    if (selected.value.size) clear();
    else if (index >= 0) {
      takeOff([items.value[index].id]);
      const next = items.value[index + 1] ?? items.value[index - 1];
      if (next) focusOn(items.value.indexOf(next));
    }
    return;
  }
  if (!modifier(event) || event.altKey || event.shiftKey) return;
  const letter = keyLetter(event);
  if (letter === "a") selected.value = new Set(ids(items.value));
  else if (letter === "c") void copy();
  else if (letter === "s") void save();
  else return;
  event.preventDefault();
}

// ------------------------------------------------------------------------------------- wiring

const stops: (() => void)[] = [];
onMounted(async () => {
  window.addEventListener("keydown", onKey);
  let heard = false;
  stops.push(
    await onShelfChanged((next) => {
      heard = true;
      show(next);
    }),
    // The edge and the language are settings, and both move or resize the panel.
    await on<unknown>(SETTINGS_CHANGED, () => setTimeout(() => void fit(), 50)),
  );
  const first = await shelf_state();
  if (!heard) show(first);
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKey);
  stops.forEach((stop) => stop());
  for (const url of pictures.values()) URL.revokeObjectURL(url);
  clearTimeout(tipTimer);
  clearTimeout(copiedTimer);
  endLift();
});
</script>

<template>
  <div v-if="view" class="s-shelf-room" :lang="language">
    <button
      v-if="collapsed"
      ref="glass"
      type="button"
      class="g-glass s-shelf-tab"
      :aria-label="`${t('shelf.expand')} · ${title}`"
      @pointerdown="headDown($event, 'tab')"
      @pointermove="headMove"
      @pointerup="headUp"
      @pointercancel="headUp"
      @keydown.enter.prevent="shelf_collapse(false)"
      @keydown.space.prevent="shelf_collapse(false)"
    >
      <GIcon name="image" :size="20" />
      <span>{{ items.length }}</span>
    </button>

    <section v-else ref="glass" class="g-glass s-shelf" :aria-label="t('shelf.title')" :style="{ maxHeight: `${view.maxHeight}px` }">
      <header class="s-shelf-head" @pointerdown.self="headDown($event, 'panel')" @pointermove="headMove" @pointerup="headUp" @pointercancel="headUp">
        <span
          class="s-shelf-count"
          :data-drag="items.length ? '' : undefined"
          @pointerdown="headDown($event, items.length ? 'all' : 'panel')"
          @mouseenter="items.length && can('dragOut') && hint(t('shelf.dragAll'))"
          @mouseleave="unhint"
          >{{ title }}</span
        >
        <button
          type="button"
          class="g-btn"
          data-size="small"
          :aria-label="t(items.length ? 'shelf.collapse' : 'shelf.close')"
          @mouseenter="hint(t(items.length ? 'shelf.collapse' : 'shelf.close'))"
          @mouseleave="unhint"
          @click="unhint(), items.length ? run('shelf_collapse', shelf_collapse(true)) : run('shelf_close', shelf_close())"
        >
          <GIcon :name="items.length ? 'minus' : 'close'" :size="16" />
        </button>
      </header>

      <p v-if="!items.length" class="s-shelf-note">{{ t("shelf.emptyBody") }}</p>

      <ol v-else ref="list" class="s-shelf-list" role="listbox" aria-multiselectable="true" :aria-label="t('shelf.title')" :data-lifting="lift ? '' : undefined">
        <li
          v-for="(item, index) in items"
          :key="item.id"
          class="s-shelf-thumb"
          role="option"
          :data-id="item.id"
          :tabindex="item.id === current || (current === null && index === 0) ? 0 : -1"
          :aria-selected="selected.has(item.id)"
          :aria-label="t('shelf.item', { n: index + 1, name: item.name })"
          :data-lifted="lift?.id === item.id ? '' : undefined"
          :style="{ transform: shift(index, item.id) }"
          @pointerdown="thumbDown($event, item, index)"
          @pointermove="thumbMove"
          @pointerup="thumbUp"
          @pointercancel="thumbUp"
          @focus="current = item.id"
          @contextmenu="thumbMenu($event, item, index)"
        >
          <img v-if="pictures.get(item.id)" :src="pictures.get(item.id)" alt="" draggable="false" />
          <GIcon v-else name="image" :size="24" />
          <b aria-hidden="true">{{ numberOf(index, item.id) }}</b>
          <button
            type="button"
            class="g-btn s-shelf-off"
            tabindex="-1"
            :aria-label="t('shelf.remove')"
            @pointerdown.stop
            @mouseenter="hint(t('shelf.remove'))"
            @mouseleave="unhint"
            @click="unhint(), takeOff([item.id]), shelf_release()"
          >
            <GIcon name="close" :size="12" />
          </button>
        </li>
      </ol>

      <p v-if="view.full" class="s-shelf-note">{{ t("shelf.full", { n: items.length }) }}</p>

      <footer v-if="items.length" class="s-shelf-foot">
        <button
          v-for="button in buttons"
          :key="button.key"
          type="button"
          class="g-btn"
          data-size="small"
          :aria-label="button.label"
          :aria-disabled="button.off || undefined"
          @mouseenter="hint(button.label)"
          @mouseleave="unhint"
          @focus="($event.target as HTMLElement).matches(':focus-visible') && hint(button.label, true)"
          @blur="unhint"
          @click="unhint(), button.run()"
        >
          <GIcon :name="button.icon" :size="16" />
        </button>
        <div v-if="tip" class="s-shelf-tip" role="tooltip">{{ tip }}</div>
      </footer>
    </section>
  </div>
</template>

<style scoped>
/* The transparent room around the glass, for its shadow (`MARGIN` in shelf.rs). */
.s-shelf-room { position: absolute; left: 18px; top: 18px; }
/* The kit's float shadow reaches 44 px; the small one fits the room. */
.s-shelf,
.s-shelf-tab { box-shadow: var(--edge), var(--shadow-small); }
html[data-glass="native"] :is(.s-shelf, .s-shelf-tab) {
  background: var(--glass-caustic), var(--glass-sheen), var(--glass-tint-native);
  -webkit-backdrop-filter: none;
  backdrop-filter: none;
}
@media (prefers-reduced-transparency: reduce) {
  html[data-glass="native"] :is(.s-shelf, .s-shelf-tab) { background: var(--glass-solid-sheen); }
}

.s-shelf {
  position: relative;
  display: flex;
  flex-direction: column;
  box-sizing: border-box;
  width: 188px;
  min-height: 0;
  padding: 10px;
  border-radius: 22px;
}
.s-shelf-head { display: flex; align-items: center; flex: none; min-height: 28px; cursor: default; }
.s-shelf-count {
  min-width: 0;
  padding: 0 6px 0 4px;
  font: 600 13px/28px var(--font);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  border-radius: 8px;
}
.s-shelf-count[data-drag] { cursor: grab; }
.s-shelf-count[data-drag]:hover { background: var(--control-hover); }
.s-shelf-head > .g-btn { margin-left: auto; flex: none; }
.s-shelf-note { margin: 4px 4px 2px; font: var(--type-body); color: var(--text-muted); }

/* The list reaches into the panel's padding, so the outline and the focus ring of an image are not
   cut at the list's edge. */
.s-shelf-list {
  flex: 0 1 auto;
  min-height: 0;
  margin: 0 -10px;
  padding: 0 10px 4px;
  list-style: none;
  overflow: hidden auto;
  overscroll-behavior: contain;
  scrollbar-width: none;
}
.s-shelf-list::-webkit-scrollbar { display: none; }
.s-shelf-thumb {
  position: relative;
  display: grid;
  place-items: center;
  height: 96px;
  margin-top: 8px;
  border-radius: 12px;
  background: rgba(255, 255, 255, 0.08);
  color: var(--text-faint);
  outline: none;
  touch-action: none;
}
.s-shelf-list[data-lifting] .s-shelf-thumb:not([data-lifted]) { transition: transform var(--dur-move) var(--ease-out); }
.s-shelf-thumb > img { width: 100%; height: 100%; object-fit: cover; object-position: top; border-radius: inherit; -webkit-user-drag: none; }
.s-shelf-thumb::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: inherit;
  box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.18);
  pointer-events: none;
}
.s-shelf-thumb:is([aria-selected="true"], [data-lifted])::after { box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.6), 0 0 0 2px var(--iris); }
.s-shelf-thumb:focus-visible::after { box-shadow: 0 0 0 2px var(--iris-text); }
.s-shelf-thumb[data-lifted] { z-index: 2; box-shadow: var(--shadow-small); }
.s-shelf-thumb > b {
  position: absolute;
  left: 6px;
  top: 6px;
  box-sizing: border-box;
  min-width: 20px;
  height: 20px;
  padding: 0 5px;
  border-radius: 10px;
  background: var(--iris);
  color: #ffffff;
  font: 700 11px/20px var(--font);
  font-variant-numeric: tabular-nums;
  text-align: center;
}
.s-shelf-off {
  position: absolute;
  right: 6px;
  top: 6px;
  z-index: 1;
  width: 22px;
  height: 22px;
  border-radius: 11px;
  color: #ffffff;
  background: rgba(0, 0, 0, 0.55);
}
.s-shelf-off:hover { background: rgba(0, 0, 0, 0.75); }
.s-shelf-thumb:not(:hover, :focus-visible) > .s-shelf-off,
.s-shelf-list[data-lifting] .s-shelf-off { opacity: 0; pointer-events: none; }

.s-shelf-foot { position: relative; display: flex; justify-content: space-between; flex: none; margin-top: 10px; }
.s-shelf-foot > .g-btn[aria-disabled="true"] { color: var(--text-faint); }
.s-shelf-tip {
  position: absolute;
  left: 0;
  right: 0;
  bottom: calc(100% + 6px);
  z-index: 3;
  padding: 6px 10px;
  border-radius: 12px;
  background: var(--glass-solid);
  box-shadow: var(--edge), var(--shadow-small);
  color: var(--text);
  font: var(--type-label);
  text-align: center;
  pointer-events: none;
}

.s-shelf-tab {
  display: grid;
  justify-items: center;
  gap: 4px;
  box-sizing: border-box;
  width: 44px;
  padding: 12px 0;
  border: 0;
  border-radius: 14px;
  color: var(--text);
  font: 600 13px/16px var(--font);
  font-variant-numeric: tabular-nums;
  cursor: default;
}
.s-shelf-tab:focus-visible { outline: 2px solid var(--iris-text); outline-offset: 2px; }
@media (prefers-reduced-motion: reduce) {
  .s-shelf-list[data-lifting] .s-shelf-thumb { transition: none; }
}
</style>
