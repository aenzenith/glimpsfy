<script setup lang="ts">
// The capture overlay of one display (DESIGN.md "Overlay"): the frozen frame under the dim, the
// crosshair and the loupe, a drag selection with eight handles, moving and nudging, window
// snapping, and the two glass bars. Copy, Save and Close work. The annotation tools draw through
// the seam in `annotations.ts` (milestone 2): with drawings, Copy and Save send the rendered
// selection to the core, and ⌘O hands the capture with its drawings to the editor. The ruler
// (`ruler/Ruler.vue`) measures the frozen screen instead, opened by its shortcut or by M before a
// selection; while it is on, the pointer and the keys go to it first. The colour picker
// (`ColorCard.vue`, mode "pick") reads colours the same way, opened by its shortcut or by I.
// Beautify (B11) opens its panel beside the action bar; F turns it on or off for this capture at
// any moment, and the outputs wait for the style to reach the core (`beautify.ts`). ⌘↓ turns the
// selection into a scrolling capture (D27, mode "scroll", `ScrollMode.vue`): the frozen frame
// and the drawings step aside, the selection lets the pointer through to the app under it, and
// the core stitches what scrolls past; Esc brings the frozen selection back as it was. A capture
// for an agent's question stays in the marking stage instead (`marking.ts`, `MarkPanel.vue`).
//
// The page waits warm in a hidden window. On `capture://started` it fetches and draws its frame
// while still invisible, then calls `overlay_ready`, and the core shows the window.
import { computed, nextTick, onMounted, onUnmounted, provide, reactive, ref, shallowRef, watch, watchEffect } from "vue";

import BeautifyPanel, { type PreviewSource } from "../components/BeautifyPanel.vue";
import GIcon from "../components/GIcon.vue";
import ProgressRing from "../components/ProgressRing.vue";
import SizeLabel from "../components/SizeLabel.vue";
import SizeMenu from "../components/SizeMenu.vue";
import SendList from "../components/SendList.vue";
import LivePinCard from "./LivePinCard.vue";
import WatchCard from "./WatchCard.vue";
import OptionsStrip from "../annotate/OptionsStrip.vue";
import RedactionNotice from "../annotate/RedactionNotice.vue";
import Surface from "../annotate/Surface.vue";
import type { ToolId as AnnotateTool } from "../annotate/prefs";
import { TEXT_LAYER, textLayerComponent, type TextLayerContext } from "../annotate/textLayer";
import { thumbnail, thumbnailOfPixels, uploadFlow } from "../annotate/upload";
import { useSnapWords } from "../annotate/useSnapWords";
import { useVoiceNotes } from "../annotate/useVoiceNotes";
import VoiceMarks from "../annotate/VoiceMarks.vue";
import VoiceNote from "../annotate/VoiceNote.vue";
import { useRecognition } from "../ocr/useRecognition";
import SensitiveMarks from "../ocr/SensitiveMarks.vue";
import SensitivePanel from "../ocr/SensitivePanel.vue";
import { useSensitive } from "../ocr/sensitive";
import { clamped, edgeMedian, useBackgroundImage } from "../annotate/beautify";
import { writeBeautify, type BeautifyStyle } from "../lib/annotate";
import {
  editor_open_capture,
  output_copy_rendered,
  output_save_rendered,
  output_stage_rendered,
  send_rendered,
  upload_capture_rendered,
  type RenderedImage,
} from "../lib/api/render";
import {
  CAPTURE_SCROLL,
  capture_cancel_scroll,
  capture_close,
  capture_cover_scroll,
  capture_current,
  capture_finish_scroll,
  capture_set_autoscroll,
  capture_set_document,
  capture_start_scroll,
  capture_undo_scroll,
  overlay_painted,
  overlay_ready,
  type CaptureClosed,
  type OverlayFrame,
  type OverlayWindow,
  type ScrollProgress,
} from "../lib/api/capture";
import { ApiError, on, onWindow, send } from "../lib/api/core";
import { marks_confirm, marks_send } from "../lib/api/marks";
import { output_copy, output_save, output_save_as } from "../lib/api/output";
import { permissions_open_settings } from "../lib/api/permissions";
import { record_setup } from "../lib/api/record";
import { send_copy_path, send_list_targets, send_to_app, type SendTargets } from "../lib/api/send";
import { output_save_as_rendered } from "../lib/api/render";
import { subject_copy, subject_copy_rendered } from "../lib/api/subject";
import { upload_capture } from "../lib/api/upload";
import { voice_ask_permission, voice_keep_capture, voice_keep_capture_rendered } from "../lib/api/voice";
import { pin_open, pin_open_live, window_open_settings } from "../lib/api/windows";
import { CAPTURE_CLOSED, CAPTURE_STARTED, OVERLAY_MARKS_HELD, OVERLAY_SELECTION_ENDED, OVERLAY_SELECTION_STARTED } from "../lib/events";
import { t, tp, type Key } from "../lib/i18n";
import { chord, commandHeld, commandKeyName } from "../lib/keys";
import { can, isMac } from "../lib/platform";
import type { SavedSize } from "../lib/settings";
import {
  FREE,
  loadSavedSizes,
  lockOf,
  lockedRatio,
  nextRatio,
  placeSize,
  ratioBox,
  ratioInside,
  ratioResize,
  ratioValue,
  removeSavedSize,
  saveSize,
  type SizeChoice,
} from "../lib/sizes";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import * as annotations from "./annotations";
import { read as readColor } from "../lib/color";
import { cssColor, drawLens, ensureContext, hex, loadFrame, pixelAt } from "./frame";
import { clear, place, placeLoupe, type Placement, type Rect } from "./layout";
import { keyLetter } from "../lib/key-letter";
import { ACTIONS, MORE, TOOLS, WORKING_ACTIONS, actionForChord, toolForKey, toolIcon, type ActionId, type ToolId } from "./tools";
import { uploadsAllowed } from "../lib/network";
import FirstUploadDialog from "../upload/FirstUploadDialog.vue";
import { modelsMissing } from "../ocr/models";
import { jobName } from "../ocr/text";
import "./overlay.css";
import * as modes from "./modes";
import MoreMenu from "./MoreMenu.vue";
import { usePickedWindow } from "./picked";
import { useSharedChoices } from "./shared";
import MarkPanel from "./MarkPanel.vue";
import { MARK_TOOLS, marksWith, payload, placePanel, useMarking } from "./marking";
import Ruler from "./ruler/Ruler.vue";
import ColorCard from "./ColorCard.vue";
import ScrollMode from "./ScrollMode.vue";
import { useOverlayBeautify } from "./beautify";
import { pixelSource } from "./ruler/edges";

/** `pick` is the colour picker (`ColorCard.vue`): its shortcut opens it, or I before a selection.
 * `scroll` is the scrolling capture of the selection (⌘↓). */
type Mode = "idle" | "drag" | "sel" | "move" | "resize" | "pick" | "scroll";
type Point = { x: number; y: number };

/** The smallest selection; a smaller drag is a click. */
const MIN_SELECTION = 6;
/** How far a press beside a selection with drawings has to travel to start a new one. */
const REPLACE_DRAG = 6;
/** A handle's hit radius (its 28 px hit area). */
const HANDLE_HIT = 14;
const LENS_CELLS = 17;
const LENS_SIZE = 136;
/** How long a pointer move may wait for its animation frame before it is handled at once: WebKit
 * holds back the frames of a window it believes occluded, and the overlay follows the pointer
 * even then. */
const MOVE_WAIT_MS = 48;
/** How long the scrolling capture says that a wheel turned outside the selection. */
const OUTSIDE_MS = 3500;
/** The selection's iris line outside its edge, in points (the kit's `.g-selection::before`). */
const EDGE_IRIS = 1.5;
const HANDLES: [number, number, "x" | "y" | null][] = [
  [0, 0, null],
  [0.5, 0, "x"],
  [1, 0, null],
  [1, 0.5, "y"],
  [1, 1, null],
  [0.5, 1, "x"],
  [0, 1, null],
  [0, 0.5, "y"],
];

const displayId = Number(getCurrentWebviewWindow().label.replace("overlay-", ""));

// The frame, the selection, the pointer and the hovered window are replaced, never changed in
// place, so shallow refs spare a proxy on every read in the pointer's path.
const frame = shallowRef<OverlayFrame | null>(null);
const mode = ref<Mode>("idle");
const windowMode = ref(false);
/** Copy text found no PP-OCR models to read with (`ocr/models.ts`). */
const noModels = ref(false);
const sel = shallowRef<Rect | null>(null);
const pointer = shallowRef<Point | null>(null);
const hovered = shallowRef<OverlayWindow | null>(null);
const tool = ref<ToolId | null>(null);
const barsShown = ref(false);
const placement = shallowRef<Placement | null>(null);
const hintFaded = ref(false);
const notice = ref<string | null>(null);
const allTips = ref(false);
const cursor = ref("crosshair");
/** The display that holds the selection when it is another one. This display then waits: no
 * crosshair, no loupe and no window hover, and a drag here starts a new selection, as a press
 * outside the selection does on its own display. */
const heldElsewhere = ref<number | null>(null);
const view = reactive({ w: window.innerWidth, h: window.innerHeight });
const loupeShown = ref(false);
/** The size menu's choice (`lib/sizes.ts`): free, a locked ratio or a fixed size. It holds for
 * this capture only; every capture starts free. */
const choice = shallowRef<SizeChoice>(FREE);
/** The fixed or typed size was larger than the screen and shrank to fit it. */
const fitted = ref(false);
/** The open size menu: `label` hangs it under the size label, `pointer` beside the crosshair before
 * a drag (with the label of the choice at `label`), `window` under the window chip. `from` is the
 * crosshair when a `pointer` menu opened, where a size picked from it goes: the pointer itself has
 * moved onto the row by the time a click picks it. */
const menu = shallowRef<{ at: "label" | "pointer" | "window"; x: number; y: number; above: number; label: Point | null; from: Point | null } | null>(null);
const menuAt = ref<Point>({ x: -9999, y: -9999 });
const savedSizes = ref<SavedSize[]>([]);
/** The open send list (⌘↩, Send) with what it lists, and where it stands. */
const sendList = shallowRef<SendTargets | null>(null);
const sendAt = ref<Point>({ x: -9999, y: -9999 });
/** The open menu behind More, and where it stands. */
const moreOpen = ref(false);
const moreAt = ref<Point>({ x: -9999, y: -9999 });
/** Whether this platform and this capture offer an action: Send only where the core can press keys
 * in another app, Copy subject only where Vision lifts subjects (macOS 14), Upload only while
 * Settings allow uploads. */
function offered(id: ActionId): boolean {
  if (id === "send") return can("sendToApp");
  if (id === "copy-subject") return can("subjectLift");
  if (id === "upload") return uploadsAllowed.value;
  if (id === "beautify") return beautifiable.value;
  if (id === "pin-live") return can("livePin");
  if (id === "scroll") return can("scrollCapture");
  if (id === "watch") return can("areaWatch");
  return true;
}
/** The action bar's buttons. */
const actions = computed(() => ACTIONS.filter((a) => !a || offered(a.id)));
/** The rows of the menu behind More; a group with no row left takes its separator along. */
const moreItems = computed(() => MORE.filter((a) => !a || offered(a.id)).filter((a, i, all) => a || (i > 0 && i < all.length - 1)));
/** Copy subject has been looking for 300 ms: the More button, which holds it, turns into a ring and a light passes
 * over the selection. */
const subjectSlow = ref(false);
/** The ruler is on: no dim, loupe, window hover or size label, and the measures take the pointer. */
const rulerOn = ref(false);
/** This page holds the keyboard, so the ruler's bar shows here and on no other display. */
const keyHeld = ref(false);
const rulerEl = ref<InstanceType<typeof Ruler> | null>(null);
const pickerEl = ref<InstanceType<typeof ColorCard> | null>(null);
/** Beautify for this capture (`beautify.ts`); its panel stands beside the action bar. */
const beautify = useOverlayBeautify(say);
const beautifyEl = ref<InstanceType<typeof BeautifyPanel> | null>(null);
const beautifyAt = ref<Point>({ x: -9999, y: -9999 });
/** The window a click took, while the selection is still that window. */
const picked = usePickedWindow(sel, displayId);
/** The choices the user made for the whole capture, kept the same on every display. */
const shared = useSharedChoices(
  displayId,
  () => frame.value?.captureId ?? null,
  () => ({ windowMode: windowMode.value, ruler: rulerOn.value, picker: mode.value === "pick", size: choice.value, beautify: beautify.shared.value }),
  (other) => {
    choice.value = other.size;
    beautify.adopt(other.beautify);
    if (sel.value || (mode.value !== "idle" && mode.value !== "pick")) return;
    if (other.ruler !== rulerOn.value) (other.ruler ? openRuler : closeRuler)();
    if (other.picker && mode.value !== "pick") openPicker();
    else if (!other.picker && mode.value === "pick") {
      pickerEl.value?.stop();
      pickerBack();
    }
    if (other.windowMode !== windowMode.value) setWindowMode(other.windowMode);
  },
);
/** The scrolling capture's state while the mode is "scroll" (`capture://scroll`). */
const scroll = shallowRef<ScrollProgress | null>(null);
/** A wheel turned outside the selection, where it scrolls nothing the capture sees. */
const scrollOutside = ref(false);
/** Auto was pressed without Accessibility: the strip asks for it. */
const scrollAsking = ref(false);
let outsideTimer = 0;

const frameHost = ref<HTMLElement | null>(null);
const lensHost = ref<HTMLElement | null>(null);
const toolsEl = ref<HTMLElement | null>(null);
const actionsEl = ref<HTMLElement | null>(null);
const stripEl = ref<HTMLElement | null>(null);
const chipEl = ref<HTMLElement | null>(null);
// What follows the pointer, written without a render of the page (see "per-frame painting").
const dimEl = ref<HTMLElement | null>(null);
const edgeEl = ref<HTMLElement | null>(null);
const sizeEl = ref<HTMLElement | null>(null);
const sizeLabel = ref<InstanceType<typeof SizeLabel> | null>(null);
const sizeMenu = ref<InstanceType<typeof SizeMenu> | null>(null);
const sendListEl = ref<InstanceType<typeof SendList> | null>(null);
const moreEl = ref<InstanceType<typeof MoreMenu> | null>(null);
const lineH = ref<HTMLElement | null>(null);
const lineV = ref<HTMLElement | null>(null);
const loupeEl = ref<HTMLElement | null>(null);
const swatchEl = ref<HTMLElement | null>(null);
const hexEl = ref<HTMLElement | null>(null);
const xyEl = ref<HTMLElement | null>(null);

let ctx: CanvasRenderingContext2D | null = null;
let lens: CanvasRenderingContext2D | null = null;
let pixels: Uint8ClampedArray | null = null;
/** The capture whose frame the canvas holds, so the ruler never reads the last capture's pixels. */
let loadedId: number | null = null;
/** The frame pixel the lens shows, so a move within one pixel draws nothing; -1 for a new frame. */
const lensAt = { x: -1, y: -1 };
/** The newest pointer move not handled yet: moves are handled once per animation frame. */
let pendingMove: MouseEvent | null = null;
let moveFrame = 0;
let movedAt = 0;
let start: Point | null = null;
/** A press beside a selection that holds drawings, until it is a drag or let go. */
let replacing: Point | null = null;
let grab: { offset: Point; origin: Rect; handle: [number, number] | null } | null = null;
let busy = false;
/** Counts the finished selections, so an output that waited knows whether its own is still there (`settled`). */
let finishes = 0;
let hintTimer = 0;
let noticeTimer = 0;

// ------------------------------------------------------------------------------- geometry

const clamp = (v: number, a: number, b: number) => Math.max(a, Math.min(b, v));
/** Frame pixels per point on each axis. */
const ratio = computed(() => {
  const f = frame.value;
  return f ? { x: f.frameSize.width / view.w, y: f.frameSize.height / view.h } : { x: 1, y: 1 };
});
/** A point in frame pixels, the annotation document's coordinates. */
const toFrame = (p: Point) => ({ x: p.x * ratio.value.x, y: p.y * ratio.value.y });
/** How far a press may miss a handle, in frame pixels. */
const reach = computed(() => HANDLE_HIT * ratio.value.x);
/** A selection in frame pixels, each edge rounded as the core rounds it (`selection_to_frame`). */
function frameRect(r: Rect): { x: number; y: number; width: number; height: number } | null {
  const f = frame.value;
  if (!f) return null;
  const { width: fw, height: fh } = f.frameSize;
  const x0 = clamp(Math.round(r.x * ratio.value.x), 0, fw);
  const y0 = clamp(Math.round(r.y * ratio.value.y), 0, fh);
  const x1 = clamp(Math.round((r.x + r.w) * ratio.value.x), 0, fw);
  const y1 = clamp(Math.round((r.y + r.h) * ratio.value.y), 0, fh);
  return x1 > x0 && y1 > y0 ? { x: x0, y: y0, width: x1 - x0, height: y1 - y0 } : null;
}
const box = (r: Rect) => ({ left: `${r.x}px`, top: `${r.y}px`, width: `${r.w}px`, height: `${r.h}px` });
const at = (p: { x: number; y: number }) => ({ left: `${p.x}px`, top: `${p.y}px` });

function fromCorners(a: Point, b: Point): Rect {
  const x0 = clamp(Math.min(a.x, b.x), 0, view.w);
  const y0 = clamp(Math.min(a.y, b.y), 0, view.h);
  const x1 = clamp(Math.max(a.x, b.x), 0, view.w);
  const y1 = clamp(Math.max(a.y, b.y), 0, view.h);
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

const inside = (r: Rect, p: Point) => p.x > r.x && p.y > r.y && p.x < r.x + r.w && p.y < r.y + r.h;

function windowAt(p: Point): OverlayWindow | null {
  const f = frame.value;
  if (!f) return null;
  return f.windows.find((w) => inside({ x: w.rect.x, y: w.rect.y, w: w.rect.width, h: w.rect.height }, p)) ?? null;
}

function handleAt(r: Rect, p: Point): [number, number] | null {
  for (const [fx, fy] of HANDLES) {
    if (Math.hypot(p.x - (r.x + fx * r.w), p.y - (r.y + fy * r.h)) <= HANDLE_HIT) return [fx, fy];
  }
  return null;
}

const RESIZE_CURSORS: Record<string, string> = {
  "0,0": "nwse-resize",
  "1,1": "nwse-resize",
  "1,0": "nesw-resize",
  "0,1": "nesw-resize",
  "0.5,0": "ns-resize",
  "0.5,1": "ns-resize",
  "0,0.5": "ew-resize",
  "1,0.5": "ew-resize",
};

// ---------------------------------------------------------------------------- what shows

// The template reads only these yes-or-no answers about the selection, which change at its start
// and end, so a drag does not render the page again; the moving parts are painted below.
const hasSel = computed(() => sel.value !== null);
const sizeShown = computed(() => sel.value !== null && sel.value.w > 0 && mode.value !== "scroll");
const showLines = computed(() => mode.value === "idle" && !windowMode.value && !rulerOn.value && heldElsewhere.value === null && pointer.value !== null);
type HandleAt = { key: string; kind: "x" | "y" | null; x: number; y: number };
/** One empty list for every state without handles, so a drag leaves the computed unchanged. */
const NO_HANDLES: HandleAt[] = [];
/** A fixed size has no handles: it only moves. */
const fixed = computed(() => choice.value.kind === "size");
const handles = computed<HandleAt[]>(() => {
  const r = sel.value;
  if (!r || mode.value !== "sel" || fixed.value) return NO_HANDLES;
  return HANDLES.map(([fx, fy, kind]) => ({ key: `${fx},${fy}`, kind, x: r.x + fx * r.w, y: r.y + fy * r.h }));
});
const labelLock = computed(() => lockOf(choice.value, fitted.value));
/** The frame's size, the largest a preset can be. */
const frameLimit = computed(() => ({ width: frame.value?.frameSize.width ?? 0, height: frame.value?.frameSize.height ?? 0 }));
/** The smallest typed size the label applies: the smallest selection, in frame pixels. */
const minPixels = computed(() => ({ width: Math.ceil(MIN_SELECTION * ratio.value.x), height: Math.ceil(MIN_SELECTION * ratio.value.y) }));
const chip = computed(() => {
  const w = hovered.value;
  if (!w || sel.value) return null;
  const name = w.title ? `${w.appName} — ${w.title}` : w.appName;
  return {
    name,
    size: `${Math.round(w.rect.width * ratio.value.x)}`,
    sizeY: `${Math.round(w.rect.height * ratio.value.y)}`,
    cx: w.rect.x + w.rect.width / 2,
    cy: w.rect.y + w.rect.height / 2,
  };
});
const chipAt = ref({ x: 0, y: 0 });

// The annotation engine is not reactive itself; its `rev` counts its changes.
const engine = annotations.engine;
const annotationView = computed(() => ({ k: 1 / ratio.value.x, ox: 0, oy: 0 }));
const liveArea = computed(() => (sel.value ? frameRect(sel.value) : null));
const drawn = computed(() => (engine.rev.value, engine.hasDrawings()));
const undoable = computed(() => (engine.rev.value, annotations.canUndo()));
const redoable = computed(() => (engine.rev.value, annotations.canRedo()));
/** The marking stage of a capture for an agent: its panel, and the tools it leaves in the bar. */
const marking = useMarking(engine, say);
/** Another display's selection holds marks, which a press here must not throw away. */
let marksElsewhere = false;
const markPanel = ref<InstanceType<typeof MarkPanel> | null>(null);
const markAt = computed(() => {
  const at = sel.value && placePanel(sel.value, view, placement.value, placement.value ? (toolsEl.value?.offsetWidth ?? 0) : 0);
  return at ? { left: `${at.x}px`, top: `${at.y}px`, maxHeight: `${at.maxH}px` } : {};
});
/** The strip follows the selected object, or the active tool. */
const stripTool = computed<AnnotateTool | null>(() => (engine.rev.value, engine.optionsTool()));
const noticeAt = computed(() => {
  const p = placement.value;
  if (!p?.strip) return null;
  return { x: clamp(p.strip.x, 8, view.w - 412), y: p.strip.y + 44 };
});

// The text recognition layer reads the selection through this (src/annotate/textLayer.ts), and the
// tools that snap to words share its reading.
const textLayerVisible = ref(false);
/** The bars around the selection, where they will stand once shown; the text layer's chips keep
 * off them. Each layout of the bars makes a new placement, so their sizes are read again. */
const barRects = computed(() => {
  const p = placement.value;
  if (!p || !barsShown.value || mode.value !== "sel") return [];
  const box = (el: HTMLElement | null, at: { x: number; y: number } | null) =>
    el && at ? [{ x: at.x, y: at.y, width: el.offsetWidth, height: el.offsetHeight }] : [];
  return [
    ...box(toolsEl.value, p.tools),
    ...box(stripTool.value ? stripEl.value : null, p.strip),
    ...(sensitive.open.value ? [] : box(actionsEl.value, p.actions)),
  ];
});
const textLayer: TextLayerContext = {
  area: liveArea,
  view: annotationView,
  pixels: () => (liveArea.value ? annotations.pixels(liveArea.value) : null),
  colorSpace: computed(() => frame.value?.colorSpace ?? "srgb"),
  scale: computed(() => ratio.value.x),
  visible: textLayerVisible,
  clear: barRects,
  recognition: useRecognition(),
};
provide(TEXT_LAYER, textLayer);
// The selection is read once it is drawn, not while it is dragged or moved.
const snapWords = useSnapWords(engine, textLayer, computed(() => mode.value === "sel"));
const snapProblem = snapWords.problem;

// Smart redaction (D28): D opens the list of what it found in the action bar's place, its bottom
// edge level with the selection's, on the side where the bar stands.
const sensitive = useSensitive(textLayer, engine);
const sensitiveShown = computed(() => sensitive.open.value && barsShown.value && mode.value === "sel" && hasSel.value);
const SENSITIVE_W = 264;
const sensitiveAt = computed(() => {
  const r = sel.value;
  if (!r) return { left: "-9999px", top: "-9999px" };
  const right = r.x + r.w + 8;
  const left = r.x - 8 - SENSITIVE_W;
  const fitsRight = right + SENSITIVE_W + 8 <= view.w;
  const inside = !fitsRight && left < 8;
  const x = fitsRight ? right : !inside ? left : clamp(r.x + r.w - 8 - SENSITIVE_W, 8, view.w - 8 - SENSITIVE_W);
  let bottom = inside ? r.y + r.h - 8 : r.y + r.h;
  // A selection near the top of the screen leaves no room above its bottom edge: the panel then
  // hangs from its top instead.
  let top = bottom - 8 < 200 ? Math.max(8, r.y) : null;
  // It stays off the tool bar, on the side of it with more room.
  const bar = barRects.value[0];
  if (bar && x < bar.x + bar.width && x + SENSITIVE_W > bar.x && (top !== null ? bar.y + bar.height > top : bar.y < bottom)) {
    if (bar.y > view.h - bar.y - bar.height) {
      top = null;
      bottom = Math.min(bottom, bar.y - 8);
    } else top = bar.y + bar.height + 8;
  }
  if (top !== null) return { left: `${x}px`, top: `${top}px`, maxHeight: `${view.h - 8 - top}px` };
  return { left: `${x}px`, bottom: `${view.h - bottom}px`, maxHeight: `${bottom - 8}px` };
});

function toggleSensitive(): void {
  if (sensitive.open.value) {
    sensitive.close();
    void layoutBars();
    return;
  }
  if (!frame.value || !sel.value || mode.value !== "sel") return;
  tool.value = null;
  annotations.setTool(null);
  beautify.open.value = false;
  closeSend();
  menu.value = null;
  sensitive.start();
}

/** Redact (↩): the found items become blurs or pixelations, and their tool is chosen so its
 * strength shows in the strip. */
function applySensitive(): void {
  const kind = sensitive.apply();
  if (!kind) return;
  tool.value = kind;
  annotations.setTool(kind);
  void layoutBars();
}

// ------------------------------------------------------------------------- the voice notes
//
// V held down listens and its release writes a numbered note where the pointer was
// (`useVoiceNotes.ts`). The pill and the cards stand beyond the tool bar and its strip.

const voice = useVoiceNotes({ engine, say, ready: () => mode.value === "sel" });
const voiceEl = ref<InstanceType<typeof VoiceNote> | null>(null);
const voiceBox = ref<HTMLElement | null>(null);
const voiceAt = ref<Point>({ x: -9999, y: -9999 });
/** The pointer's last place inside the selection: the button and the bars lie beside it. */
let lastInside: Point | null = null;
const tools = computed(() => (marking.open.value ? MARK_TOOLS : TOOLS.filter((item) => item?.id !== "voice" || voice.enabled.value)));
watch(tools, () => void layoutBars());

/** Where a note spoken now goes, in frame pixels, or `null` while none can be spoken. In the
 * marking stage every note belongs to a box and is typed in the panel. */
function voicePoint(): { x: number; y: number } | null {
  const r = sel.value;
  if (!r || mode.value !== "sel" || marking.open.value || busy || annotations.busy()) return null;
  const p = pointer.value && inside(r, pointer.value) ? pointer.value : lastInside;
  return toFrame(p && inside(r, p) ? p : { x: r.x + r.w / 2, y: r.y + r.h / 2 });
}

function pressVoice(e: MouseEvent): void {
  const p = e.button === 0 ? voicePoint() : null;
  if (p) voice.press(p, "pointer");
}

/** Puts the pill or the card 8 px beyond the bars, on their side of the selection, or on the
 * other side of the bars where the screen ends; it never covers them. */
async function placeVoice(): Promise<void> {
  await nextTick();
  const el = voiceBox.value;
  const p = placement.value;
  if (!el || !p || !toolsEl.value) return;
  const w = el.offsetWidth;
  const h = el.offsetHeight;
  const strip = stripTool.value ? p.strip : null;
  const top = Math.min(p.tools.y, strip?.y ?? p.tools.y);
  const bottom = Math.max(p.tools.y + toolsEl.value.offsetHeight, strip ? strip.y + (stripEl.value?.offsetHeight ?? 36) : 0);
  const under = bottom + 8;
  const over = top - 8 - h;
  const fitsUnder = under + h <= view.h - 8;
  const y = p.tSide === "below" ? (fitsUnder ? under : over) : over >= 8 ? over : under;
  const want = { x: clamp(p.tools.x, 8, view.w - 8 - w), y: clamp(y, 8, view.h - 8 - h), w, h };
  const bars = barRects.value.map((b) => ({ x: b.x, y: b.y, w: b.width, h: b.height }));
  const free = clear(want, bars, view, sel.value ?? want);
  voiceAt.value = { x: Math.round(free.x), y: Math.round(free.y) };
}
watch([voice.pill, voice.card, placement, stripTool], ([pill, card]) => {
  if (pill || card) void placeVoice();
});

/** Before an output: waits until the notes that are still read are in the drawing. Answers whether
 * the output may go on; it stops when Esc took the notes back or one of them was not written. */
async function notesWritten(): Promise<boolean> {
  if (busy || !voice.active()) return true;
  busy = true;
  try {
    return await voice.settled();
  } finally {
    busy = false;
  }
}

/** The permission card's button. The system's question would open under the overlay, so the
 * capture closes first: into the history, or into the editor when the history keeps nothing. */
async function askForVoice(): Promise<void> {
  const c = voice.card.value;
  const f = frame.value;
  const r = sel.value;
  if (c?.kind !== "noPermission" || !f || !r || busy) return;
  if (!c.keeps) {
    if (await handOff()) await voice_ask_permission().catch((error) => console.warn("voice_ask_permission", error));
    return;
  }
  busy = true;
  try {
    engine.finishText();
    const rendered = renderedSelection(f, r);
    if (!(await settled())) return;
    if (rendered) {
      await keepDrawings(f);
      await voice_keep_capture_rendered(rendered);
    } else await voice_keep_capture({ captureId: f.captureId, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } });
  } catch (error) {
    say(errorText(error));
  } finally {
    busy = false;
  }
}

// --------------------------------------------------------------------- per-frame painting
//
// The parts that follow the pointer (the dim, the selection's edge, the size label, the crosshair
// and the loupe) are written straight to the DOM, so a move costs a few style writes instead of a
// render of the whole page with its bars. Each moves by `transform` on a layer of its own, and the
// dim and the edge are boxes of one solid colour, which WebKit composites without a backing store:
// moving the selection repaints nothing. The kit's dim, one box-shadow around the hole, repainted
// the whole display at its full resolution on every move.

const dpr = () => window.devicePixelRatio || 1;
const written = new WeakMap<HTMLElement, Record<string, string>>();

/** Sets one style property, and skips a write that would change nothing. */
function put(el: HTMLElement, name: string, value: string): void {
  let seen = written.get(el);
  if (!seen) written.set(el, (seen = {}));
  if (seen[name] === value) return;
  seen[name] = value;
  el.style.setProperty(name, value);
}

function text(el: Element | null, value: string): void {
  if (el && el.textContent !== value) el.textContent = value;
}

/** A box of `w` × `h` points at (`x`, `y`), moved by its transform. */
function setBox(el: HTMLElement, x: number, y: number, w: number, h: number): void {
  put(el, "transform", `translate(${x}px, ${y}px)`);
  put(el, "width", `${Math.max(0, w)}px`);
  put(el, "height", `${Math.max(0, h)}px`);
}

/** Where the size label sits: as the bars' placement puts it, or 6 px above the selection's
 * top-left corner, inside it when that corner is too close to the top. */
function labelPoint(r: Rect): Point {
  if (placement.value && mode.value === "sel") return placement.value.size;
  return r.y - 30 >= 8 ? { x: r.x, y: r.y - 30 } : { x: r.x + 6, y: r.y + 6 };
}

/** A coordinate in WebKit's layout units: a CSS length is cut to 1/64 point. */
const lu = (v: number) => Math.trunc(v * 64) / 64;

/** A coordinate on the device pixel grid, rounded half away from zero, the way WebKit snaps the
 * edges of a box. The kit's boxes land on these pixels, so the painted parts land there too, and
 * two neighbours share an edge with no seam and no doubled dim between them. */
function snap(v: number, d: number): number {
  const n = lu(v) * d;
  return (n < 0 ? -Math.round(-n) : Math.round(n)) / d;
}

/** The dim around `hole`, or over the whole display without one: four bands, and four corner
 * pieces where a window's hole is rounded. */
function paintDim(host: HTMLElement, hole: Rect | null, radius: number): void {
  const [top, bottom, left, right, tl, tr, bl, br] = Array.from(host.children) as HTMLElement[];
  const d = dpr();
  const W = view.w;
  const H = view.h;
  let l = 0;
  let t = 0;
  let r = 0;
  let b = 0;
  if (hole) {
    l = snap(hole.x, d);
    t = snap(hole.y, d);
    r = snap(lu(hole.x) + lu(hole.w), d);
    b = snap(lu(hole.y) + lu(hole.h), d);
  }
  const cl = clamp(l, 0, W);
  const cr = clamp(r, cl, W);
  const ct = clamp(t, 0, H);
  const cb = clamp(b, ct, H);
  setBox(top, 0, 0, W, ct);
  setBox(bottom, 0, cb, W, H - cb);
  setBox(left, 0, ct, cl, cb - ct);
  setBox(right, cr, ct, W - cr, cb - ct);
  // CSS shrinks radii that do not fit the box. A piece spans whole device pixels, so its layer is
  // never resampled along the edges it shares with the bands; its circle stays where the hole's
  // corner is (overlay.css).
  const k = radius > 0 ? Math.min(radius, (r - l) / 2, (b - t) / 2) : 0;
  const s = k > 0 ? Math.ceil(k * d) / d : 0;
  put(host, "--o-dim-r", `${k}px`);
  put(host, "--o-dim-far", `${s - 2 * k}px`);
  setBox(tl, l, t, s, s);
  setBox(tr, r - s, t, s, s);
  setBox(bl, l, b - s, s, s);
  setBox(br, r - s, b - s, s, s);
}

/** Four strips around the box (`l`, `t`)–(`r`, `b`) less the hole (`hl`, `ht`)–(`hr`, `hb`); a
 * ring without a hole is a filled box, as WebKit draws a border or an inset shadow too wide for
 * its box. */
function ring(strips: HTMLElement[], l: number, t: number, r: number, b: number, hl: number, ht: number, hr: number, hb: number): void {
  if (hr <= hl || hb <= ht) {
    hl = hr = l;
    ht = hb = b;
  }
  const [top, bottom, left, right] = strips;
  setBox(top, l, t, r - l, ht - t);
  setBox(bottom, l, hb, r - l, b - hb);
  setBox(left, l, ht, hl - l, hb - ht);
  setBox(right, hr, ht, r - hr, hb - ht);
}

/** The selection's edge on the pixels where the kit's `.g-selection` draws it: its iris border
 * outside the box (a border is a whole number of device pixels, at least one) and its 1 pt light
 * inset hairline inside. */
function paintEdge(host: HTMLElement, r: Rect): void {
  const strips = Array.from(host.children) as HTMLElement[];
  const d = dpr();
  const x0 = lu(r.x);
  const y0 = lu(r.y);
  const x1 = x0 + lu(r.w);
  const y1 = y0 + lu(r.h);
  const o = EDGE_IRIS;
  const bw = Math.max(1, Math.floor(o * d)) / d;
  const at = (v: number) => snap(v, d);
  ring(strips.slice(0, 4), at(x0 - o), at(y0 - o), at(x1 + o), at(y1 + o), at(x0 - o + bw), at(y0 - o + bw), at(x1 + o - bw), at(y1 + o - bw));
  ring(strips.slice(4, 8), at(x0), at(y0), at(x1), at(y1), at(x0 + 1), at(y0 + 1), at(x1 - 1), at(y1 - 1));
}

// Post-flush effects run after the render that mounts their elements, in the same task as the
// change, so nothing shows in a stale place.
watchEffect(
  () => {
    const host = dimEl.value;
    if (!host) return;
    const s = sel.value;
    const w = s ? null : hovered.value;
    paintDim(host, s ?? (w && { x: w.rect.x, y: w.rect.y, w: w.rect.width, h: w.rect.height }), w ? (w.cornerRadius ?? 10) : 0);
  },
  { flush: "post" },
);
watchEffect(
  () => {
    const host = edgeEl.value;
    const r = sel.value;
    if (host && r) paintEdge(host, r);
  },
  { flush: "post" },
);
watchEffect(
  () => {
    const el = sizeEl.value;
    const r = sel.value;
    if (!el || !r) return;
    const p = labelPoint(r);
    const d = dpr();
    put(el, "transform", `translate(${snap(p.x, d)}px, ${snap(p.y, d)}px)`);
    // The pixels the core will crop, so a fixed size reads exactly as it was chosen.
    const area = frameRect(r);
    sizeLabel.value?.write(area?.width ?? Math.round(r.w * ratio.value.x), area?.height ?? Math.round(r.h * ratio.value.y));
  },
  { flush: "post" },
);
watchEffect(
  () => {
    const h = lineH.value;
    const v = lineV.value;
    // `showLines` first: a hidden crosshair does not wake for every move.
    if (!h || !v || !showLines.value || !pointer.value) return;
    const p = pointer.value;
    const d = dpr();
    put(h, "transform", `translate(0px, ${snap(p.y, d)}px)`);
    put(v, "transform", `translate(${snap(p.x, d)}px, 0px)`);
  },
  { flush: "post" },
);

// ---------------------------------------------------------------------------------- loupe

function updateLoupe(p: Point): void {
  if (!ctx || !lens || !frame.value) return;
  const px = clamp(Math.floor(p.x * ratio.value.x), 0, ctx.canvas.width - 1);
  const py = clamp(Math.floor(p.y * ratio.value.y), 0, ctx.canvas.height - 1);
  // A move within one frame pixel shows the same lens and the same colour.
  if (px !== lensAt.x || py !== lensAt.y) {
    lensAt.x = px;
    lensAt.y = py;
    drawLens(lens, ctx.canvas, px, py, LENS_CELLS);
    const rgb = pixelAt(ctx, pixels, px, py);
    // HEX is sRGB: a P3 frame's bytes are converted, and a colour outside sRGB shows with ≈.
    const reading = readColor({ space: frame.value.colorSpace, bytes: rgb });
    text(hexEl.value, `${reading.out ? "≈ " : ""}${hex(reading.srgb)}`);
    text(xyEl.value, `${px}, ${py}`);
    if (swatchEl.value) put(swatchEl.value, "background", cssColor(rgb, frame.value.colorSpace));
  }
  const placed = placeLoupe(p.x, p.y, view);
  if (loupeEl.value) put(loupeEl.value, "transform", `translate(${placed.x}px, ${placed.y}px)`);
  loupeShown.value = true;
}

// ----------------------------------------------------------------------------- the bars

async function layoutBars(): Promise<void> {
  const r = sel.value;
  if (!r || !toolsEl.value || !actionsEl.value) return;
  await nextTick();
  const tools = toolsEl.value;
  const actions = actionsEl.value;
  const strip = stripEl.value;
  const active = tools.querySelector<HTMLElement>('.g-btn[aria-pressed="true"]:not([data-id="voice"])');
  const center = active ? active.parentElement!.offsetLeft + active.offsetLeft + active.offsetWidth / 2 : 0;
  const widestTip = Math.max(0, ...[...actions.querySelectorAll<HTMLElement>(".g-tip")].map((e) => e.offsetWidth));
  placement.value = place(
    r,
    view,
    { w: tools.offsetWidth, h: tools.offsetHeight },
    { w: actions.offsetWidth, h: actions.offsetHeight },
    strip ? { w: strip.offsetWidth, h: strip.offsetHeight, center: active ? center : strip.offsetWidth / 2 } : null,
    widestTip,
    { w: sizeEl.value?.offsetWidth ?? 0, h: sizeEl.value?.offsetHeight ?? 0 },
  );
  await nextTick();
  // A tool tip near a screen edge pins to the button's side.
  const p = placement.value;
  for (const wrap of tools.querySelectorAll<HTMLElement>(".g-tipwrap")) {
    const tip = wrap.lastElementChild as HTMLElement;
    const half = tip.offsetWidth / 2;
    const cx = p.tools.x + wrap.offsetLeft + wrap.offsetWidth / 2;
    wrap.removeAttribute("data-align");
    if (cx - half < 8) wrap.dataset.align = "start";
    else if (cx + half > view.w - 8) wrap.dataset.align = "end";
  }
}

async function showBars(): Promise<void> {
  await layoutBars();
  requestAnimationFrame(() => (barsShown.value = true));
}

// ----------------------------------------------------------------------------- the flow

function resetSelection(): void {
  mode.value = "idle";
  sel.value = null;
  hovered.value = null;
  barsShown.value = false;
  placement.value = null;
  start = null;
  replacing = null;
  grab = null;
  picked.drop();
  beautify.open.value = false;
  sensitive.close();
  closeSend();
  voice.reset();
  lastInside = null;
  marking.reset();
  annotations.clear();
}

function resetAll(): void {
  resetSelection();
  heldElsewhere.value = null;
  marksElsewhere = false;
  windowMode.value = false;
  tool.value = null;
  annotations.setTool(null);
  textLayerVisible.value = false;
  snapWords.reset();
  uploads.cancel();
  pendingMove = null;
  pointer.value = null;
  loupeShown.value = false;
  lensAt.x = lensAt.y = -1;
  hintFaded.value = false;
  notice.value = null;
  noModels.value = false;
  allTips.value = false;
  choice.value = FREE;
  fitted.value = false;
  menu.value = null;
  rulerOn.value = false;
  scroll.value = null;
  scrollOutside.value = false;
  scrollAsking.value = false;
  clearTimeout(hintTimer);
  clearTimeout(noticeTimer);
  clearTimeout(outsideTimer);
}

async function begin(next: OverlayFrame): Promise<void> {
  if (next.display.id !== displayId) return;
  resetAll();
  frame.value = next;
  void beautify.start(next);
  windowMode.value = next.mode === "window";
  rulerOn.value = next.mode === "ruler";
  if (next.mode === "pickColor") mode.value = "pick";
  shared.start();
  loadedId = null;
  // The core gives the keyboard to the display under the pointer; focus events say the rest.
  keyHeld.value = next.pointer !== null || document.hasFocus();
  view.w = window.innerWidth;
  view.h = window.innerHeight;

  if (!frameHost.value || !lensHost.value) return;
  ctx = ensureContext(frameHost.value, next.colorSpace, "frame");
  lens = ensureContext(lensHost.value, next.colorSpace, "lens");
  // Setting a canvas's size clears and reallocates it even when the size is the same.
  const lensPixels = LENS_SIZE * dpr();
  if (lens.canvas.width !== lensPixels) lens.canvas.width = lensPixels;
  if (lens.canvas.height !== lensPixels) lens.canvas.height = lensPixels;

  let loaded;
  try {
    loaded = await loadFrame(ctx, next);
  } catch (error) {
    console.error("[glimpsfy] the frame did not load", error);
    await modes.reportFailure(next, displayId, error);
    return;
  }
  pixels = loaded.pixels;
  loadedId = next.captureId;
  annotations.attach(next, ctx.canvas, loaded.pixels, view.w);
  if (mode.value === "pick") pickerEl.value?.open(next.pointer);
  if (next.pointer) {
    pointer.value = next.pointer;
    if (!rulerOn.value && mode.value !== "pick") updateLoupe(next.pointer);
  }
  await nextTick();
  if (frame.value?.captureId !== next.captureId) return;

  // Only the timings go into the frame callbacks: WebKit holds back the frames of a hidden
  // window, and a callback holding `loaded` would keep the frame's pixels alive after the capture.
  const { fetchMs, decodeMs, drawMs, bytes } = loaded;
  await overlay_ready(next.captureId, displayId);
  const ready = performance.now();
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      void overlay_painted(next.captureId, displayId, { fetchMs, decodeMs, drawMs, paintMs: performance.now() - ready, bytes });
    }),
  );
  hintTimer = window.setTimeout(() => (hintFaded.value = true), 2000);
}

function end(closed: CaptureClosed): void {
  if (frame.value?.captureId !== closed.captureId) return;
  resetAll();
  beautify.stop();
  frame.value = null;
  pixels = null;
  loadedId = null;
  annotations.detach();
}

/** The frozen frame's pixels for the ruler's snapping, once this capture's frame is drawn. */
const rulerSource = () => (ctx && loadedId !== null && loadedId === frame.value?.captureId ? pixelSource(ctx, pixels) : null);

/** M before a selection: the ruler takes over the frozen screen. */
function openRuler(): void {
  rulerOn.value = true;
  windowMode.value = false;
  hovered.value = null;
  loupeShown.value = false;
  menu.value = null;
  hintFaded.value = true;
}

/** The frozen frame for the colour picker, which reads its pixels. */
const frameCanvas = () => ctx;
const framePixels = () => pixels;

/** I before a selection: the colour picker takes the frozen screen, without the dim. */
function openPicker(): void {
  mode.value = "pick";
  hovered.value = null;
  loupeShown.value = false;
  menu.value = null;
  hintFaded.value = true;
  pickerEl.value?.open(pointer.value);
}

/** Esc in a picker that I opened, with no comparison left: back to the area selection. */
function pickerBack(): void {
  mode.value = "idle";
  if (!pointer.value) return;
  if (windowMode.value) {
    hovered.value = windowAt(pointer.value);
    void placeChip();
  } else updateLoupe(pointer.value);
}

/** Esc in a ruler that M opened, with no measure left: back to the area selection. */
function closeRuler(): void {
  rulerOn.value = false;
  if (pointer.value) updateLoupe(pointer.value);
}

/** The ruler's keys; Esc clears its measures first and then closes it, or the capture when the
 * ruler's own shortcut opened it. */
function rulerKey(e: KeyboardEvent): void {
  if (e.key === "Escape") {
    e.preventDefault();
    if (rulerEl.value?.escape()) return;
    if (frame.value?.mode === "ruler") return close();
    return closeRuler();
  }
  if (rulerEl.value?.key(e)) e.preventDefault();
}

function finishSelection(r: Rect, windowId: number | null = null): void {
  sel.value = r;
  picked.drop();
  // What an agent gets is always the drawn crop, so its window is not captured on its own.
  const f = frame.value;
  if (f && windowId !== null && f.afterSelection !== "mark") picked.take(f.captureId, windowId, r);
  annotations.setSelection(frameRect(r));
  hovered.value = null;
  mode.value = "sel";
  loupeShown.value = false;
  hintFaded.value = true;
  void finishByMode(r);
}

/** Waits until the core has what an output of the selection depends on: the clicked window's own
 * image and the beautify style. Answers whether that selection is still there; an output of one the
 * user has replaced meanwhile must not leave. */
async function settled(): Promise<boolean> {
  const own = finishes;
  const f = frame.value;
  await picked.settled();
  await beautify.settled();
  return own === finishes && frame.value === f && sel.value !== null && mode.value !== "drag";
}

/** The mode's action on a finished selection (`modes.ts`): the bars, or copy, save or copy text. */
async function finishByMode(r: Rect): Promise<void> {
  const f = frame.value;
  if (!f) return;
  busy = true;
  const own = ++finishes;
  try {
    const selection = { captureId: f.captureId, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } };
    const finished = await modes.finish(f, selection, settled);
    if (finished === "gone") return;
    if (finished === "empty") say(t("ocr.empty"));
    if (finished === "scroll") {
      busy = false;
      return void startScroll();
    }
    if (finished === "livePin") {
      busy = false;
      await showBars();
      return await pinLive();
    }
    if (finished === "mark" && !marking.open.value) {
      await marking.start(f.captureId);
      if (frame.value !== f) return;
      if (tool.value !== "step") setTool("step");
    }
    if (finished === "watch") {
      busy = false;
      await showBars();
      return openWatch();
    }
    if (finished !== "done") void showBars();
  } catch (error) {
    // Copy text without the PP-OCR models (a fresh Linux install) says so and offers Settings.
    if (f.afterSelection === "copyText" && (await modelsMissing(error))) noModels.value = true;
    else say(errorText(error));
    void showBars();
  } finally {
    if (own === finishes) busy = false;
  }
}

// A selection on this display holds the capture: the other displays drop theirs, and the core
// keeps the keyboard here wherever the pointer goes (`windows::follow_pointer`). A press that
// starts over on this display empties and refills `sel` in one tick, which sends nothing.
watch(
  () => sel.value !== null,
  (held) => {
    const f = frame.value;
    if (f) void send(held ? OVERLAY_SELECTION_STARTED : OVERLAY_SELECTION_ENDED, { captureId: f.captureId, displayId });
  },
);

watch(
  () => marking.rows.value.length > 0,
  (held) => {
    const f = frame.value;
    if (f) void send(OVERLAY_MARKS_HELD, { captureId: f.captureId, displayId, held });
  },
);

function close(): void {
  if (frame.value) void capture_close(frame.value.captureId);
}

/** Closes the capture and opens Settings › Text recognition, where the models are downloaded. */
function openModels(): void {
  close();
  void window_open_settings("ocr").catch((error) => console.warn("window_open_settings", error));
}

function say(text: string): void {
  notice.value = text;
  clearTimeout(noticeTimer);
  noticeTimer = window.setTimeout(() => (notice.value = null), 2400);
}

function errorText(error: unknown): string {
  const code = error instanceof ApiError ? error.code : "internal";
  const key = `error.${code}` as Key;
  const known: Key[] = ["error.permission_denied", "error.not_implemented", "error.io", "error.not_found"];
  return tp(known.includes(key) ? key : "error.other");
}

async function act(id: ActionId): Promise<void> {
  if (id === "close") return close();
  if (id === "beautify") return toggleBeautify();
  if (id === "send") return toggleSend();
  if (id === "copy-text") return toggleTextLayer();
  if (id === "copy-subject") return copySubject();
  if (id === "record") return record();
  if (id === "pin-live") return pinLive();
  if (id === "scroll") return startScroll();
  if (id === "more") return toggleMore();
  if (id === "open-editor") return void (await handOff());
  if (id === "save-as") return saveAs();
  if (id === "watch") return openWatch();
  if (id === "upload") {
    // ⌘U does nothing while the button is hidden.
    if (!(await notesWritten())) return;
    if (uploadsAllowed.value && frame.value && sel.value && !busy && mode.value === "sel") void uploads.start();
    return;
  }
  if (!WORKING_ACTIONS.includes(id)) return say(t("overlay.notReady"));
  if (!(await notesWritten())) return;
  const f = frame.value;
  const r = sel.value;
  if (!f || !r || busy || mode.value !== "sel") return;
  busy = true;
  const selection = { captureId: f.captureId, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } };
  try {
    engine.finishText();
    const rendered = renderedSelection(f, r);
    if (!(await settled())) return;
    if (id === "pin") {
      // A pin with drawings opens where the selection was, as a plain capture's pin does.
      await pin_open(rendered ? { kind: "rendered", path: await output_stage_rendered(rendered), selection } : { kind: "capture", selection });
      await capture_close(f.captureId, "pinned");
    } else if (rendered) {
      await keepDrawings(f);
      await (id === "copy" ? output_copy_rendered(rendered) : output_save_rendered({ ...rendered, format: saveFormat() }));
    } else {
      await (id === "copy" ? output_copy(selection) : output_save(selection, saveFormat()));
    }
  } catch (error) {
    say(errorText(error));
  } finally {
    busy = false;
  }
}

// ------------------------------------------------------------------------------- live pin

const liveCard = ref<InstanceType<typeof LivePinCard> | null>(null);

/** Pins the selection live (⌥⌘P): the pin follows its window, so drawings stay behind. Without a
 * single window under the selection, or with four live pins, a card offers the frozen pin. */
async function pinLive(): Promise<void> {
  const f = frame.value;
  const r = sel.value;
  if (!f || !r || busy || mode.value !== "sel" || !can("livePin")) return;
  busy = true;
  try {
    engine.finishText();
    const opened = await pin_open_live({ captureId: f.captureId, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } });
    if (opened === "opened") await capture_close(f.captureId, "pinned");
    else void liveCard.value?.show(opened);
  } catch (error) {
    say(errorText(error));
  } finally {
    busy = false;
  }
}

function barClick(id: ActionId): void {
  liveCard.value?.close();
  if (id !== "more") moreOpen.value = false;
  void act(id);
}
function startAgain(): void {
  annotations.clear();
  resetSelection();
}
// The cards belong to the selection they opened for.
watch(sel, () => {
  liveCard.value?.close();
  watchCard.value?.close();
});

// ------------------------------------------------------------------------------ area watch

const watchCard = ref<InstanceType<typeof WatchCard> | null>(null);

/** Asks what to wait for in the selection (W); the card starts the watch, which closes the
 * capture. */
function openWatch(): void {
  if (!sel.value || busy || mode.value !== "sel" || marking.open.value || !can("areaWatch")) return;
  engine.finishText();
  liveCard.value?.close();
  closeMenu();
  closeSend();
  void watchCard.value?.show();
}
/** Cancel in the card goes back to the bars, or closes a capture that was opened to watch. */
function leaveWatch(): void {
  if (frame.value?.afterSelection === "watch") close();
}
/** Without the text models (a fresh Linux install) a text cannot be waited for. */
async function watchFailed(error: unknown): Promise<void> {
  if (await modelsMissing(error)) noModels.value = true;
  else say(errorText(error));
}

/** Copy subject (⌥⌘B): every subject in the selection goes to the clipboard as one transparent
 * PNG and the capture closes, as it does for Copy. Vision always looks at the capture under the
 * drawings; a selection without a subject says so and stays open. Esc closes the capture, which
 * stops the search. */
async function copySubject(): Promise<void> {
  if (!(await notesWritten())) return;
  const f = frame.value;
  const r = sel.value;
  if (!f || !r || busy || mode.value !== "sel" || !can("subjectLift")) return;
  busy = true;
  const job = jobName();
  const slow = window.setTimeout(() => (subjectSlow.value = true), 300);
  try {
    engine.finishText();
    const rendered = renderedSelection(f, r);
    const selection = { captureId: f.captureId, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } };
    const done = rendered ? await subject_copy_rendered(rendered, job) : await subject_copy(selection, job);
    if (done.subjects === 0) say(t("editor.subject.none"));
  } catch (error) {
    if (!(error instanceof ApiError && error.code === "cancelled")) say(errorText(error));
  } finally {
    clearTimeout(slow);
    subjectSlow.value = false;
    busy = false;
  }
}

/** Save as (⇧⌘S): the save panel, then a new file in the format of the chosen extension. A
 * cancelled panel brings the overlay back with the selection as it was. */
async function saveAs(): Promise<void> {
  if (!(await notesWritten())) return;
  const f = frame.value;
  const r = sel.value;
  if (!f || !r || busy || mode.value !== "sel") return;
  busy = true;
  try {
    engine.finishText();
    const rendered = renderedSelection(f, r);
    const selection = { captureId: f.captureId, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } };
    if (!(await settled())) return;
    if (rendered) await keepDrawings(f);
    await (rendered ? output_save_as_rendered(rendered) : output_save_as(selection));
  } catch (error) {
    if (!(error instanceof ApiError && error.code === "cancelled")) say(errorText(error));
  } finally {
    busy = false;
  }
}

/** Record (⌘R): the selection, or the window a click took, becomes the target of a recording's
 * setup, and the capture closes so the setup's frame is what shows. */
async function record(): Promise<void> {
  const f = frame.value;
  const r = sel.value;
  if (!f || !r || busy || mode.value !== "sel") return;
  busy = true;
  try {
    const target =
      picked.current.value !== null
        ? { mode: "window" as const, displayId, windowId: picked.current.value.id }
        : { mode: "area" as const, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } };
    await record_setup(target);
    await capture_close(f.captureId, "recording");
  } catch (error) {
    say(errorText(error));
  } finally {
    busy = false;
  }
}

/** With drawings, the page renders the selection at the frame's resolution and the core encodes
 * and delivers those pixels; without them, `null`, and the core crops the frame itself. */
function renderedSelection(f: OverlayFrame, r: Rect): RenderedImage | null {
  if (!annotations.hasDrawings()) return null;
  annotations.setSelection(frameRect(r));
  const image = annotations.render();
  if (!image) throw new ApiError("invalid_argument", "the selection is empty");
  return { source: { kind: "capture", captureId: f.captureId, displayId }, ...image };
}

/** Send in the marking stage: the core first checks the click or the key that led here, then the
 * drawn selection goes to it with the notes, and the capture closes. */
async function sendMarks(): Promise<void> {
  const f = frame.value;
  const r = sel.value;
  if (!f || !r || busy || mode.value !== "sel" || !marking.rows.value.length || !markPanel.value) return;
  busy = true;
  marking.sending.value = true;
  try {
    await marks_confirm(f.captureId, markPanel.value.sendRect());
    engine.finishText();
    const image = renderedSelection(f, r);
    if (!image?.area) throw new ApiError("invalid_argument", "there is no mark to send");
    await marks_send(image, payload(marking.rows.value, image.area, image));
  } catch (error) {
    if (frame.value === f) say(error instanceof ApiError && error.code === "not_confirmed" ? t("overlay.mark.pressAgain") : errorText(error));
  } finally {
    busy = false;
    marking.sending.value = false;
  }
}

/** The keys the marking stage changes: ⌘↩ sends, Return copies nothing, and no output's chord or
 * hidden tool's letter works, since what is drawn here leaves only through Send. */
function markKey(e: KeyboardEvent): boolean {
  if (e.key === "Enter") {
    if (commandHeld(e) && !e.shiftKey && !e.altKey && !e.repeat) void sendMarks();
    return true;
  }
  // ⌃ works as ⌘ does in the overlay's chords.
  if (e.metaKey || e.ctrlKey) return keyLetter(e) !== "z";
  const match = e.altKey ? undefined : toolForKey(keyLetter(e));
  return match !== undefined && !marksWith(match.id);
}

/** Hands the drawings over before a rendered output, so its history entry keeps them editable. The
 * output never waits on a failure here: the entry then holds the flattened image alone. */
async function keepDrawings(f: OverlayFrame): Promise<void> {
  try {
    const cut = annotations.selectionDocument();
    if (cut) await capture_set_document(f.captureId, displayId, cut.document, cut.area);
  } catch (error) {
    console.warn("capture_set_document", error);
  }
}

/** Copy text (⇧⌘C) shows the text recognition layer over the selection, or hides it. */
function toggleTextLayer(): void {
  if (!frame.value || !sel.value || mode.value !== "sel") return;
  if (!textLayerComponent) return say(t("overlay.notReady"));
  menu.value = null;
  textLayerVisible.value = !textLayerVisible.value;
}

// ------------------------------------------------------------------------- the send list

/** Send (⌘↩) opens the list of targets beside the action bar, on the side away from the
 * selection, with the target sent to last chosen; a second press closes it. */
async function toggleSend(): Promise<void> {
  if (sendList.value) return closeSend();
  const f = frame.value;
  if (!f || !sel.value || busy || mode.value !== "sel" || !can("sendToApp")) return;
  menu.value = null;
  moreOpen.value = false;
  beautify.open.value = false;
  try {
    const list = await send_list_targets();
    if (frame.value?.captureId !== f.captureId || mode.value !== "sel") return;
    sendList.value = list;
    await placeSend();
  } catch (error) {
    say(errorText(error));
  }
}

async function placeSend(): Promise<void> {
  await nextTick();
  sendAt.value = besideBar(sendListEl.value?.$el, "send") ?? sendAt.value;
}

/** Where a list that button `id` opened stands: beside the action bar, level with the button, and
 * whole on the screen. */
function besideBar(el: HTMLElement | undefined, id: ActionId): Point | null {
  const bar = actionsEl.value;
  const p = placement.value;
  if (!el || !bar || !p) return null;
  const w = el.offsetWidth;
  const h = el.offsetHeight;
  const right = p.actions.x + bar.offsetWidth + 8;
  const left = p.actions.x - 8 - w;
  // The far side is the bar's outer one; a bar inside the selection prefers the right as well.
  const fitsRight = right + w <= view.w - 8;
  const fitsLeft = left >= 8;
  const x = p.aSide === "left" ? (fitsLeft ? left : right) : fitsRight ? right : fitsLeft ? left : clamp(right, 8, view.w - 8 - w);
  const button = bar.querySelector<HTMLElement>(`.g-btn[data-id="${id}"]`);
  const y = p.actions.y + (button ? button.parentElement!.offsetTop + button.offsetTop : 0) - 6;
  // It stays beside its bar and moves up or down off the tool bar and the strip.
  const top = clamp(y, 8, view.h - 8 - h);
  const across = barRects.value.filter((b) => x < b.x + b.width && x + w > b.x);
  const free = [top, ...across.flatMap((b) => [b.y - 8 - h, b.y + b.height + 8])].filter(
    (v) => v >= 8 && v + h <= view.h - 8 && !across.some((b) => v < b.y + b.height && v + h > b.y),
  );
  return { x: Math.round(x), y: Math.round(free.length ? free.reduce((a, b) => (Math.abs(b - top) < Math.abs(a - top) ? b : a)) : top) };
}

/** Closes the list or the menu that stands beside the action bar. */
function closeSend(): void {
  sendList.value = null;
  sendAt.value = { x: -9999, y: -9999 };
  moreOpen.value = false;
}

/** More opens the menu of the actions used less often in the send list's place, or closes it. */
async function toggleMore(): Promise<void> {
  const open = !moreOpen.value;
  closeSend();
  if (!open || !sel.value || busy || mode.value !== "sel") return;
  menu.value = null;
  beautify.open.value = false;
  moreAt.value = { x: -9999, y: -9999 };
  moreOpen.value = true;
  await nextTick();
  moreAt.value = besideBar(moreEl.value?.$el, "more") ?? moreAt.value;
}

function pickMore(id: ActionId): void {
  moreOpen.value = false;
  void act(id);
}

// The list belongs to the selection it opened for: a moved or redrawn selection closes it.
watch(sel, () => {
  if (sendList.value || moreOpen.value) closeSend();
});

// ------------------------------------------------------------------------------ beautify

/** Beautify changes the image Copy, Save and Upload deliver; copy text, a series and an agent
 * take none, so F and the button are left out there. */
const beautifiable = computed(() => {
  const after = frame.value?.afterSelection;
  return after === "annotate" || after === "copy" || after === "save";
});
const beautifyShown = computed(() => beautify.open.value && barsShown.value && mode.value === "sel" && hasSel.value);
/** The selection is the window a click took, so only the padding and the background apply. */
const beautifyWindow = computed(() => picked.current.value !== null && picked.current.value.size !== null);
/** The image the panel sizes, in points: the window's own image or the selection. */
const beautifyPoints = computed(() => {
  const size = picked.current.value?.size;
  const area = sel.value ? frameRect(sel.value) : null;
  const px = size ?? area ?? { width: 0, height: 0 };
  return { width: px.width / ratio.value.x, height: px.height / ratio.value.y };
});
/** The Match colour of the selection's outer band, as the core takes it. */
const beautifyMatch = computed<[number, number, number] | null>(() => {
  const f = frame.value;
  const area = beautifyShown.value && sel.value ? frameRect(sel.value) : null;
  if (!f || !area || !ctx) return null;
  if (pixels) return edgeMedian({ data: pixels, width: f.frameSize.width, height: f.frameSize.height }, area);
  try {
    return edgeMedian(ctx.getImageData(area.x, area.y, area.width, area.height, { colorSpace: f.colorSpace }));
  } catch {
    return null;
  }
});
/** The frozen frame under the selection; a window's own image has its rounded corners. */
const beautifyPreview = computed<PreviewSource | null>(() => {
  const area = beautifyShown.value && sel.value ? frameRect(sel.value) : null;
  if (!area || !ctx) return null;
  const id = beautifyWindow.value ? picked.current.value?.id : undefined;
  const win = id !== undefined ? frame.value?.windows.find((w) => w.id === id) : null;
  const corners = beautify.settings.value?.output.windowCorners ?? true;
  const imageRadius = win && corners ? (win.cornerRadius ?? 10) * ratio.value.x : 0;
  return { image: ctx.canvas, from: area, scale: ratio.value.x, imageRadius };
});
const beautifyImage = useBackgroundImage(() => {
  const bg = beautify.style.value.background;
  return bg.kind === "image" ? bg.path : null;
}, 640);
/** The size label's glyph: iris while on, faint when F skipped the automatic preset. */
const beautifyGlyph = computed(() => (!beautifiable.value ? null : beautify.on.value ? "on" : beautify.autoId.value ? "off" : null));

/** The action bar's button opens the panel beside the bar, or closes it; opening turns beautify
 * on unless F or the panel's switch already set it for this capture (`beautify.ts`). */
function toggleBeautify(): void {
  if (beautify.open.value) {
    beautify.open.value = false;
    return;
  }
  if (!frame.value || !sel.value || mode.value !== "sel" || !beautifiable.value) return;
  closeSend();
  menu.value = null;
  sensitive.close();
  beautify.show();
}

/** The panel stands 8 px beside the action bar, its top at the bar's, on the bar's far side from
 * the selection, or on the other side when that side has no room. */
async function placeBeautify(): Promise<void> {
  await nextTick();
  const el = beautifyEl.value?.$el as HTMLElement | undefined;
  const bar = actionsEl.value;
  const p = placement.value;
  if (!el || !bar || !p) return;
  const w = el.offsetWidth;
  const h = el.offsetHeight;
  const right = p.actions.x + bar.offsetWidth + 8;
  const left = p.actions.x - 8 - w;
  const fitsRight = right + w <= view.w - 8;
  const fitsLeft = left >= 8;
  const x = p.aSide === "left" ? (fitsLeft ? left : right) : fitsRight ? right : fitsLeft ? left : clamp(right, 8, view.w - 8 - w);
  // The button leads the bar, so the panel's top meets the bar's (row 12, Y1); a button further
  // down would lower it by its distance from the first.
  const top = (b: HTMLElement | null) => (b ? b.parentElement!.offsetTop + b.offsetTop : 0);
  const y = p.actions.y + top(bar.querySelector<HTMLElement>('.g-btn[data-id="beautify"]')) - top(bar.querySelector<HTMLElement>(".g-btn"));
  const next = { x: Math.round(x), y: Math.round(clamp(y, 8, view.h - 8 - h)) };
  if (next.x !== beautifyAt.value.x || next.y !== beautifyAt.value.y) beautifyAt.value = next;
}

watch([beautifyShown, placement], ([shown]) => {
  if (shown) void placeBeautify();
  else beautifyAt.value = { x: -9999, y: -9999 };
});
// The panel grows with its warnings and its name field, and keeps to the screen.
let beautifySized: ResizeObserver | null = null;
watch(beautifyEl, (panel) => {
  beautifySized?.disconnect();
  beautifySized = null;
  const el = panel?.$el as HTMLElement | undefined;
  if (!el) return;
  beautifySized = new ResizeObserver(() => void placeBeautify());
  beautifySized.observe(el);
});

/** The panel's style for this capture: a change of the panel's values is the capture's own. */
const changeBeautify = (style: BeautifyStyle) => beautify.change(style);
const beautifyPng = () => (beautify.pngOnce.value = true);
/** Save's format for this image alone: PNG once the panel chose it over JPEG. */
const saveFormat = () => (beautify.pngOnce.value ? ("png" as const) : null);

/** Sends the selection to the target, or copies its path (`target` null). With drawings the page
 * renders the selection, as Copy does. The capture closes once the target is known to be
 * sendable; a missing target leaves it open and says so. */
async function sendSelection(target: string | null): Promise<void> {
  if (!(await notesWritten())) return;
  const f = frame.value;
  const r = sel.value;
  if (!f || !r || busy || mode.value !== "sel") return;
  closeSend();
  busy = true;
  const selection = { captureId: f.captureId, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } };
  try {
    engine.finishText();
    const rendered = renderedSelection(f, r);
    if (!(await settled())) return;
    if (rendered) await keepDrawings(f);
    if (rendered) await send_rendered(rendered, target);
    else if (target) await send_to_app({ kind: "selection", selection }, target);
    else await send_copy_path({ kind: "selection", selection });
  } catch (error) {
    say(errorText(error));
  } finally {
    busy = false;
  }
}

/** Copy path (⌥⌘C) works without the list, and everywhere. */
const copyPath = () => sendSelection(null);
const sendTo = (bundleId: string) => sendSelection(bundleId);

/** Edit targets… and the Accessibility note leave the capture for Settings › Output or for
 * System Settings, which would open under the overlay. */
function editTargets(): void {
  close();
  void window_open_settings("output").catch((error) => console.warn("window_open_settings", error));
}

function openAccessibility(): void {
  close();
  void permissions_open_settings("accessibility").catch((error) => console.warn("permissions_open_settings", error));
}

// -------------------------------------------------------------------- the scrolling capture

/** ⌘↓: the selection becomes a scrolling capture. The frozen frame and the drawings step aside
 * until Esc brings them back, the bars give way to the strip and its bar, and the core opens the
 * hole that lets the wheel through to the app under the selection. */
async function startScroll(): Promise<void> {
  const f = frame.value;
  const r = sel.value;
  if (!f || !r || busy || mode.value !== "sel" || !can("scrollCapture")) return;
  busy = true;
  engine.finishText();
  closeSend();
  menu.value = null;
  textLayerVisible.value = false;
  try {
    const selection = { captureId: f.captureId, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } };
    const started = await capture_start_scroll(selection);
    if (frame.value?.captureId !== f.captureId) return;
    scroll.value = started;
    scrollOutside.value = false;
    scrollAsking.value = false;
    mode.value = "scroll";
    barsShown.value = false;
    cursor.value = "default";
  } catch (error) {
    // The capture closed while the core started the stream; there is nothing to report.
    if (frame.value?.captureId !== f.captureId || (error instanceof ApiError && error.code === "cancelled")) return;
    say(errorText(error));
    void showBars();
  } finally {
    busy = false;
  }
}

/** Space: Glimpsfy scrolls the page itself, or stops. Without Accessibility the strip asks. */
async function toggleAuto(): Promise<void> {
  const p = scroll.value;
  if (!p || mode.value !== "scroll") return;
  if (!p.auto && !p.autoAllowed) {
    scrollAsking.value = true;
    return;
  }
  try {
    scroll.value = await capture_set_autoscroll(!p.auto);
    scrollAsking.value = false;
  } catch (error) {
    if (error instanceof ApiError && error.code === "permission_denied") scrollAsking.value = true;
    else if (error instanceof ApiError && error.code === "not_found") say(t("scroll.noWindow"));
    else say(errorText(error));
  }
}

/** ⌘Z: the last movement's rows leave the result. */
async function undoScroll(): Promise<void> {
  if (mode.value !== "scroll") return;
  try {
    scroll.value = await capture_undo_scroll();
  } catch (error) {
    say(errorText(error));
  }
}

/** ↩, Done: the result opens in the editor, and the capture closes (`end` follows). */
async function finishScroll(): Promise<void> {
  if (mode.value !== "scroll" || busy) return;
  if (!scroll.value?.height) return say(t("scroll.empty"));
  busy = true;
  try {
    await capture_finish_scroll();
  } catch (error) {
    say(errorText(error));
  } finally {
    busy = false;
  }
}

/** Esc, Cancel: the result is dropped. A capture opened for the scrolling capture alone closes;
 * any other goes back to its frozen selection with its drawings and its bars. */
async function cancelScroll(): Promise<void> {
  const f = frame.value;
  if (!f || mode.value !== "scroll" || busy) return;
  busy = true;
  try {
    await capture_cancel_scroll();
  } catch (error) {
    console.warn("[glimpsfy] capture_cancel_scroll", error);
  } finally {
    busy = false;
  }
  if (frame.value?.captureId !== f.captureId || mode.value !== "scroll" || f.afterSelection === "scroll") return;
  scroll.value = null;
  scrollOutside.value = false;
  scrollAsking.value = false;
  clearTimeout(outsideTimer);
  mode.value = "sel";
  void showBars();
}

/** The strip, the bar or a pop that lies over the selection keeps the pointer from its hole. */
function coverScroll(rects: Rect[]): void {
  if (mode.value !== "scroll") return;
  capture_cover_scroll(rects.map((r) => ({ x: r.x, y: r.y, width: r.w, height: r.h }))).catch((error) =>
    console.warn("[glimpsfy] capture_cover_scroll", error),
  );
}

/** The scrolling capture's keys: Space, ↩, Esc and ⌘Z; the rest do nothing while it runs. */
function scrollKey(e: KeyboardEvent): void {
  const command = isMac() ? e.metaKey || e.ctrlKey : e.ctrlKey;
  if (e.key === "Escape") {
    e.preventDefault();
    if (scrollAsking.value) {
      scrollAsking.value = false;
      return;
    }
    void cancelScroll();
    return;
  }
  if (e.key === "Enter") {
    e.preventDefault();
    void finishScroll();
    return;
  }
  if (e.key === " " && !command) {
    e.preventDefault();
    if (!e.repeat) void toggleAuto();
    return;
  }
  if (command && !e.shiftKey && keyLetter(e) === "z") {
    e.preventDefault();
    void undoScroll();
  }
}

/** A wheel the overlay itself hears turned outside the selection, where the capture sees nothing
 * move: the strip says where to scroll. */
function onWheel(e: WheelEvent): void {
  if (mode.value !== "scroll" || !sel.value || inside(sel.value, point(e))) return;
  scrollOutside.value = true;
  clearTimeout(outsideTimer);
  outsideTimer = window.setTimeout(() => (scrollOutside.value = false), OUTSIDE_MS);
}

// ------------------------------------------------------------------------- the size menu

/** Opens the size menu under the size label, beside the crosshair before a drag, or under the
 * window chip in window mode (where its presets are off). It is measured once it is drawn and
 * kept on the screen: below its anchor, or above it when the bottom has no room. */
async function openMenu(at: "label" | "pointer" | "window"): Promise<void> {
  if (!frame.value) return;
  moreOpen.value = false;
  const chipBox = chipEl.value;
  if (at === "label" && sel.value) {
    const p = labelPoint(sel.value);
    menu.value = { at, x: p.x, y: p.y + 30, above: p.y - 6, label: null, from: null };
  } else if (at === "window" && chip.value && chipBox) {
    const cx = chipAt.value.x + chipBox.offsetWidth / 2;
    menu.value = { at, x: cx - 150, y: chipAt.value.y + chipBox.offsetHeight + 8, above: chipAt.value.y - 8, label: null, from: null };
  } else {
    const p = pointer.value ?? { x: view.w / 2, y: view.h / 2 };
    const label = p.y - 30 >= 8 ? { x: p.x, y: p.y - 30 } : { x: p.x + 6, y: p.y + 6 };
    menu.value = { at: at === "label" ? "pointer" : at, x: p.x + 8, y: p.y + 8, above: p.y - 8, label: at === "window" ? null : label, from: { x: p.x, y: p.y } };
    loupeShown.value = false;
  }
  void loadSavedSizes().then((list) => (savedSizes.value = list));
  await placeMenu();
}

async function placeMenu(): Promise<void> {
  await nextTick();
  const m = menu.value;
  const el = sizeMenu.value?.$el as HTMLElement | undefined;
  if (!m || !el) return;
  const h = el.offsetHeight;
  const y = m.y + h <= view.h - 8 ? m.y : m.above - h >= 8 ? m.above - h : clamp(m.y, 8, view.h - 8 - h);
  menuAt.value = { x: Math.round(clamp(m.x, 8, view.w - 8 - el.offsetWidth)), y: Math.round(y) };
}

// The ruler (M) takes the whole screen, and the size menu does not open over it.
watch(rulerOn, (on) => {
  if (on) menu.value = null;
});

function closeMenu(): void {
  menu.value = null;
  menuAt.value = { x: -9999, y: -9999 };
  if (mode.value === "idle" && pointer.value && !windowMode.value) updateLoupe(pointer.value);
}

function toggleMenu(): void {
  if (menu.value?.at === "label") closeMenu();
  else void openMenu("label");
}

/** A new selection, or the drawn one changed, as one step: the drawings' crop follows it. */
function applySelection(r: Rect): Promise<void> {
  sel.value = r;
  annotations.setSelection(frameRect(r));
  return layoutBars();
}

/**
 * Takes a choice of the menu. A fixed size goes to the selection's top-left corner, or to the
 * crosshair before there is a selection, which it then is; a ratio reshapes the selection inside
 * itself, around its centre. `keep` (a ratio stepped to with ← or →) leaves the menu open.
 */
function choose(next: SizeChoice, keep: boolean): void {
  if (!frame.value) return;
  const from = menu.value?.from ?? null;
  if (!keep) closeMenu();
  const k = ratio.value;
  const r = mode.value === "sel" ? sel.value : null;
  if (next.kind === "size") {
    const at = r ?? from ?? pointer.value ?? { x: view.w / 2, y: view.h / 2 };
    const placed = placeSize({ x: at.x, y: at.y }, next.width, next.height, view, k);
    choice.value = next;
    fitted.value = placed.fitted;
    if (r) void applySelection(placed.box);
    else {
      heldElsewhere.value = null;
      finishSelection(placed.box);
    }
    return;
  }
  choice.value = next;
  fitted.value = false;
  if (next.kind === "ratio" && r) {
    // The menu stays under the label, which moved with the selection's corner.
    void applySelection(ratioInside(r, ratioValue(next.ratio), k)).then(() => {
      if (keep && menu.value?.at === "label") void openMenu("label");
    });
  }
}

/** A size typed into the label: the selection takes it from its top-left corner without locking
 * it, moving in and shrinking only as a fixed size does. */
function applyTyped(width: number, height: number): void {
  const r = sel.value;
  if (!r || mode.value !== "sel") return;
  const placed = placeSize({ x: r.x, y: r.y }, width, height, view, ratio.value);
  choice.value = FREE;
  fitted.value = placed.fitted;
  void applySelection(placed.box);
}

async function saveCurrent(name: string): Promise<void> {
  const area = sel.value && mode.value === "sel" ? frameRect(sel.value) : null;
  if (!area) return;
  try {
    savedSizes.value = await saveSize(name, area.width, area.height);
  } catch (error) {
    say(errorText(error));
  }
}

async function removeSaved(size: SavedSize): Promise<void> {
  try {
    savedSizes.value = await removeSavedSize(size);
  } catch (error) {
    say(errorText(error));
  }
}

/** The point a selection's edge takes for the pointer at `p`. The browser cuts the pointer to whole
 * points, so on the last one it stands at the screen's own edge. */
const toEdge = (p: Point): Point => ({ x: p.x >= view.w - 1 ? view.w : p.x, y: p.y >= view.h - 1 ? view.h : p.y });

/** The selection a drag from `from` to `p` makes, held to the locked ratio if there is one. */
function dragged(start: Point, end: Point): Rect {
  const from = toEdge(start);
  const p = toEdge(end);
  const locked = lockedRatio(choice.value);
  return locked ? ratioBox(from, p, locked, view, ratio.value) : fromCorners(from, p);
}

/** Upload (⌘U): the selection, or its rendering with the drawings, once the provider is checked
 * and, the first time, confirmed. */
const uploads = uploadFlow({
  async send(provider) {
    const f = frame.value;
    const r = sel.value;
    if (!f || !r || busy) return;
    busy = true;
    try {
      engine.finishText();
      const rendered = renderedSelection(f, r);
      const selection = { captureId: f.captureId, displayId, rect: { x: r.x, y: r.y, width: r.w, height: r.h } };
      if (!(await settled())) return;
      if (rendered) await keepDrawings(f);
      await (rendered ? upload_capture_rendered(rendered, provider) : upload_capture(selection, provider));
    } finally {
      busy = false;
    }
  },
  file() {
    const f = frame.value;
    const r = sel.value;
    if (!f || !r) return null;
    const rendered = renderedSelection(f, r);
    const area = frameRect(r);
    const thumb = rendered ? thumbnailOfPixels(rendered) : area && ctx ? thumbnail(ctx.canvas, area) : null;
    const size = rendered ?? area;
    return { name: t("annotate.upload.selection"), thumbnail: thumb, width: size?.width ?? null, height: size?.height ?? null, format: "PNG", bytes: null };
  },
  say,
});
const uploadAsk = uploads.asking;

/** Opens the capture in the editor with its drawings (⌘O); the overlay closes. Answers whether
 * the editor took it. */
async function handOff(): Promise<boolean> {
  if (!(await notesWritten())) return false;
  const f = frame.value;
  const r = sel.value;
  if (!f || !r || busy || mode.value !== "sel") return false;
  busy = true;
  try {
    engine.finishText();
    annotations.setSelection(frameRect(r));
    // The editor keeps the capture's beautify style in the document, where it stays editable.
    const doc = JSON.parse(annotations.documentJson()) as Record<string, unknown>;
    if (beautify.on.value) doc.beautify = writeBeautify(clamped(beautify.style.value));
    else delete doc.beautify;
    await beautify.settled();
    await editor_open_capture(f.captureId, displayId, JSON.stringify(doc));
    return true;
  } catch (error) {
    say(errorText(error));
    return false;
  } finally {
    busy = false;
  }
}

/** A text action that brings another app forward (A3) leaves the capture first: the drawings go
 * to the editor, and a capture without them closes. Copying never comes here. */
async function leave(run: () => Promise<void>): Promise<void> {
  if (!(await notesWritten())) return;
  const f = frame.value;
  if (!f) return;
  if (annotations.hasDrawings()) {
    if (!(await handOff())) return;
  } else {
    try {
      await capture_close(f.captureId);
    } catch (error) {
      return say(errorText(error));
    }
  }
  try {
    await run();
  } catch (error) {
    console.warn("[glimpsfy] text action", error);
  }
}

function setTool(id: ToolId): void {
  if (id === "undo") return annotations.undo();
  if (id === "redo") return annotations.redo();
  if (id === "sensitive") return toggleSensitive();
  // The microphone is held (`pressVoice`), so its click chooses nothing.
  if (id === "voice") return;
  moreOpen.value = false;
  // A drawing tool puts the list of smart redaction away.
  if (sensitive.open.value) sensitive.close();
  tool.value = tool.value === id ? null : id;
  annotations.setTool(tool.value as AnnotateTool | null);
  void layoutBars();
}

// ---------------------------------------------------------------------------- the pointer

function point(e: MouseEvent): Point {
  return { x: clamp(e.clientX, 0, view.w), y: clamp(e.clientY, 0, view.h) };
}

/** Handles the move waiting for its frame now, so a press, a release or a key sees the pointer
 * where it is and a selection ends exactly where the drag did. */
function flushMove(): void {
  const e = pendingMove;
  pendingMove = null;
  if (e) handleMove(e);
}

function onMoveFrame(): void {
  moveFrame = 0;
  flushMove();
}

// Moves are handled at most once per animation frame, with the newest position: the screen can
// show no more than that, and a fast mouse sends several moves per frame.
function onMouseMove(e: MouseEvent): void {
  // A drawing gesture takes every move, so a pen stroke keeps each point the pointer passed.
  if (mode.value === "sel" && annotations.busy()) {
    flushMove();
    handleMove(e);
    return;
  }
  pendingMove = e;
  const now = performance.now();
  if (!moveFrame) {
    movedAt = now;
    moveFrame = requestAnimationFrame(onMoveFrame);
  } else if (now - movedAt > MOVE_WAIT_MS) {
    movedAt = now;
    flushMove();
  }
}

function onMouseDown(e: MouseEvent): void {
  flushMove();
  if (e.button !== 0 || !frame.value) return;
  const p = point(e);
  e.preventDefault();
  // While the page scrolls, a press outside the selection keeps it: the bar ends the mode.
  if (mode.value === "scroll") return;
  if (rulerOn.value) return rulerEl.value?.press(p, e);
  if (mode.value === "pick") return pickerEl.value?.press(e.shiftKey);
  // A press beside the open size menu only closes it.
  if (menu.value) return closeMenu();
  if (liveCard.value?.open) return liveCard.value.close();
  if (watchCard.value?.open) return watchCard.value.close();
  // So does a press beside the send list or the menu behind More.
  if (sendList.value || moreOpen.value) return closeSend();

  if (mode.value === "sel" && sel.value) {
    const fp = toFrame(p);
    // A press on the screen ends the note being typed, so the keys go to what it picks up.
    if (marking.active.value && document.activeElement instanceof HTMLElement) document.activeElement.blur();
    // With ⌘ held a press only draws: inside the selection the tool starts a new object even on
    // top of another one or on a handle, and no object is picked up.
    const over = commandHeld(e);
    // ⌥ held draws freely; the tips it opened close once a drawing starts.
    const free = e.altKey;
    if (over && engine.tool && inside(sel.value, p)) {
      if (annotations.press(fp, reach.value, true, true, free) === "draw") allTips.value = false;
      return;
    }
    // The selected object's handles come before the selection's, wherever they are.
    if (!over && engine.handleAt(fp, reach.value) && annotations.press(fp, reach.value, true) !== "none") return;
    const handle = fixed.value ? null : handleAt(sel.value, p);
    if (handle) {
      mode.value = "resize";
      grab = { offset: { x: 0, y: 0 }, origin: { ...sel.value }, handle };
      barsShown.value = false;
      fitted.value = false;
      return;
    }
    if (inside(sel.value, p)) {
      // With a tool, a press draws; without one, it picks an object, and on empty ground it
      // moves the selection.
      const pressed = annotations.press(fp, reach.value, true, over, free);
      if (pressed === "draw") allTips.value = false;
      if (pressed !== "none") return;
      mode.value = "move";
      grab = { offset: { x: p.x - sel.value.x, y: p.y - sel.value.y }, origin: { ...sel.value }, handle: null };
      barsShown.value = false;
      return;
    }
    // A press beside a text being typed ends the typing, and a press beside the selection throws
    // drawings away only once it becomes a drag: a stray click cannot be undone.
    if (engine.editingId) return engine.finishText();
    if (engine.hasDrawings() || voice.active()) {
      // Marks and their notes are not thrown away by a drag: Esc and Cancel do that.
      if (marking.rows.value.length) return;
      replacing = p;
      return;
    }
  }

  if (marksElsewhere) return;
  // While another display holds the selection, no window shows as hovered here, so a press
  // draws a new selection rather than taking a window the user could not see.
  if (mode.value === "idle" && windowMode.value && heldElsewhere.value === null) {
    const w = windowAt(p);
    if (w) finishSelection(fromCorners({ x: w.rect.x, y: w.rect.y }, { x: w.rect.x + w.rect.width, y: w.rect.y + w.rect.height }), w.id);
    return;
  }
  startDrag(p);
}

/** Starts a new selection at `p` in place of the one that is there. */
function startDrag(p: Point): void {
  heldElsewhere.value = null;
  resetSelection();
  annotations.clear();
  // A new drag keeps a locked ratio; a fixed size is placed, never dragged, so the drag is free.
  if (fixed.value) choice.value = FREE;
  fitted.value = false;
  mode.value = "drag";
  start = p;
  sel.value = { x: p.x, y: p.y, w: 0, h: 0 };
  hintFaded.value = true;
  cursor.value = "crosshair";
  updateLoupe(p);
}

function handleMove(e: MouseEvent): void {
  if (!frame.value) return;
  const p = point(e);
  pointer.value = p;
  if (sel.value && inside(sel.value, p)) lastInside = p;
  if (mode.value === "scroll") {
    cursor.value = "default";
    return;
  }
  if (rulerOn.value) return rulerEl.value?.move(p, e);
  if (mode.value === "pick") return pickerEl.value?.move(p);
  if (mode.value !== "sel") annotations.hover(null, reach.value);

  switch (mode.value) {
    case "idle":
      if (heldElsewhere.value !== null) {
        loupeShown.value = false;
        hovered.value = null;
        cursor.value = "default";
        break;
      }
      if (windowMode.value) {
        loupeShown.value = false;
        // The chip is measured only when the window under the pointer changes.
        const w = windowAt(p);
        if (w !== hovered.value) {
          hovered.value = w;
          void placeChip();
        }
      } else {
        hovered.value = null;
        // The open size menu stands beside the crosshair, where the loupe would cover it.
        if (menu.value) loupeShown.value = false;
        else updateLoupe(p);
      }
      cursor.value = "crosshair";
      break;
    case "drag":
      if (start) sel.value = dragged(start, p);
      updateLoupe(p);
      break;
    case "move":
      if (grab && sel.value) {
        const r = sel.value;
        let x = clamp(p.x - grab.offset.x, 0, view.w - r.w);
        let y = clamp(p.y - grab.offset.y, 0, view.h - r.h);
        // A fixed size moves by whole frame pixels, so it keeps every one of them.
        if (fixed.value) {
          const k = ratio.value;
          x = clamp(Math.round(x * k.x), 0, Math.round(view.w * k.x) - Math.round(r.w * k.x)) / k.x;
          y = clamp(Math.round(y * k.y), 0, Math.round(view.h * k.y) - Math.round(r.h * k.y)) / k.y;
        }
        sel.value = { ...r, x, y };
      }
      break;
    case "resize":
      if (grab?.handle) {
        const o = grab.origin;
        const [fx, fy] = grab.handle;
        const locked = lockedRatio(choice.value);
        const to = toEdge(p);
        if (locked) {
          sel.value = ratioResize(o, [fx, fy], to, locked, view, ratio.value);
          break;
        }
        const a = { x: fx === 0 ? to.x : o.x, y: fy === 0 ? to.y : o.y };
        const b = { x: fx === 1 ? to.x : o.x + o.w, y: fy === 1 ? to.y : o.y + o.h };
        sel.value = fromCorners(a, b);
      }
      break;
    case "sel":
      if (replacing) {
        const from = replacing;
        if (Math.hypot(p.x - from.x, p.y - from.y) < REPLACE_DRAG) break;
        startDrag(from);
        sel.value = dragged(from, p);
        updateLoupe(p);
        break;
      }
      if (annotations.busy()) {
        annotations.move(toFrame(p), { shift: e.shiftKey, alt: e.altKey });
        break;
      }
      aim(p, commandHeld(e), e.altKey);
      break;
  }
}

/** The cursor and the hover frame for the pointer at `p` over the selection; `over` is ⌘ held,
 * when a press only draws, and `free` is ⌥ held, when a snapping tool shows no text cursor. Also
 * called when ⌘ or ⌥ goes down or up without the pointer moving. */
function aim(p: Point, over: boolean, free = false): void {
  if (!sel.value) return;
  const fp = toFrame(p);
  const within = inside(sel.value, p);
  if (over && engine.tool && within) {
    cursor.value = annotations.cursorAt(fp, reach.value, true, free) ?? "crosshair";
    annotations.hover(null, reach.value);
    return;
  }
  const objectHandle = !over && engine.handleAt(fp, reach.value);
  const handle = fixed.value ? null : handleAt(sel.value, p);
  const drawing = within ? annotations.cursorAt(fp, reach.value, over, free) : null;
  cursor.value = objectHandle ? (drawing ?? "move") : handle ? RESIZE_CURSORS[handle.join(",")] : within ? (drawing ?? "move") : "crosshair";
  // Framed only where a press picks the object up: inside the selection, off its handles.
  annotations.hover(within && !handle && !over ? fp : null, reach.value);
}

function onDoubleClick(e: MouseEvent): void {
  flushMove();
  if (mode.value !== "sel" || !sel.value || !inside(sel.value, point(e))) return;
  annotations.doubleClick(toFrame(point(e)), reach.value);
}

// The crop tool and undo change the crop, and the selection follows it.
watch(
  () => engine.rev.value,
  () => {
    const crop = annotations.cropRect();
    const r = sel.value;
    if (!crop || !r || mode.value !== "sel") return;
    const now = frameRect(r);
    if (now && now.x === crop.x && now.y === crop.y && now.width === crop.width && now.height === crop.height) return;
    sel.value = { x: crop.x / ratio.value.x, y: crop.y / ratio.value.y, w: crop.width / ratio.value.x, h: crop.height / ratio.value.y };
    if (!annotations.busy()) void layoutBars();
  },
);
// The strip's warning (`snapProblem`) makes it wider.
watch([stripTool, snapProblem], () => void layoutBars());
// The size label keeps clear of the bars, and what stands after its numbers makes it wider.
watch([labelLock, beautifyGlyph], () => void layoutBars());

function onMouseUp(e: MouseEvent): void {
  flushMove();
  if (e.button !== 0) return;
  const p = point(e);
  replacing = null;
  if (rulerOn.value) return rulerEl.value?.release(p, e);
  if (annotations.busy()) {
    annotations.end();
    marking.picked();
    void layoutBars();
    return;
  }
  if (mode.value === "drag") {
    const r = sel.value;
    if (r && r.w >= MIN_SELECTION && r.h >= MIN_SELECTION) return finishSelection(r);
    // A click without a drag takes the window under the pointer.
    const w = start && Math.hypot(p.x - start.x, p.y - start.y) < 3 ? windowAt(p) : null;
    if (w) return finishSelection(fromCorners({ x: w.rect.x, y: w.rect.y }, { x: w.rect.x + w.rect.width, y: w.rect.y + w.rect.height }), w.id);
    resetSelection();
    updateLoupe(p);
    return;
  }
  if (mode.value === "move" || mode.value === "resize") {
    const origin = grab?.origin;
    grab = null;
    mode.value = "sel";
    // A handle let go on the opposite edge leaves nothing: the selection goes back to where the
    // resize began, since dropping it would drop its drawings with their undo.
    if (origin && sel.value && (sel.value.w < 1 || sel.value.h < 1)) sel.value = origin;
    if (sel.value) annotations.setSelection(frameRect(sel.value));
    void showBars();
  }
}

function onMouseLeave(): void {
  flushMove();
  annotations.hover(null, reach.value);
  if (mode.value === "pick") pickerEl.value?.leave();
  if (mode.value === "idle") {
    loupeShown.value = false;
    pointer.value = null;
    hovered.value = null;
  }
}

async function placeChip(): Promise<void> {
  await nextTick();
  const c = chip.value;
  const el = chipEl.value;
  if (!c || !el) return;
  const x = Math.round(clamp(c.cx - el.offsetWidth / 2, 8, view.w - 8 - el.offsetWidth));
  const y = Math.round(clamp(c.cy - el.offsetHeight / 2, 8, view.h - 8 - el.offsetHeight));
  if (x !== chipAt.value.x || y !== chipAt.value.y) chipAt.value = { x, y };
}

/** Space: the pointer picks windows, or draws an area again. */
function setWindowMode(picks: boolean): void {
  windowMode.value = picks;
  hintFaded.value = true;
  if (mode.value !== "idle" || rulerOn.value) return;
  hovered.value = picks && pointer.value ? windowAt(pointer.value) : null;
  if (picks) loupeShown.value = false;
  else if (pointer.value) updateLoupe(pointer.value);
  void placeChip();
}

// ---------------------------------------------------------------------------- the keyboard

function onKeyDown(e: KeyboardEvent): void {
  flushMove();
  // A dialog that took the key (the first-upload question's Esc) has prevented its default.
  if (!frame.value || uploadAsk.value || e.defaultPrevented) return;
  // A text being typed takes its own keys, and so do the size label's fields and the size menu's
  // name field. A text that just ended leaves its output chord to the page.
  if (e.target instanceof HTMLTextAreaElement || (e.target instanceof HTMLElement && e.target.isContentEditable && engine.editingId)) return;
  // The beautify panel's sliders and switch keep only their own keys (`BeautifyPanel.vue`).
  if (e.target instanceof HTMLInputElement && e.target.type !== "range" && e.target.type !== "checkbox") return;
  // A key that reached this page shows that it holds the keyboard.
  keyHeld.value = true;
  if (mode.value === "scroll") return scrollKey(e);
  if (rulerOn.value) return rulerKey(e);
  if (mode.value === "pick") {
    if (pickerEl.value?.key(e)) e.preventDefault();
    return;
  }
  if (watchCard.value?.open) {
    if (watchCard.value.key(e)) e.preventDefault();
    return;
  }
  // V listens while it is held; Return and Esc answer the card, and Esc takes a note back first.
  if (voiceEl.value?.enter(e) || voice.keyDown(e, voicePoint)) return;
  // F turns beautify on or off for this capture at any moment, during a drag too; ⇧F is free.
  if (keyLetter(e) === "f" && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey && beautifiable.value) {
    e.preventDefault();
    beautify.toggle();
    return;
  }
  if (liveCard.value?.key(e)) {
    e.preventDefault();
    return;
  }
  if (sendList.value) {
    // Esc and Tab only close the send list; ↑↓, Return and 1–9 are its own.
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      return closeSend();
    }
    if (sendListEl.value?.key(e)) {
      e.preventDefault();
      return;
    }
  }
  if (moreOpen.value) {
    // Esc and Tab only close the menu behind More; ↑↓ and Return are its own, and any other key
    // closes it and does what it always does.
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      return closeSend();
    }
    if (moreEl.value?.key(e)) {
      e.preventDefault();
      return;
    }
    if (!["Alt", "Control", "Meta", "Shift"].includes(e.key)) moreOpen.value = false;
  }
  if (menu.value) {
    // Esc and Tab only close the size menu; its own keys go to it while it is open.
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      return closeMenu();
    }
    if (sizeMenu.value?.key(e)) {
      e.preventDefault();
      return;
    }
  }
  // Tab is the size menu's: before a drag it opens the menu beside the crosshair, during one it
  // steps through the ratios, and after it it opens the menu under the size label. Over the text
  // layer, Tab and ⇧Tab are the layer's.
  if (e.key === "Tab" && !textLayerVisible.value && !e.metaKey && !e.ctrlKey && !e.altKey) {
    e.preventDefault();
    if (mode.value === "drag") {
      choice.value = nextRatio(choice.value, e.shiftKey);
      if (start && pointer.value) sel.value = dragged(start, pointer.value);
    } else if (mode.value === "idle" && heldElsewhere.value === null) {
      void openMenu(windowMode.value ? "window" : "pointer");
    } else if (mode.value === "sel" && sel.value && !annotations.busy()) {
      void openMenu("label");
    }
    return;
  }
  if (e.key === "Escape") {
    e.preventDefault();
    // Esc first closes the list of smart redaction, then ends a drawing gesture or drops the
    // selected object, then closes the beautify panel's menu and the panel, then hides the text
    // layer, and only then closes the capture.
    if (sensitive.open.value) {
      sensitive.close();
      void layoutBars();
      return;
    }
    if (annotations.key(e)) return;
    if (beautify.open.value) {
      if (!beautifyEl.value?.escape()) beautify.open.value = false;
      return;
    }
    if (textLayerVisible.value) {
      textLayerVisible.value = false;
      return;
    }
    if (marking.open.value && !marking.mayLeave()) return;
    return close();
  }
  // I before a selection picks a colour instead.
  if (keyLetter(e) === "i" && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey && mode.value === "idle" && heldElsewhere.value === null) {
    e.preventDefault();
    openPicker();
    return;
  }
  // M before a selection measures the frozen screen instead.
  if (keyLetter(e) === "m" && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey && mode.value === "idle" && heldElsewhere.value === null) {
    e.preventDefault();
    openRuler();
    return;
  }
  // Space picks a window only where a single window can be captured (`windowCapture`).
  if (e.key === " " && mode.value === "idle" && can("windowCapture")) {
    e.preventDefault();
    setWindowMode(!windowMode.value);
    return;
  }
  if (e.key === "Alt" && mode.value === "sel") {
    // During a drag ⌥ only frees the drawing from the words; the tips would cover it.
    if (annotations.busy()) annotations.setFree(true);
    else {
      allTips.value = true;
      if (pointer.value) aim(pointer.value, commandHeld(e), true);
    }
    return;
  }
  if (e.key === commandKeyName() && mode.value === "sel" && pointer.value && !annotations.busy()) {
    aim(pointer.value, true, e.altKey);
    return;
  }
  if (mode.value !== "sel" || !sel.value) return;

  // The selected object's keys: delete, duplicate, order, lock, hide, nudge and ⌥C.
  if (annotations.key(e)) {
    e.preventDefault();
    return;
  }
  if (marking.open.value && markKey(e)) {
    e.preventDefault();
    return;
  }
  // ⌘ on macOS, where ⌃ has always worked too; Ctrl elsewhere, where the Windows key is the system's.
  const command = isMac() ? e.metaKey || e.ctrlKey : e.ctrlKey;
  if (command && !e.shiftKey && keyLetter(e) === "o") {
    e.preventDefault();
    void handOff();
    return;
  }
  // ⌘↩ opens the send list (macOS only), before Return copies. ⌥⌘C copies the path; ⌥ turns
  // the key's character into another one ("ç"), so the key is read by its code.
  if (command && e.key === "Enter") {
    e.preventDefault();
    if (!e.shiftKey && !e.altKey && can("sendToApp")) void act("send");
    return;
  }
  if (command && e.altKey && !e.shiftKey && e.code === "KeyC") {
    e.preventDefault();
    void copyPath();
    return;
  }
  if (command && e.altKey && !e.shiftKey && e.code === "KeyP") {
    e.preventDefault();
    void pinLive();
    return;
  }
  // W asks what to wait for in the selected area.
  if (keyLetter(e) === "w" && !command && !e.metaKey && !e.altKey && !e.shiftKey && can("areaWatch")) {
    e.preventDefault();
    openWatch();
    return;
  }
  if (command && e.altKey && !e.shiftKey && e.code === "KeyB") {
    e.preventDefault();
    void act("copy-subject");
    return;
  }
  if (e.key === "Enter") {
    e.preventDefault();
    // Return redacts what the open list has switched on, and copies otherwise.
    if (sensitive.open.value) return applySensitive();
    void act("copy");
    return;
  }
  // ⌘↓ starts the scrolling capture, before the arrows move the selection.
  if (command && e.key === "ArrowDown" && !e.shiftKey && !e.altKey) {
    e.preventDefault();
    if (can("scrollCapture")) void act("scroll");
    return;
  }
  const arrows: Record<string, Point> = { ArrowLeft: { x: -1, y: 0 }, ArrowRight: { x: 1, y: 0 }, ArrowUp: { x: 0, y: -1 }, ArrowDown: { x: 0, y: 1 } };
  const step = arrows[e.key];
  if (step) {
    e.preventDefault();
    const by = e.shiftKey ? 10 : 1;
    const r = sel.value;
    sel.value = { ...r, x: clamp(r.x + step.x * by, 0, view.w - r.w), y: clamp(r.y + step.y * by, 0, view.h - r.h) };
    annotations.setSelection(frameRect(sel.value));
    void layoutBars();
    return;
  }
  if (command) {
    const k = keyLetter(e);
    if (k === "z") {
      e.preventDefault();
      if (e.shiftKey) annotations.redo();
      else annotations.undo();
      return;
    }
    // Windows and Linux apps also redo with Ctrl+Y.
    if (k === "y" && !isMac() && !e.shiftKey) {
      e.preventDefault();
      annotations.redo();
      return;
    }
    if (k === "s" && e.shiftKey) {
      e.preventDefault();
      void saveAs();
      return;
    }
    const action = actionForChord(`${e.shiftKey ? "⇧" : ""}⌘${k.toUpperCase()}`);
    if (action) {
      e.preventDefault();
      void act(action.id);
    }
    return;
  }
  if (e.altKey) return;
  const match = toolForKey(keyLetter(e));
  if (match) setTool(match.id);
}

function onKeyUp(e: KeyboardEvent): void {
  flushMove();
  voice.keyUp(e);
  if (rulerOn.value) return rulerEl.value?.keyUp(e);
  if (e.key === "Alt") {
    allTips.value = false;
    if (mode.value === "sel" && annotations.busy()) annotations.setFree(false);
    else if (mode.value === "sel" && pointer.value) aim(pointer.value, commandHeld(e), false);
  }
  if (e.key === commandKeyName() && mode.value === "sel" && pointer.value && !annotations.busy()) aim(pointer.value, false, e.altKey);
}

function onFocus(): void {
  keyHeld.value = true;
}

function onBlur(): void {
  keyHeld.value = false;
}

function onResize(): void {
  view.w = window.innerWidth;
  view.h = window.innerHeight;
}

// ------------------------------------------------------------------------------- wiring

// The dev driver (`src-tauri/src/driver.rs`) reads the page's state through this; release
// builds leave it out.
if (import.meta.env.DEV) Object.assign(window, { __overlay: { annotations, engine, sel, mode, frame, tool } });

const stops: (() => void)[] = [];
onMounted(async () => {
  window.addEventListener("mousemove", onMouseMove);
  window.addEventListener("mouseup", onMouseUp);
  window.addEventListener("keydown", onKeyDown);
  window.addEventListener("keyup", onKeyUp);
  window.addEventListener("resize", onResize);
  window.addEventListener("focus", onFocus);
  window.addEventListener("blur", onBlur);
  void annotations.init();
  stops.push(await onWindow<OverlayFrame>(CAPTURE_STARTED, (next) => void begin(next)));
  stops.push(await on<CaptureClosed>(CAPTURE_CLOSED, end));
  stops.push(await shared.listen());
  stops.push(
    await on<{ captureId: number; displayId: number }>(OVERLAY_SELECTION_STARTED, (other) => {
      if (other.displayId === displayId || other.captureId !== frame.value?.captureId) return;
      // A move that came before the news is handled before it, as it was sent.
      flushMove();
      resetSelection();
      heldElsewhere.value = other.displayId;
      loupeShown.value = false;
      pointer.value = null;
      cursor.value = "default";
    }),
  );
  stops.push(
    await on<{ captureId: number; displayId: number; held: boolean }>(OVERLAY_MARKS_HELD, (other) => {
      if (other.displayId !== displayId && other.captureId === frame.value?.captureId) marksElsewhere = other.held;
    }),
  );
  stops.push(
    await on<{ captureId: number; displayId: number }>(OVERLAY_SELECTION_ENDED, (other) => {
      // Only the holder's own end frees this display; an end from a display that just lost the
      // selection to a third one changes nothing.
      if (other.captureId !== frame.value?.captureId || other.displayId !== heldElsewhere.value) return;
      flushMove();
      heldElsewhere.value = null;
      cursor.value = "crosshair";
    }),
  );
  stops.push(
    await on<ScrollProgress>(CAPTURE_SCROLL, (next) => {
      if (next.captureId !== frame.value?.captureId || next.displayId !== displayId || mode.value !== "scroll") return;
      // Something moved in the selection after all.
      if (scrollOutside.value && next.frames > (scroll.value?.frames ?? 0)) scrollOutside.value = false;
      if (next.auto) scrollAsking.value = false;
      scroll.value = next;
    }),
  );
  // A page that loaded after `capture://started` was sent (a reload) picks the capture up.
  const current = await capture_current();
  if (current) void begin(current);
});
onUnmounted(() => {
  window.removeEventListener("mousemove", onMouseMove);
  window.removeEventListener("mouseup", onMouseUp);
  window.removeEventListener("keydown", onKeyDown);
  window.removeEventListener("keyup", onKeyUp);
  window.removeEventListener("resize", onResize);
  window.removeEventListener("focus", onFocus);
  window.removeEventListener("blur", onBlur);
  cancelAnimationFrame(moveFrame);
  stops.forEach((stop) => stop());
});
</script>

<template>
  <div class="overlay" :style="{ cursor: mode === 'pick' ? 'none' : cursor }" @mousedown="onMouseDown" @mouseleave="onMouseLeave" @dblclick="onDoubleClick" @wheel.passive="onWheel">
    <!-- While the page scrolls, the live screen shows through where the frozen frame was. -->
    <div ref="frameHost" class="frame-host" :style="mode === 'scroll' ? { visibility: 'hidden' } : undefined" />

    <template v-if="frame">
      <!-- The dim: bands top, bottom, left and right of the hole, then the corners of a rounded
           hole (`paintDim`). -->
      <div ref="dimEl" v-show="!rulerOn && mode !== 'pick'" class="o-dim" aria-hidden="true">
        <i data-band /><i data-band /><i data-band /><i data-band />
        <i data-corner="tl" /><i data-corner="tr" /><i data-corner="bl" /><i data-corner="br" />
      </div>
      <!-- The drawings over the selection, in the document order of the dim and the edge. Without
           drawings it needs no area, so a drag does not render it again. -->
      <!-- Surface has several roots, which v-show cannot hide; this wrapper hides them while the
           page scrolls and keeps them mounted, drawings and undo included. -->
      <div v-show="mode !== 'scroll'" style="display: contents">
        <Surface
          v-if="hasSel && annotations.source.value"
          :engine="engine"
          :source="annotations.source.value"
          :view="annotationView"
          :area="drawn ? liveArea : null"
          :composed="drawn"
          :chrome="mode === 'sel'"
        />
      </div>
      <div v-if="subjectSlow && sel" class="o-sweep" :style="box(sel)" aria-hidden="true" />

      <div v-if="hovered && !hasSel" class="o-win" :style="{ ...box({ x: hovered.rect.x, y: hovered.rect.y, w: hovered.rect.width, h: hovered.rect.height }), '--o-radius': `${hovered.cornerRadius ?? 10}px` }" />
      <div v-if="chip" ref="chipEl" class="g-glass o-winchip o-float" :style="at(chipAt)">
        <span class="o-app" aria-hidden="true"><GIcon name="window" :size="24" /></span>
        <div>
          <div class="o-winchip-name">{{ chip.name }}</div>
          <div class="o-winchip-meta">
            <span class="o-winchip-size">{{ chip.size }}<span class="g-size-x">×</span>{{ chip.sizeY }}</span>
            <span>·</span>
            <span>{{ t("overlay.clickToCapture") }}</span>
          </div>
        </div>
      </div>

      <div ref="lineH" v-show="showLines" class="o-xh o-moving" data-axis="h" />
      <div ref="lineV" v-show="showLines" class="o-xh o-moving" data-axis="v" />

      <!-- The selection's edge: the iris line outside, then the light hairline inside, each as
           four strips (`paintEdge`). -->
      <div v-if="hasSel" ref="edgeEl" class="o-edge" aria-hidden="true">
        <i /><i /><i /><i />
        <i data-ring="inner" /><i data-ring="inner" /><i data-ring="inner" /><i data-ring="inner" />
      </div>
      <span
        v-for="h in handles"
        :key="h.key"
        class="g-handle"
        :data-handle="h.kind ?? undefined"
        :style="at(h)"
      />
      <!-- The size label: the page writes its numbers and its place (`labelPoint`). It is the size
           menu's button, and its numbers can be typed once the selection is drawn. -->
      <div v-if="sizeShown" ref="sizeEl" class="o-float o-moving" @dblclick.stop>
        <SizeLabel
          ref="sizeLabel"
          :lock="labelLock"
          :warn="fitted"
          :open="menu?.at === 'label'"
          :editable="mode === 'sel'"
          :min="minPixels"
          :beautify="beautifyGlyph"
          @menu="toggleMenu"
          @apply="applyTyped"
        />
      </div>
      <!-- Before a drag, the menu opens beside the crosshair with the label of the choice above it. -->
      <div v-if="menu?.label && !hasSel" class="o-float" :style="at(menu.label)" @dblclick.stop>
        <SizeLabel bare :lock="labelLock" :warn="false" open :editable="false" :min="minPixels" @menu="closeMenu" />
      </div>
      <SizeMenu
        v-if="menu"
        ref="sizeMenu"
        class="o-float"
        :style="{ ...at(menuAt), position: 'absolute' }"
        :choice="choice"
        :saved="savedSizes"
        :limit="frameLimit"
        :current="mode === 'sel' ? liveArea : null"
        :disabled="windowMode && !hasSel"
        @choose="choose"
        @save="saveCurrent"
        @remove="removeSaved"
      />
      <SendList
        v-if="sendList"
        ref="sendListEl"
        class="o-float o-sendlist"
        :style="{ ...at(sendAt), position: 'absolute' }"
        :targets="sendList.targets"
        :last="sendList.last"
        :can-paste="sendList.canPaste"
        edit
        @copy-path="copyPath"
        @send="sendTo"
        @edit="editTargets"
        @permission="openAccessibility"
      />
      <MoreMenu
        v-if="moreOpen"
        ref="moreEl"
        class="o-float o-sendlist"
        :style="{ ...at(moreAt), position: 'absolute' }"
        :items="moreItems"
        @pick="pickMore"
      />
      <!-- Why a selection cannot be pinned live. -->
      <LivePinCard
        v-if="sel && mode === 'sel'"
        ref="liveCard"
        :sel="sel"
        :view="view"
        @frozen="act('pin')"
        @again="startAgain"
      />
      <!-- What the area watch waits for in the selection. -->
      <WatchCard v-if="frame && sel && mode === 'sel'" ref="watchCard" :sel="sel" :view="view" :capture-id="frame.captureId" :display-id="displayId" :windows="frame.windows" @cancel="leaveWatch" @failed="watchFailed" />
      <BeautifyPanel
        v-if="beautifyShown"
        ref="beautifyEl"
        class="o-float o-beautify"
        :style="{ ...at(beautifyAt), position: 'absolute' }"
        variant="glass"
        scope="capture"
        :on="beautify.on.value"
        :current="beautify.style.value"
        :presets="beautify.presets.value"
        :auto-id="beautify.autoId.value"
        :window="beautifyWindow"
        :format="beautify.format.value"
        :png-once="beautify.pngOnce.value"
        :points="beautifyPoints"
        :match="beautifyMatch"
        :missing="beautifyImage.missing.value"
        :background-image="beautifyImage.image.value"
        :space="frame.colorSpace"
        :preview="beautifyPreview"
        @toggle="beautify.toggle"
        @change="changeBeautify"
        @pick="beautify.pick"
        @png="beautifyPng"
        @choose-image="beautify.chooseImage"
        @update="beautify.updatePreset"
        @create="beautify.createPreset"
      />
      <!-- The voice notes that are still spoken or read, and what they say about it. -->
      <VoiceMarks v-if="hasSel && mode !== 'scroll'" :engine="engine" :marks="voice.marks.value" :view="annotationView" :area="liveArea" />
      <div v-if="hasSel && mode === 'sel' && (voice.pill.value || voice.card.value)" ref="voiceBox" class="o-float o-voice" :style="at(voiceAt)" @mousedown.stop @dblclick.stop>
        <VoiceNote ref="voiceEl" :voice="voice" surface="overlay" @permission="askForVoice" />
      </div>
      <!-- What smart redaction found, marked over the selection while its list is open. -->
      <div v-if="sensitiveShown" class="o-textlayer">
        <SensitiveMarks :sensitive="sensitive" :view="annotationView" />
      </div>
      <!-- Mount point of the text recognition layer (src/ocr/TextLayer.vue); its context comes
           from `provide(TEXT_LAYER)` above. -->
      <div v-if="textLayerComponent && hasSel && mode === 'sel'" class="o-textlayer">
        <component :is="textLayerComponent" leaves @settings="close" @leave="leave" />
      </div>
      <!-- The colour picker: the cross and the card that follow the pointer while the mode is "pick". -->
      <ColorCard
        ref="pickerEl"
        :frame="frame"
        :view="view"
        :ratio="ratio"
        :canvas="frameCanvas"
        :pixels="framePixels"
        :display-id="displayId"
        @close="close"
        @back="pickerBack"
        @say="say"
        @failed="say(errorText($event))"
      />
      <!-- The ruler over the frozen frame, new for each capture so no measure outlives one. -->
      <Ruler
        v-if="rulerOn"
        :key="frame.captureId"
        ref="rulerEl"
        :frame="frame"
        :view="view"
        :scale="ratio"
        :source="rulerSource"
        :bar="keyHeld"
        @close="close"
        @failed="say(errorText($event))"
      />
      <!-- The scrolling capture's strip, bar and pops (⌘↓). -->
      <ScrollMode
        v-if="mode === 'scroll' && sel"
        :progress="scroll"
        :sel="sel"
        :view="view"
        :scale="ratio.x"
        :outside="scrollOutside"
        :asking="scrollAsking"
        @auto="toggleAuto"
        @done="finishScroll"
        @cancel="cancelScroll"
        @manual="scrollAsking = false"
        @settings="openAccessibility"
        @cover="coverScroll"
      />
    </template>

    <div ref="loupeEl" v-show="frame && loupeShown" class="g-glass o-loupe o-moving" aria-hidden="true">
      <div class="o-lens">
        <div ref="lensHost" class="lens-host" />
        <span class="o-lens-mid" />
      </div>
      <!-- `updateLoupe` writes the colour and the position. -->
      <div class="o-loupe-meta">
        <span ref="swatchEl" class="o-loupe-swatch" style="background: #000" />
        <span ref="hexEl">#000000</span>
      </div>
      <div ref="xyEl" class="o-loupe-xy">0, 0</div>
    </div>

    <div v-if="frame && !rulerOn && mode !== 'pick'" class="g-hint o-float hint" :class="{ 'o-hint-fade': hintFaded }">
      <span>{{ t("overlay.hintDrag") }}</span>
      <span class="g-divider" role="separator" />
      <template v-if="can('windowCapture')"><kbd class="g-kbd">Space</kbd><span class="g-muted">{{ t("overlay.hintWindow") }}</span></template>
      <kbd class="g-kbd">Esc</kbd><span class="g-muted">{{ t("overlay.hintCancel") }}</span>
    </div>
    <div v-if="notice" class="g-hint o-float hint notice" role="status">{{ notice }}</div>
    <div v-else-if="noModels" class="g-hint o-float hint notice" role="alert">
      <span>{{ t("ocr.modelsMissing") }}</span>
      <button type="button" class="g-button" data-variant="primary" @click="openModels">{{ t("ocr.openSettings") }}</button>
    </div>

    <!-- The bars stay in the page while hidden, so they can be measured before they show. -->
    <div
      ref="toolsEl"
      class="g-bar o-bar o-tools o-live-bar"
      role="toolbar"
      :aria-label="t('overlay.tools')"
      :data-shown="barsShown && mode === 'sel' ? 'true' : 'false'"
      :data-tips="placement?.toolTips ?? 'above'"
      :style="at(placement?.tools ?? { x: -9999, y: -9999 })"
      @mousedown.stop
    >
      <template v-for="(item, i) in tools" :key="item ? item.id : `d${i}`">
        <span v-if="!item" class="g-divider" role="separator" />
        <span v-else class="g-tipwrap">
          <button
            type="button"
            class="g-btn"
            :data-id="item.id"
            :aria-label="t(item.label)"
            :aria-pressed="item.id === 'voice' ? voice.pill.value === 'listening' : item.momentary ? undefined : tool === item.id || (item.id === 'sensitive' && sensitive.open.value)"
            :disabled="(item.id === 'undo' && !undoable) || (item.id === 'redo' && !redoable)"
            @mousedown="item.id === 'voice' && pressVoice($event)"
            @click="setTool(item.id)"
          >
            <GIcon :name="toolIcon(item.id)" />
          </button>
          <span class="g-tip" role="tooltip">{{ t(item.label) }}<kbd class="g-kbd">{{ chord(item.key) }}</kbd></span>
        </span>
      </template>
    </div>

    <div
      v-if="stripTool"
      ref="stripEl"
      class="g-strip o-bar o-strip o-live-bar"
      role="toolbar"
      :aria-label="t('overlay.options')"
      :data-shown="barsShown && mode === 'sel' ? 'true' : 'false'"
      :style="at(placement?.strip ?? { x: -9999, y: -9999 })"
      @mousedown.stop
    >
      <OptionsStrip :engine="engine" :tool="stripTool" segmented :snap-problem="snapProblem" />
    </div>
    <RedactionNotice
      v-if="annotations.noticeShown.value && !engine.prefs.redactionNoticeSeen && noticeAt && barsShown && mode === 'sel'"
      class="o-bar"
      :style="at(noticeAt)"
      @dismiss="engine.dismissRedactionNotice(); annotations.noticeShown.value = false"
    />

    <SensitivePanel
      v-if="sensitiveShown"
      class="o-bar o-float o-sensitive"
      :style="sensitiveAt"
      :sensitive="sensitive"
      @close="toggleSensitive()"
      @apply="applySensitive()"
      @settings="openModels()"
    />

    <!-- It waits hidden while the selection moves, so its place and its fields stay. -->
    <MarkPanel
      v-if="frame && marking.open.value"
      v-show="mode === 'sel' && barsShown"
      ref="markPanel"
      v-model:active="marking.active.value"
      class="o-bar"
      :style="markAt"
      :rows="marking.rows.value"
      :who="marking.who.value"
      :sending="marking.sending.value"
      @write="marking.write"
      @remove="marking.remove"
      @point="engine.hovered.value = $event"
      @cancel="close"
      @send="sendMarks"
    />

    <div
      ref="actionsEl"
      class="g-bar o-bar o-actions o-live-bar"
      role="toolbar"
      aria-orientation="vertical"
      :aria-label="t('overlay.actions')"
      :data-shown="barsShown && mode === 'sel' && !sensitive.open.value && !marking.open.value ? 'true' : 'false'"
      :data-tips="placement?.actionTips ?? 'right'"
      :style="at(placement?.actions ?? { x: -9999, y: -9999 })"
      @mousedown.stop
    >
      <template v-for="(item, i) in actions" :key="item ? item.id : `d${i}`">
        <span v-if="!item" class="g-divider" role="separator" />
        <span v-else class="g-tipwrap">
          <button
            type="button"
            class="g-btn"
            :data-id="item.id"
            :aria-label="t(item.label)"
            :aria-haspopup="item.id === 'more' ? 'menu' : undefined"
            :aria-expanded="item.id === 'send' ? !!sendList : item.id === 'more' ? moreOpen : item.id === 'beautify' ? beautifyShown : undefined"
            :data-state="(item.id === 'send' && sendList) || (item.id === 'more' && moreOpen) || (item.id === 'beautify' && beautifyShown) ? 'pressed' : undefined"
            :data-on="item.id === 'beautify' && beautify.on.value ? '' : undefined"
            @click="barClick(item.id)"
          >
            <ProgressRing v-if="item.id === 'more' && subjectSlow" :progress="null" :label="t('editor.subject.working')" :size="18" />
            <GIcon v-else :name="item.icon" />
          </button>
          <span class="g-tip" role="tooltip" :data-state="allTips ? 'show' : undefined"
            >{{ item.id === "beautify" && beautify.on.value ? t("beautify.turnOff") : t(item.label) }}<kbd v-if="item.key" class="g-kbd">{{ chord(item.key) }}</kbd></span
          >
        </span>
      </template>
    </div>

    <!-- The first-upload question; the overlay's own pointer and keys wait while it asks. -->
    <div v-if="uploadAsk" @mousedown.stop @dblclick.stop>
      <FirstUploadDialog
        :consent="uploadAsk.consent"
        :file="uploadAsk.file"
        @confirmed="uploads.confirmed"
        @cancel="uploads.cancel"
        @stale="uploads.stale"
        @another-host="uploads.anotherHost"
      />
    </div>
  </div>
</template>

<style scoped>
.overlay {
  position: fixed;
  inset: 0;
  overflow: hidden;
}
.frame-host,
.frame-host :deep(canvas) {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  display: block;
}
.lens-host :deep(canvas) {
  display: block;
  width: 136px;
  height: 136px;
  image-rendering: pixelated;
}
.lens-host {
  grid-column: 1 / -1;
  grid-row: 1 / -1;
}
.o-bar {
  cursor: default;
}
.hint {
  left: 50%;
  bottom: 120px;
  transform: translateX(-50%);
}
.notice {
  bottom: 168px;
}
.o-sendlist,
.o-beautify,
.o-voice {
  z-index: 13;
}
/* Beautify is on for this capture: its button's glyph is iris (B11). */
.o-actions .g-btn[data-on] {
  color: var(--surface-iris-text);
}
.o-textlayer {
  position: absolute;
  inset: 0;
  z-index: 8;
  pointer-events: none;
}
/* A light passing over the selection while Vision looks for its subjects. */
.o-sweep {
  position: absolute;
  pointer-events: none;
  background: linear-gradient(118deg, rgba(255, 255, 255, 0) 28%, rgba(255, 255, 255, 0.5) 44%, rgba(255, 255, 255, 0) 60%) no-repeat;
  background-size: 300% 100%;
  animation: o-sweep 1.6s ease-in-out infinite;
}
@keyframes o-sweep {
  from {
    background-position: 100% 0;
  }
  to {
    background-position: 0 0;
  }
}
@media (prefers-reduced-motion: reduce) {
  .o-sweep {
    animation: none;
    background-position: 50% 0;
  }
}
</style>
