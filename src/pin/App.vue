<script setup lang="ts">
// A pinned capture: an always-on-top window that shows one image (src-tauri/src/pins.rs). The
// window's frame is the image plus `margin` points on every side; the page draws the rounded
// image, the float shadow and the glass edge in that margin (the design's .s-pin), so the image
// and its shadow fade with the opacity while the controls stay solid.
//
// Drag moves the pin; a corner resizes it and keeps its aspect, anchored at the opposite corner;
// the wheel zooms at the pointer up to 800 % and ⌘0 returns to actual size; 1–9 set the opacity
// to 10–90 % and 0 to 100 %; ⌘L locks it (clicks go through, ⌥ wakes it); ⌘M or a double-click
// collapses it to a 96 pt tile at its top-left and restores it; ⌘C ⌘S ⌘O ⌘W ⌥⌘W copy, save, edit
// and close. The right button opens the native menu, and so does the More button of the row.
//
// A live pin (`live.ts`) draws the newest picture of its window over the still it opened with.
// Its row names what the picture is (live, paused, old), Space pauses it, ⌘G goes to the window
// it shows, and a veil says when that window is minimised, hidden or closed.
import { CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu } from "@tauri-apps/api/menu";
import { LogicalPosition } from "@tauri-apps/api/dpi";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";

import GIcon from "../components/GIcon.vue";
import KeyCaps from "../components/KeyCaps.vue";
import TipWrap from "../components/TipWrap.vue";
import { keyLetter } from "../lib/key-letter";
import type { LogicalRect } from "../lib/api/capture";
import { onWindow } from "../lib/api/core";
import {
  PIN_OPTION_KEY,
  pin_close,
  pin_close_all,
  pin_copy,
  pin_edit,
  pin_frame,
  pin_image,
  pin_info,
  pin_save,
  pin_set_all_spaces,
  pin_set_frame,
  pin_set_locked,
  pin_live_pause,
  pin_live_available,
  pin_live_reselect,
  pin_live_source,
  pin_live_start,
  type PinInfo,
  type PinOptionKey,
} from "../lib/api/windows";
import { t, tp } from "../lib/i18n";
import { can, isMac } from "../lib/platform";
import { codeOf, reasonText } from "../toast/reason";
import { permissions_open_settings } from "../lib/api/permissions";
import { useLive } from "./live";

const MAX_ZOOM = 8;
/** The collapsed tile's side in points. */
const TILE = 96;
/** The smallest side a corner drag leaves the image. */
const MIN_SIDE = 40;
/** Below this width only Copy, Opacity and More fit in the tools (DESIGN.md). */
const NARROW = 250;
/** Below this width only Close and More are left. */
const TINY = 170;
/** Below this width More is the only button, and its menu closes the pin. */
const SMALLEST = 100;
/** Below this width a live pin's label shrinks to its dot, so its seven buttons keep their room. */
const NARROW_LIVE = 360;
/** Below this width the button that makes a frozen pin live shows its icon instead of its name. */
const NARROW_GO_LIVE = 330;
/** A veil needs this much room for its sentence and its buttons. */
const VEIL_ROOM = { width: 200, height: 120 };
const ERROR_MS = 4000;

const info = ref<PinInfo | null>(null);
const src = ref<string | null>(null);
const alpha = ref(1);
/** Zoom and the image's offset as shares of the pin's size, so a resize keeps the view. */
const zoom = ref(1);
const offset = ref({ x: 0, y: 0 });
const locked = ref(false);
const optionHeld = ref(false);
/** Pins open on every Space (pins.rs builds them so); `PinInfo` does not say it yet. */
const allSpaces = ref(true);
/** The frame before collapsing; `null` while the pin is open. */
const collapsedFrom = ref<LogicalRect | null>(null);
const showOpacity = ref(false);
const sizeLabel = ref<{ w: number; h: number; p: number } | null>(null);
const error = ref<string | null>(null);
const width = ref(window.innerWidth);
const height = ref(window.innerHeight);

const margin = computed(() => info.value?.margin ?? 24);
const naturalWidth = computed(() => (info.value ? info.value.pixelWidth / info.value.scale : 1));
const naturalHeight = computed(() => (info.value ? info.value.pixelHeight / info.value.scale : 1));
const aspect = computed(() => naturalWidth.value / naturalHeight.value);
const narrow = computed(() => width.value - 2 * margin.value < NARROW);
/** The opacity slider takes what Close, the Opacity button and the value leave of the top row. */
const sliderWidth = computed(() => Math.round(Math.min(112, Math.max(40, width.value - 2 * margin.value - 132))));
const tiny = computed(() => width.value - 2 * margin.value < TINY);
const smallest = computed(() => width.value - 2 * margin.value < SMALLEST);
watch(tiny, (now) => now && (showOpacity.value = false));
const controls = computed(() => !locked.value && !collapsedFrom.value);
const percent = (value: number) => t("pin.percent", { p: Math.round(value) });

const mediaStyle = computed(() =>
  collapsedFrom.value || zoom.value === 1
    ? {}
    : { transform: `translate(${offset.value.x * 100}%, ${offset.value.y * 100}%) scale(${zoom.value})` },
);

// -------------------------------------------------------------------------------------- live

const isLive = computed(() => info.value?.live ?? false);
const canvas = ref<HTMLCanvasElement | null>(null);
const imageWidth = computed(() => width.value - 2 * margin.value);
const live = useLive(
  () => canvas.value,
  () => imageWidth.value * (live.now.value?.width ?? 1) * zoom.value * window.devicePixelRatio,
);
const shortLabel = computed(() => imageWidth.value < NARROW_LIVE);
/** The label stays on screen without the pointer when the picture is not live: a picture that may
 * be old never looks like a live one. */
const heldLabel = computed(() => live.label.value !== "live" && live.label.value !== "starting");
const sourceApp = computed(() => live.now.value?.app ?? "");
const roomy = computed(() => imageWidth.value >= VEIL_ROOM.width && height.value - 2 * margin.value >= VEIL_ROOM.height && !collapsedFrom.value);
/** The canvas covers the part of the area the window still has; a collapsed pin shows a tile. */
const canvasStyle = computed(() => {
  const now = live.now.value;
  if (!now || collapsedFrom.value) return { width: "100%", height: "100%" };
  return { width: `${now.width * 100}%`, height: `${now.height * 100}%` };
});
const labelTip = computed(() => {
  if (live.label.value === "stale" && !live.veil.value) return t("live.staleTip");
  return live.label.value === "moved" ? t("live.movedTip") : t(`live.state.${live.label.value}`);
});

/** The frozen pin came from one window that is still open, so Make live is offered. */
const canGoLive = ref(false);
async function lookForSource(): Promise<void> {
  if (!info.value || isLive.value) return;
  canGoLive.value = await pin_live_available().catch(() => false);
}
/** The same part goes on live, in the same place and size. A window's image that came with its
 * shadow is cut to the window (pins/live.rs), and the pin shrinks to that part where it lies. */
const goLive = () =>
  attempt(async () => {
    if (!info.value || isLive.value || !(await pin_live_start())) return;
    const { body } = info.value;
    if (body) await showPart(body);
    else info.value = { ...info.value, live: true };
    showOpacity.value = false;
    await nextTick();
    await live.follow();
  });

async function showPart(body: LogicalRect): Promise<void> {
  const frame = collapsedFrom.value ?? (await pin_frame());
  const image = imageOf(frame);
  const k = image.width / naturalWidth.value;
  const part = frameOf({ x: image.x + body.x * k, y: image.y + body.y * k, width: body.width * k, height: body.height * k });
  await load();
  zoom.value = 1;
  offset.value = { x: 0, y: 0 };
  if (collapsedFrom.value) collapsedFrom.value = part;
  else setFrame(part);
}

const togglePause = () => attempt(() => pin_live_pause(!live.paused.value));
const retryLive = () => attempt(() => pin_live_pause(false));
const goToSource = () => attempt(pin_live_source);
const reselect = () => attempt(pin_live_reselect);
const allowRecording = () => attempt(() => permissions_open_settings("screenRecording"));

let grownTimer: ReturnType<typeof setTimeout> | null = null;
watch([imageWidth, zoom], () => {
  if (!isLive.value) return;
  if (grownTimer) clearTimeout(grownTimer);
  grownTimer = setTimeout(live.grown, 200);
});

// ------------------------------------------------------------------------------------ errors

let errorTimer: ReturnType<typeof setTimeout> | null = null;
function fail(cause: unknown): void {
  error.value = reasonText(codeOf(cause));
  if (errorTimer) clearTimeout(errorTimer);
  errorTimer = setTimeout(() => (error.value = null), ERROR_MS);
}

async function attempt(action: () => Promise<unknown>): Promise<void> {
  try {
    await action();
  } catch (cause) {
    fail(cause);
  }
}

// ------------------------------------------------------------------------------------- frame

let wanted: LogicalRect | null = null;
let sending = false;

/** Sends the latest wanted frame; frames asked for while one is on its way replace each other. */
function setFrame(frame: LogicalRect): void {
  wanted = frame;
  if (!sending) void flush();
}

async function flush(): Promise<void> {
  sending = true;
  while (wanted) {
    const frame = wanted;
    wanted = null;
    try {
      await pin_set_frame(frame);
    } catch (cause) {
      fail(cause);
      wanted = null;
    }
  }
  sending = false;
}

const imageOf = (frame: LogicalRect) => ({
  x: frame.x + margin.value,
  y: frame.y + margin.value,
  width: frame.width - 2 * margin.value,
  height: frame.height - 2 * margin.value,
});

const frameOf = (image: { x: number; y: number; width: number; height: number }): LogicalRect => ({
  x: image.x - margin.value,
  y: image.y - margin.value,
  width: image.width + 2 * margin.value,
  height: image.height + 2 * margin.value,
});

let sizeTimer: ReturnType<typeof setTimeout> | null = null;
function showSize(w: number, h: number): void {
  sizeLabel.value = { w: Math.round(w), h: Math.round(h), p: (w / naturalWidth.value) * 100 };
  if (sizeTimer) clearTimeout(sizeTimer);
  sizeTimer = setTimeout(() => (sizeLabel.value = null), 900);
}

// ----------------------------------------------------------------------------- corner resize

type Corner = "nw" | "ne" | "sw" | "se";
const CORNERS: Corner[] = ["nw", "ne", "sw", "se"];

type Drag = {
  corner: Corner;
  /** Where the pointer went down, in screen points. */
  x: number;
  y: number;
  /** The image's rect when the drag started; `null` until `pin_frame` answers. */
  start: { x: number; y: number; width: number; height: number } | null;
  last: { x: number; y: number };
};
let drag: Drag | null = null;

async function resizeDown(event: PointerEvent, corner: Corner): Promise<void> {
  if (event.button !== 0) return;
  event.preventDefault();
  event.stopPropagation();
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  const current: Drag = { corner, x: event.screenX, y: event.screenY, start: null, last: { x: event.screenX, y: event.screenY } };
  drag = current;
  try {
    // The window may have moved since the last frame this page set, so ask for it.
    current.start = imageOf(await pin_frame());
    if (drag === current) resizeTo(current.last.x, current.last.y);
  } catch (cause) {
    drag = null;
    fail(cause);
  }
}

function resizeMove(event: PointerEvent): void {
  if (!drag) return;
  drag.last = { x: event.screenX, y: event.screenY };
  resizeTo(event.screenX, event.screenY);
}

function resizeTo(screenX: number, screenY: number): void {
  const start = drag?.start;
  if (!drag || !start) return;
  const corner = drag.corner;
  const sx = corner.endsWith("e") ? 1 : -1;
  const sy = corner.startsWith("s") ? 1 : -1;
  const dx = screenX - drag.x;
  const dy = screenY - drag.y;
  // The axis the pointer moved more along, relative to the size, leads; the other follows the aspect.
  const byWidth = start.width + sx * dx;
  const byHeight = (start.height + sy * dy) * aspect.value;
  let w = Math.abs(dx) / start.width >= Math.abs(dy) / start.height ? byWidth : byHeight;
  w = Math.max(w, MIN_SIDE, MIN_SIDE * aspect.value);
  const h = w / aspect.value;
  const x = sx > 0 ? start.x : start.x + start.width - w;
  const y = sy > 0 ? start.y : start.y + start.height - h;
  setFrame(frameOf({ x, y, width: w, height: h }));
  showSize(w, h);
}

function resizeUp(event: PointerEvent): void {
  if (!drag) return;
  (event.currentTarget as HTMLElement).releasePointerCapture(event.pointerId);
  drag = null;
}

// ------------------------------------------------------------------------------ move, collapse

function pinDown(event: PointerEvent): void {
  if (event.button !== 0 || (locked.value && !optionHeld.value)) return;
  if ((event.target as HTMLElement).closest("button, input, .s-pin-corner, .s-pin-wake")) return;
  if (event.detail === 2) {
    void toggleCollapse();
    return;
  }
  getCurrentWindow()
    .startDragging()
    .catch((cause) => console.warn("startDragging", cause));
}

async function toggleCollapse(): Promise<void> {
  if (locked.value) return;
  await attempt(async () => {
    const now = await pin_frame();
    if (collapsedFrom.value) {
      // Restore at the place the tile was moved to.
      const from = collapsedFrom.value;
      await pin_set_frame({ x: now.x, y: now.y, width: from.width, height: from.height });
      collapsedFrom.value = null;
    } else {
      showOpacity.value = false;
      collapsedFrom.value = now;
      const image = imageOf(now);
      await pin_set_frame(frameOf({ x: image.x, y: image.y, width: TILE, height: TILE }));
    }
  });
}

async function actualSize(): Promise<void> {
  if (collapsedFrom.value) return;
  zoom.value = 1;
  offset.value = { x: 0, y: 0 };
  await attempt(async () => {
    const image = imageOf(await pin_frame());
    setFrame(frameOf({ x: image.x, y: image.y, width: naturalWidth.value, height: naturalHeight.value }));
    showSize(naturalWidth.value, naturalHeight.value);
  });
}

// --------------------------------------------------------------------------------------- zoom

const media = ref<HTMLElement | null>(null);

function wheel(event: WheelEvent): void {
  if (collapsedFrom.value || locked.value || !media.value) return;
  event.preventDefault();
  const rect = media.value.getBoundingClientRect();
  const step = event.deltaMode === 1 ? event.deltaY * 16 : event.deltaY;
  const next = Math.min(MAX_ZOOM, Math.max(1, zoom.value * Math.exp(-step * 0.0025)));
  if (next === zoom.value) return;
  // The point under the pointer stays under it.
  const fx = (event.clientX - rect.left) / rect.width;
  const fy = (event.clientY - rect.top) / rect.height;
  const px = (fx - offset.value.x) / zoom.value;
  const py = (fy - offset.value.y) / zoom.value;
  const clamp = (v: number) => Math.min(0, Math.max(1 - next, v));
  offset.value = next === 1 ? { x: 0, y: 0 } : { x: clamp(fx - px * next), y: clamp(fy - py * next) };
  zoom.value = next;
}

// ---------------------------------------------------------------------------------- opacity

function setAlpha(value: number): void {
  alpha.value = Math.min(1, Math.max(0.1, value));
}

function sliderInput(event: Event): void {
  setAlpha(Number((event.target as HTMLInputElement).value) / 100);
}

// ------------------------------------------------------------------------------- lock, spaces

async function toggleLock(): Promise<void> {
  const next = !locked.value;
  await attempt(async () => {
    await pin_set_locked(next);
    locked.value = next;
    showOpacity.value = false;
    if (!next) optionHeld.value = false;
  });
}

async function toggleAllSpaces(): Promise<void> {
  const next = !allSpaces.value;
  await attempt(async () => {
    await pin_set_all_spaces(next);
    allSpaces.value = next;
  });
}

// ------------------------------------------------------------------------------------ actions

const copy = () => attempt(pin_copy);
// The core says in a toast what became of a save, also when it failed.
const save = () => pin_save().catch((cause) => console.warn("pin save", cause));
// A history pin opens its entry with the drawings; any other pin opens its own copy of the image.
const edit = () => attempt(pin_edit);
const close = () => attempt(pin_close);
const closeAll = () => attempt(pin_close_all);

// --------------------------------------------------------------------------------------- menu

function contextMenu(event: MouseEvent): void {
  event.preventDefault();
  if (!locked.value || optionHeld.value) void openMenu();
}

/** The same menu under the More button. */
function moreMenu(event: MouseEvent): void {
  const button = (event.currentTarget as HTMLElement).getBoundingClientRect();
  void openMenu(new LogicalPosition(button.left, button.bottom + 4));
}

async function openMenu(at?: LogicalPosition): Promise<void> {
  const separator = () => PredefinedMenuItem.new({ item: "Separator" });
  try {
    const items: (MenuItem | CheckMenuItem | Submenu | PredefinedMenuItem)[] = [
      await MenuItem.new({ text: t("pin.menu.copy"), accelerator: "CmdOrCtrl+C", action: () => void copy() }),
      await MenuItem.new({ text: t("pin.menu.save"), accelerator: "CmdOrCtrl+S", action: () => void save() }),
    ];
    items.push(await MenuItem.new({ text: t("pin.menu.edit"), accelerator: "CmdOrCtrl+O", action: () => void edit() }));
    if (isLive.value && live.veil.value !== "closed") {
      const pause = live.paused.value ? t("live.resume") : t("live.pause");
      items.push(
        await separator(),
        await MenuItem.new({ text: pause, accelerator: "Space", enabled: !live.veil.value, action: () => void togglePause() }),
        await MenuItem.new({ text: t("live.source", { app: sourceApp.value }), accelerator: "CmdOrCtrl+G", action: () => void goToSource() }),
        await MenuItem.new({ text: t("live.again"), action: () => void reselect() }),
      );
    }
    await lookForSource();
    if (!isLive.value && canGoLive.value) {
      items.push(await separator(), await MenuItem.new({ text: t("live.goLive"), action: () => void goLive() }));
    }
    const levels = await Promise.all(
      [100, 90, 75, 50, 25].map((p) =>
        CheckMenuItem.new({ text: percent(p), checked: Math.round(alpha.value * 100) === p, action: () => setAlpha(p / 100) }),
      ),
    );
    items.push(
      await separator(),
      await Submenu.new({ text: t("pin.menu.opacity"), items: levels }),
      await MenuItem.new({
        text: t("pin.menu.actualSize"),
        accelerator: "CmdOrCtrl+0",
        enabled: !collapsedFrom.value,
        action: () => void actualSize(),
      }),
    );
    // Lock and every desktop only where the platform has them (`pinLock`, `pinAllSpaces`).
    const placing = [
      ...(can("pinLock")
        ? [await CheckMenuItem.new({ text: t("pin.menu.lock"), accelerator: "CmdOrCtrl+L", checked: locked.value, action: () => void toggleLock() })]
        : []),
      ...(can("pinAllSpaces")
        ? [await CheckMenuItem.new({ text: t("pin.menu.allSpaces"), checked: allSpaces.value, action: () => void toggleAllSpaces() })]
        : []),
    ];
    if (placing.length) items.push(await separator(), ...placing);
    items.push(
      await separator(),
      await MenuItem.new({
        text: collapsedFrom.value ? t("pin.menu.restore") : t("pin.menu.collapse"),
        accelerator: "CmdOrCtrl+M",
        enabled: !locked.value,
        action: () => void toggleCollapse(),
      }),
      await MenuItem.new({ text: t("pin.menu.close"), accelerator: "CmdOrCtrl+W", action: () => void close() }),
      await MenuItem.new({ text: t("pin.menu.closeAll"), accelerator: "Alt+CmdOrCtrl+W", action: () => void closeAll() }),
    );
    const menu = await Menu.new({ items });
    await menu.popup(at);
  } catch (cause) {
    console.warn("pin menu", cause);
  }
}

// ----------------------------------------------------------------------------------- keyboard

function onKey(event: KeyboardEvent): void {
  if ((event.target as HTMLElement).closest("input")) {
    if (event.key === "Escape") showOpacity.value = false;
    return;
  }
  // ⌘ on macOS, where ⌃ has always worked too; Ctrl elsewhere, where the Windows key is the system's.
  const mod = isMac() ? event.metaKey || event.ctrlKey : event.ctrlKey;
  const key = keyLetter(event);
  let handled = true;
  if (mod && event.altKey && event.code === "KeyW") void closeAll();
  else if (mod && key === "l" && can("pinLock")) void toggleLock();
  else if (locked.value) handled = false;
  else if (mod && key === "c") void copy();
  else if (mod && key === "s") void save();
  else if (mod && key === "o") void edit();
  else if (mod && key === "w") void close();
  else if (mod && key === "m") void toggleCollapse();
  else if (mod && key === "0") void actualSize();
  else if (isLive.value && mod && key === "g") void goToSource();
  else if (isLive.value && event.key === " " && !mod && !live.veil.value) {
    // A button that holds the keyboard keeps its Space.
    if ((event.target as HTMLElement).closest("button")) return;
    if (!event.repeat) void togglePause();
  }
  else if (!mod && !event.altKey && /^Digit\d$/.test(event.code)) {
    const digit = Number(event.code.slice(5));
    setAlpha(digit === 0 ? 1 : digit / 10);
  } else if (event.key === "Escape" && showOpacity.value) showOpacity.value = false;
  else handled = false;
  if (handled) event.preventDefault();
}

// ------------------------------------------------------------------------------------- wiring

const stops: (() => void)[] = [];
const resized = () => {
  width.value = window.innerWidth;
  height.value = window.innerHeight;
};

async function load(): Promise<void> {
  const now = await pin_info();
  const bytes = await pin_image();
  const old = src.value;
  const blob = new Blob([bytes], { type: now.imageType === "jpeg" ? "image/jpeg" : "image/png" });
  info.value = now;
  src.value = URL.createObjectURL(blob);
  if (old) URL.revokeObjectURL(old);
}

onMounted(async () => {
  window.addEventListener("keydown", onKey);
  window.addEventListener("resize", resized);
  try {
    await load();
    allSpaces.value = info.value?.allSpaces ?? true;
    if (isLive.value) await live.follow();
    else await lookForSource();
  } catch (cause) {
    error.value = t("pin.loadFailed");
    console.warn("pin load", cause);
  }
  stops.push(
    await onWindow<PinOptionKey>(PIN_OPTION_KEY, ({ held }) => {
      optionHeld.value = held && locked.value;
    }),
  );
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKey);
  window.removeEventListener("resize", resized);
  stops.forEach((stop) => stop());
  if (src.value) URL.revokeObjectURL(src.value);
  for (const timer of [errorTimer, sizeTimer, grownTimer]) if (timer) clearTimeout(timer);
});
</script>

<template>
  <div
    class="s-pin"
    role="figure"
    tabindex="0"
    :aria-label="t('pin.aria', { name: info?.name ?? '' })"
    :title="collapsedFrom ? t('pin.collapsed') : undefined"
    :data-locked="locked && !optionHeld ? '' : undefined"
    :data-collapsed="collapsedFrom ? '' : undefined"
    :data-shadowed="info?.body ? '' : undefined"
    :style="{ inset: `${margin}px`, '--pin-alpha': alpha }"
    @pointerdown="pinDown"
    @pointerenter="lookForSource"
    @wheel="wheel"
    @contextmenu="contextMenu"
  >
    <div ref="media" class="s-pin-media">
      <img v-if="src && !live.drawn.value" :src="src" alt="" draggable="false" :style="mediaStyle" />
      <div v-if="isLive" v-show="live.drawn.value" class="s-pin-live" :style="mediaStyle">
        <canvas ref="canvas" :style="canvasStyle" />
      </div>
    </div>
    <div v-if="live.veil.value" class="s-pin-veil" :data-small="roomy ? undefined : ''" role="status">
      <template v-if="roomy">
        <b>{{ t(`live.${live.veil.value}Title`, { app: sourceApp }) }}</b>
        <span>{{ t(`live.${live.veil.value}Text`) }}</span>
        <div v-if="live.veil.value === 'closed'" class="s-pin-veil-actions">
          <button type="button" class="g-button" @click="save">{{ t("live.saveFrame") }}</button>
          <button type="button" class="g-button" @click="close">{{ t("pin.menu.close") }}</button>
        </div>
        <div v-else-if="live.veil.value === 'denied' || live.veil.value === 'failed'" class="s-pin-veil-actions">
          <button v-if="live.veil.value === 'denied' && can('systemSettingsPanes')" type="button" class="g-button" @click="allowRecording">
            {{ tp("toast.openSettings") }}
          </button>
          <button type="button" class="g-button" @click="retryLive">{{ t("live.retry") }}</button>
        </div>
      </template>
      <GIcon v-else name="warning" :size="20" :title="t(`live.${live.veil.value}Title`, { app: sourceApp })" />
    </div>

    <template v-if="controls">
      <div class="s-pin-scrim" aria-hidden="true" />
      <div v-if="!isLive && !smallest" class="s-pin-close">
        <TipWrap :tip="t('pin.close')" :caps="['⌘', 'W']" side="below" align="start">
          <button type="button" class="g-btn" data-size="small" :aria-label="t('pin.close')" @click="close">
            <GIcon name="close" :size="16" />
          </button>
        </TipWrap>
      </div>
      <!-- A live pin's row: what the picture is, then pause, opacity, lock, the source, copy and
           the menu, close. Save and Edit are in the menu and on their keys. -->
      <div v-if="isLive" class="s-pin-tools" role="toolbar" :aria-label="t('pin.tools')">
        <template v-if="!showOpacity">
          <TipWrap v-if="!tiny && !live.veil.value" :tip="live.paused.value ? t('live.resume') : t('live.pause')" :caps="['Space']" side="below" align="end">
            <button type="button" class="g-btn" data-size="small" :aria-label="live.paused.value ? t('live.resume') : t('live.pause')" @click="togglePause">
              <GIcon :name="live.paused.value ? 'play' : 'pause'" :size="16" />
            </button>
          </TipWrap>
          <TipWrap v-if="!narrow" :tip="t('pin.opacity')" side="below" align="end">
            <button type="button" class="g-btn" data-size="small" :aria-label="t('pin.opacity')" :aria-pressed="false" @click="showOpacity = true">
              <GIcon name="opacity" :size="16" />
            </button>
          </TipWrap>
          <TipWrap v-if="!narrow && can('pinLock')" :tip="t('live.lock')" :caps="['⌘', 'L']" side="below" align="end">
            <button type="button" class="g-btn" data-size="small" :aria-label="t('live.lock')" @click="toggleLock">
              <GIcon name="lock" :size="16" />
            </button>
          </TipWrap>
          <TipWrap v-if="!narrow && live.veil.value !== 'closed'" :tip="t('live.source', { app: sourceApp })" :caps="['⌘', 'G']" side="below" align="end">
            <button type="button" class="g-btn" data-size="small" :aria-label="t('live.source', { app: sourceApp })" @click="goToSource">
              <GIcon name="external-link" :size="16" />
            </button>
          </TipWrap>
          <TipWrap v-if="!tiny" :tip="t('pin.copy')" :caps="['⌘', 'C']" side="below" align="end">
            <button type="button" class="g-btn" data-size="small" :aria-label="t('pin.copy')" @click="copy">
              <GIcon name="copy" :size="16" />
            </button>
          </TipWrap>
          <TipWrap :tip="t('popover.more')" side="below" align="end">
            <button type="button" class="g-btn" data-size="small" aria-haspopup="menu" :aria-label="t('popover.more')" @click="moreMenu">
              <GIcon name="more" :size="16" />
            </button>
          </TipWrap>
        </template>
        <template v-else>
          <button type="button" class="g-btn" data-size="small" :aria-label="t('pin.opacity')" aria-pressed="true" @click="showOpacity = false">
            <GIcon name="opacity" :size="16" />
          </button>
          <input
            type="range"
            class="g-slider"
            min="10"
            max="100"
            step="1"
            :value="Math.round(alpha * 100)"
            :style="{ width: `${sliderWidth}px`, '--value': `${((alpha * 100 - 10) / 90) * 100}%` }"
            :aria-label="t('pin.opacity')"
            @input="sliderInput"
          />
          <span class="s-pin-value">{{ percent(alpha * 100) }}</span>
        </template>
        <TipWrap v-if="!smallest" :tip="t('pin.close')" :caps="['⌘', 'W']" side="below" align="end">
          <button type="button" class="g-btn" data-size="small" :aria-label="t('pin.close')" @click="close">
            <GIcon name="close" :size="16" />
          </button>
        </TipWrap>
      </div>
      <div v-else class="s-pin-tools" role="toolbar" :aria-label="t('pin.tools')">
        <template v-if="!showOpacity">
          <template v-if="canGoLive && !tiny">
            <TipWrap v-if="imageWidth < NARROW_GO_LIVE" :tip="t('live.goLive')" side="below">
              <button type="button" class="g-btn" data-size="small" :aria-label="t('live.goLive')" @click="goLive">
                <GIcon name="pin-live" :size="16" />
              </button>
            </TipWrap>
            <button v-else type="button" class="g-button s-pin-go-live" data-variant="primary" @click="goLive">{{ t("live.goLive") }}</button>
          </template>
          <TipWrap v-if="!tiny" :tip="t('pin.copy')" :caps="['⌘', 'C']" side="below">
            <button type="button" class="g-btn" data-size="small" :aria-label="t('pin.copy')" @click="copy">
              <GIcon name="copy" :size="16" />
            </button>
          </TipWrap>
          <TipWrap v-if="!narrow" :tip="t('pin.save')" :caps="['⌘', 'S']" side="below">
            <button type="button" class="g-btn" data-size="small" :aria-label="t('pin.save')" @click="save">
              <GIcon name="save" :size="16" />
            </button>
          </TipWrap>
        </template>
        <TipWrap v-if="!tiny" :tip="t('pin.opacity')" side="below" align="end">
          <button
            type="button"
            class="g-btn"
            data-size="small"
            :aria-label="t('pin.opacity')"
            :aria-pressed="showOpacity"
            @click="showOpacity = !showOpacity"
          >
            <GIcon name="opacity" :size="16" />
          </button>
        </TipWrap>
        <template v-if="showOpacity">
          <input
            type="range"
            class="g-slider"
            min="10"
            max="100"
            step="1"
            :value="Math.round(alpha * 100)"
            :style="{ width: `${sliderWidth}px`, '--value': `${((alpha * 100 - 10) / 90) * 100}%` }"
            :aria-label="t('pin.opacity')"
            @input="sliderInput"
          />
          <span class="s-pin-value">{{ percent(alpha * 100) }}</span>
        </template>
        <TipWrap v-else-if="!narrow" :tip="t('pin.edit')" :caps="['⌘', 'O']" side="below" align="end">
          <button type="button" class="g-btn" data-size="small" :aria-label="t('pin.edit')" @click="edit">
            <GIcon name="external-link" :size="16" />
          </button>
        </TipWrap>
        <TipWrap v-if="!showOpacity" :tip="t('popover.more')" side="below" align="end">
          <button type="button" class="g-btn" data-size="small" aria-haspopup="menu" :aria-label="t('popover.more')" @click="moreMenu">
            <GIcon name="more" :size="16" />
          </button>
        </TipWrap>
      </div>
      <span
        v-for="corner in CORNERS"
        :key="corner"
        class="s-pin-corner"
        :data-corner="corner"
        :aria-label="t('pin.resize')"
        @pointerdown="resizeDown($event, corner)"
        @pointermove="resizeMove"
        @pointerup="resizeUp"
        @pointercancel="resizeUp"
      />
      <span v-if="zoom > 1" class="g-tag s-pin-zoom"><GIcon name="zoom-in" :size="12" />{{ percent(zoom * 100) }}</span>
    </template>

    <component
      :is="live.label.value === 'moved' ? 'button' : 'span'"
      v-if="isLive && !collapsedFrom && !showOpacity && !live.veil.value"
      class="g-tag s-pin-label"
      :type="live.label.value === 'moved' ? 'button' : undefined"
      :data-label="live.label.value"
      :data-held="heldLabel ? '' : undefined"
      :title="labelTip"
      :aria-label="t(`live.state.${live.label.value}`)"
      @click="live.label.value === 'moved' && reselect()"
    >
      <i aria-hidden="true" /><template v-if="!shortLabel">{{ t(`live.state.${live.label.value}`) }}</template>
    </component>

    <span v-if="collapsedFrom" class="g-status" data-status="info"><GIcon name="fit" :size="12" /></span>

    <div v-if="locked && optionHeld" class="g-glass s-pin-wake">
      <GIcon name="lock" :size="16" />
      <span>{{ t("pin.locked") }}</span>
      <button type="button" class="g-button" @click="toggleLock">{{ t("pin.unlock") }}<KeyCaps :caps="['⌘', 'L']" /></button>
    </div>

    <div v-if="sizeLabel" class="g-size s-pin-size" aria-live="polite">
      {{ sizeLabel.w }}<span class="g-size-x">×</span>{{ sizeLabel.h }}<span class="g-size-x">·</span>{{ percent(sizeLabel.p) }}
    </div>
    <div v-if="error" class="g-glass s-pin-error" role="alert">
      <GIcon name="warning" :size="14" /><span>{{ error }}</span>
    </div>
  </div>
</template>

<style>
/* The pin's own parts, ported from design/round-2/small-surfaces (.s-pin). The window is its own
   page, so these rules reach nothing else. */
.s-pin {
  position: absolute;
  border-radius: var(--radius-thumb);
  --pin-alpha: 1;
  outline: 0;
  cursor: default;
}
/* Without a compositor the window is cut to the image's rectangle (`desktop/linux.rs`), so a
   rounded corner would leave the window's black, empty pixels in each corner. */
:root[data-opaque] .s-pin {
  border-radius: 0;
}
.s-pin::before {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: inherit;
  box-shadow: 0 0 0 var(--hairline) var(--edge-outer), var(--shadow-float);
  opacity: var(--pin-alpha);
  pointer-events: none;
}
/* A window's own image brings its shadow, so the pin draws no second one around it. */
.s-pin[data-shadowed]::before,
.s-pin[data-shadowed]::after { box-shadow: none; }
.s-pin-media {
  position: absolute;
  inset: 0;
  border-radius: inherit;
  overflow: hidden;
  opacity: var(--pin-alpha);
}
.s-pin-media > img {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: cover;
  transform-origin: 0 0;
  -webkit-user-drag: none;
}
.s-pin::after {
  content: "";
  position: absolute;
  inset: 0;
  z-index: 1;
  border-radius: inherit;
  box-shadow: inset 0 0 0 var(--hairline) var(--edge-inner), inset 0 1px 0 0 var(--edge-bottom);
  opacity: var(--pin-alpha);
  pointer-events: none;
}
/* The controls sit bare on a dark band that fades down from the top edge (design/canvas row 03,
   Y2): twice the button row, but never more than 45 % of a short pin. The band does not fade with
   the opacity, so the icons stay legible over a faded image. */
.s-pin-scrim {
  position: absolute;
  left: 0;
  right: 0;
  top: 0;
  z-index: 1;
  height: min(80px, 45%);
  border-top-left-radius: inherit;
  border-top-right-radius: inherit;
  background: linear-gradient(
    180deg,
    rgba(0, 0, 0, 0.58) 0%,
    rgba(0, 0, 0, 0.5) 22%,
    rgba(0, 0, 0, 0.34) 48%,
    rgba(0, 0, 0, 0.16) 74%,
    rgba(0, 0, 0, 0) 100%
  );
  pointer-events: none;
  transition: opacity var(--dur-base) var(--ease-out);
}
.s-pin-close,
.s-pin-tools {
  position: absolute;
  top: 8px;
  z-index: 2;
  display: flex;
  align-items: center;
  gap: 2px;
  transition: opacity var(--dur-base) var(--ease-out);
}
.s-pin-close { left: 8px; }
.s-pin-tools { right: 8px; --surface-track: rgba(255, 255, 255, 0.3); }
.s-pin :is(.s-pin-close, .s-pin-tools) .g-btn:not([aria-pressed="true"]) { color: rgba(255, 255, 255, 0.92); }
.s-pin :is(.s-pin-close, .s-pin-tools) .g-btn:not([aria-pressed="true"]):hover { color: #ffffff; background: rgba(255, 255, 255, 0.18); }
.s-pin :is(.s-pin-close, .s-pin-tools) .g-btn:not([aria-pressed="true"]):active { background: rgba(255, 255, 255, 0.26); }
/* a light shadow keeps the white icons apart from a bright image under the band's thin end */
.s-pin :is(.s-pin-close, .s-pin-tools) .g-btn:not([aria-pressed="true"]) > g-icon { filter: drop-shadow(0 1px 1.5px rgba(0, 0, 0, 0.55)); }
.s-pin-go-live { margin-right: 4px; }
.s-pin-tools > .g-slider { margin: 0 6px 0 4px; }
/* The live picture: the canvas covers what is left of the area in the window, on a dark ground
   where a smaller window left nothing. */
.s-pin-live { position: absolute; inset: 0; transform-origin: 0 0; background: #17171c; }
.s-pin-live > canvas { display: block; object-fit: cover; object-position: 0 0; }
.s-pin > .s-pin-label {
  position: absolute; left: 8px; top: 12px; z-index: 2; gap: 6px; max-width: calc(100% - 100px);
  border: 0; font: var(--type-label); transition: opacity var(--dur-base) var(--ease-out);
}
.s-pin-label > i { flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--text-muted); }
.s-pin-label[data-label="live"] > i { background: var(--ok); }
.s-pin-label:is([data-label="stale"], [data-label="moved"]) > i { background: var(--warn); }
button.s-pin-label { cursor: pointer; }
/* Says over the picture why it does not go on; the picture stays readable as the last one. */
.s-pin-veil {
  position: absolute; inset: 0; z-index: 1; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 4px;
  padding: 36px 16px 12px; border-radius: inherit; background: rgba(12, 12, 18, 0.8); color: #ffffff; text-align: center;
}
.s-pin-veil[data-small] { padding: 0; }
.s-pin-veil[data-small] > g-icon { color: var(--warn); }
.s-pin-veil > b { font: var(--type-title); font-size: 14px; }
.s-pin-veil > span { max-width: 280px; font: var(--type-body); font-size: 12.5px; color: rgba(255, 255, 255, 0.86); }
.s-pin-veil-actions { display: flex; flex-wrap: wrap; justify-content: center; gap: 6px; margin-top: 8px; }
.s-pin-veil-actions > .g-button { background: #ffffff; color: #17171c; }
.s-pin-veil-actions > .g-button:hover { background: #ececf2; }
.s-pin-value {
  min-width: 34px;
  font: var(--type-num);
  font-variant-numeric: tabular-nums;
  text-align: right;
  color: #ffffff;
  text-shadow: 0 1px 2px rgba(0, 0, 0, 0.55);
}
/* Focus keeps the controls up only when it came from the keyboard: the pin itself takes focus on
   every click and a clicked button keeps it, so :focus-within would hold them after the pointer
   left. */
.s-pin:not(:hover):not(:has(:focus-visible)) > :is(.s-pin-scrim, .s-pin-close, .s-pin-tools, .s-pin-zoom, .s-pin-label:not([data-held])) {
  opacity: 0;
  pointer-events: none;
}
.s-pin:focus-visible { outline: 2px solid var(--iris-text); outline-offset: 3px; }
.s-pin > .s-pin-zoom { position: absolute; left: 8px; bottom: 8px; z-index: 2; transition: opacity var(--dur-base) var(--ease-out); }
.s-pin > .g-status { position: absolute; right: -6px; bottom: -6px; z-index: 2; }
.s-pin-corner { position: absolute; z-index: 3; width: 16px; height: 16px; }
.s-pin-corner[data-corner="nw"] { left: -6px; top: -6px; cursor: nwse-resize; }
.s-pin-corner[data-corner="se"] { right: -6px; bottom: -6px; cursor: nwse-resize; }
.s-pin-corner[data-corner="ne"] { right: -6px; top: -6px; cursor: nesw-resize; }
.s-pin-corner[data-corner="sw"] { left: -6px; bottom: -6px; cursor: nesw-resize; }
.s-pin-wake {
  position: absolute;
  left: 50%;
  top: 8px;
  z-index: 3;
  transform: translateX(-50%);
  display: inline-flex;
  align-items: center;
  gap: 8px;
  height: 36px;
  padding: 0 4px 0 10px;
  border-radius: 18px;
  font: var(--type-label);
  white-space: nowrap;
  pointer-events: auto;
}
.s-pin-wake > g-icon { color: var(--text-muted); }
.s-pin[data-locked] { pointer-events: none; }
.s-pin-size { position: absolute; left: 50%; bottom: 8px; z-index: 3; transform: translateX(-50%); pointer-events: none; }
.s-pin-error {
  position: absolute;
  left: 8px;
  right: 8px;
  bottom: 8px;
  z-index: 3;
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 10px;
  border-radius: var(--radius-thumb);
  font: var(--type-body);
}
.s-pin-error > g-icon { flex: none; color: var(--warn); }
</style>
