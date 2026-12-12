<script setup lang="ts">
// The text recognition layer over a capture (overlay ab7) or an image (editor ab9): a veil over
// the image, an outline around every recognised line, the recognised words as real, invisible,
// selectable text placed over the pixels, a chip that copies all of it, a chip under each QR code
// and a chip under each table that copies it as TSV or as a Markdown table (`table.ts`).
// Selecting with the mouse and pressing ⌘C copies exactly the selected text with its
// indentation and table tabs; ⇧⌘C (or the chip) copies everything; ⌘A selects everything; Esc
// is left to the page, which hides the layer.
//
// Props, all optional:
// - `result`: a recognition to show. Without it, the layer reads on its own: it takes the pixels
//   of the surrounding text layer context (`TEXT_LAYER` in src/annotate/textLayer.ts), with every
//   blur and pixelation already flattened in, the moment it becomes visible and whenever its area
//   changes. It reads through the context's `recognition`, which the snapping annotation tools
//   share, so an area they have read is not read twice.
// - `codes`: the QR codes and barcodes of `result`, for their chips.
// - `imageSize`: the size in pixels of the image the boxes refer to; `result.imageSize` by default.
// - `rect`: where that image shows, in CSS pixels of the layer's box; by default the context's
//   area mapped through its view.
// - `visible`: whether the layer shows; the context's `visible`, or true without a context.
// - `displayId`: the display whose toast stack says "Copied"; the last capture's by default.
//
// Its chips stay off the page's own bars, which the page names in the context's `clear`.
//
// It emits `hide` when its hide button is pressed (and sets the context's `visible` to false),
// `settings` when it opened Settings › Text recognition because the PP-OCR models are missing (so
// the overlay can close its capture), and exposes `copySelection()`, `copyAll()` and
// `hasSelection()` to the page.

import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";

import { TEXT_LAYER } from "../annotate/textLayer";
import GIcon from "../components/GIcon.vue";
import { keyLetter } from "../lib/key-letter";
import { ocr_copy, type CodeResult, type OcrResult } from "../lib/api/ocr";
import { app_open_url, window_open_settings } from "../lib/api/windows";
import { language, t } from "../lib/i18n";
import { ariaKeys } from "../lib/keys";
import { freeSpot, type Box } from "./chips";
import EntityMenu from "./EntityMenu.vue";
import { ppOcrWithoutModels } from "./models";
import { tablesOf, toMarkdown, toTsv } from "./table";
import { languageName, lineCount, lineRuns, placer, textOf, wordOffsets, type Rect, type WordRange } from "./text";
import { useEntities } from "./useEntities";
import { useRecognition } from "./useRecognition";

const props = withDefaults(
  defineProps<{
    result?: OcrResult | null;
    codes?: CodeResult[] | null;
    imageSize?: { width: number; height: number } | null;
    rect?: Rect | null;
    visible?: boolean | null;
    displayId?: number | null;
    /** An action that brings another app forward leaves the page: the layer emits `leave` with
     * it and the page closes or hands off its capture before running it. */
    leaves?: boolean;
  }>(),
  { result: null, codes: null, imageSize: null, rect: null, visible: null, displayId: null, leaves: false },
);
const emit = defineEmits<{ hide: []; settings: []; leave: [run: () => Promise<void>] }>();

const context = inject(TEXT_LAYER, null);
// The page's reading, which the annotation tools that snap to words share; one of its own without
// a page around it.
const recognition = context ? context.recognition : useRecognition();

/** The invisible words are drawn in this font, and measured in it to fit their boxes. */
const FONT = '-apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif';
/** Line outlines get this much room around the text: 3 px across and 2 px up and down. */
const PAD = { x: 3, y: 2 };

const shown = computed(() => props.visible ?? context?.visible.value ?? true);
const own = computed(() => props.result === null && context !== null);
const current = computed<OcrResult | null>(() => props.result ?? (own.value ? recognition.result.value : null));
const codes = computed<CodeResult[]>(() => props.codes ?? (own.value ? recognition.codes.value : []));
const status = computed(() => (own.value ? recognition.status.value : current.value ? "done" : "idle"));

const rect = computed<Rect | null>(() => {
  if (props.rect) return props.rect;
  const area = context?.area.value;
  if (!area) return null;
  const { k, ox, oy } = context!.view.value;
  return { x: ox + area.x * k, y: oy + area.y * k, width: area.width * k, height: area.height * k };
});
const size = computed(() => props.imageSize ?? current.value?.imageSize ?? null);
const place = computed(() => (rect.value && size.value ? placer(rect.value, size.value) : null));

/** The image's box at the layer's origin. The parts that lie on the image (the veil, the outlines
 * and the words) are placed on this sheet, and the sheet moves as one layer: a pan places and
 * paints none of them again, only a zoom, which changes the sheet's size, does. */
const sheet = computed<Rect | null>((previous) => {
  const r = rect.value;
  if (!r) return null;
  if (previous && previous.width === r.width && previous.height === r.height) return previous;
  return { x: 0, y: 0, width: r.width, height: r.height };
});
const local = computed(() => (sheet.value && size.value ? placer(sheet.value, size.value) : null));
/** The sheet moves by whole device pixels, so its outlines stay as sharp as painted ones. */
const sheetStyle = computed(() => {
  const r = rect.value;
  const s = sheet.value;
  if (!r || !s) return {};
  const d = window.devicePixelRatio || 1;
  return { width: `${s.width}px`, height: `${s.height}px`, transform: `translate(${Math.round(r.x * d) / d}px, ${Math.round(r.y * d) / d}px)` };
});

// ------------------------------------------------------------------------- reading on its own

let pending = 0;
let wasShown = false;
watch(
  [shown, () => context?.area.value, own],
  ([visible]) => {
    clearTimeout(pending);
    const appeared = visible && !wasShown;
    wasShown = visible;
    // Hidden, the layer leaves the shared reading alone: a snapping tool may be waiting for it.
    if (!own.value || !visible) return;
    const read = () => {
      const pixels = context?.pixels();
      if (!pixels || !context) return;
      void recognition.run({ ...pixels, colorSpace: context.colorSpace.value === "display-p3" ? "display-p3" : "srgb" });
    };
    // The shared result may come from before a blur was drawn: run at once, so it is dropped
    // before the layer renders it (the same pixels keep it). A selection that is still being
    // adjusted settles first.
    if (appeared) read();
    else pending = window.setTimeout(read, 120);
  },
  { immediate: true, deep: true },
);

// -------------------------------------------------------------------------------- geometry

const css = (r: Rect) => ({ left: `${r.x}px`, top: `${r.y}px`, width: `${r.width}px`, height: `${r.height}px` });

/** The words of a line in runs (`lineRuns`, the rule the snapping tools use too); each run gets
 * its own outline. */
const runs = computed(() => {
  const p = local.value;
  if (!p || !current.value) return [];
  return current.value.lines.map((line) => ({ lineBox: p(line.bounds), boxes: line.words.map((word) => p(word.bounds)), groups: lineRuns(line) }));
});

const outlines = computed(() =>
  runs.value.flatMap(({ lineBox, boxes, groups }) => {
    if (!boxes.length) return [{ x: lineBox.x - PAD.x, y: lineBox.y - PAD.y, width: lineBox.width + 2 * PAD.x, height: lineBox.height + 2 * PAD.y }];
    return groups.map((group) => {
      const left = boxes[group[0]].x;
      const right = Math.max(...group.map((i) => boxes[i].x + boxes[i].width));
      return { x: left - PAD.x, y: lineBox.y - PAD.y, width: right - left + 2 * PAD.x, height: lineBox.height + 2 * PAD.y };
    });
  }),
);

let measure: CanvasRenderingContext2D | null = null;
function textWidth(text: string, px: number): number {
  measure ??= document.createElement("canvas").getContext("2d");
  if (!measure) return text.length * px * 0.5;
  measure.font = `${px}px ${FONT}`;
  return measure.measureText(text).width;
}

/** Every word as an absolutely placed span in the image's own pixels, stretched to its box; the text
 * box scales them to the image's size on the screen (`textStyle`), so a zoom changes one transform
 * and measures no word again. A word followed by another of its run also carries the space after
 * it, stretched to reach the next word, so a selection highlights the run without holes. */
const words = computed(() => {
  const result = current.value;
  if (!result) return [];
  return result.lines.flatMap((line, l) => {
    const lineBox = line.bounds;
    const boxes = line.words.map((word) => word.bounds);
    // One font size per line, from the line's height, so the selection highlight is even.
    const px = Math.max(4, lineBox.height * 0.8);
    const nextInRun = new Map<number, number>();
    for (const group of lineRuns(line)) group.slice(0, -1).forEach((i, n) => nextInRun.set(i, group[n + 1]));
    return line.words.map((word, w) => {
      const b = boxes[w];
      const next = nextInRun.get(w);
      const text = next === undefined ? word.text : `${word.text} `;
      const width = next === undefined ? b.width : Math.max(b.width, boxes[next].x - b.x);
      const natural = textWidth(text, px);
      const scale = natural > 0 ? width / natural : 1;
      return {
        key: `${l}:${w}`,
        l,
        w,
        text,
        style: {
          left: `${b.x}px`,
          top: `${lineBox.y}px`,
          height: `${lineBox.height}px`,
          lineHeight: `${lineBox.height}px`,
          fontSize: `${px}px`,
          transform: `scaleX(${Number.isFinite(scale) ? scale : 1})`,
        },
      };
    });
  });
});

/** The text box: the image's size in its own pixels, scaled to the sheet. */
const textStyle = computed(() => {
  const s = sheet.value;
  const n = size.value;
  if (!s || !n || n.width <= 0 || n.height <= 0) return {};
  return { width: `${n.width}px`, height: `${n.height}px`, transform: `scale(${s.width / n.width}, ${s.height / n.height})` };
});

const offsets = computed(() => (current.value ? wordOffsets(current.value) : []));

// ----------------------------------------------------------------------- the user's selection

const root = ref<HTMLElement | null>(null);
const textEl = ref<HTMLElement | null>(null);
const picked = shallowRef<WordRange | null>(null);
const selRects = shallowRef<Rect[]>([]);

function clearSelection(): void {
  picked.value = null;
  selRects.value = [];
}

/** Follows the page's selection: which words it covers, and the highlight and carets to draw. */
function onSelectionChange(): void {
  const host = textEl.value;
  const base = root.value?.getBoundingClientRect();
  const selection = document.getSelection();
  if (!host || !base || !selection || selection.rangeCount === 0 || selection.isCollapsed) return clearSelection();
  const range = selection.getRangeAt(0);
  if (!range.intersectsNode(host)) return clearSelection();
  const spans = [...host.querySelectorAll<HTMLElement>(".ocr-word")].filter((span) => range.intersectsNode(span));
  if (!spans.length) return clearSelection();
  const first = spans[0];
  const last = spans[spans.length - 1];
  const at = (span: HTMLElement): [number, number] => [Number(span.dataset.l), Number(span.dataset.w)];
  const startChar = range.startContainer.parentElement === first ? range.startOffset : 0;
  const endChar = range.endContainer.parentElement === last ? range.endOffset : (last.textContent ?? "").length;
  picked.value = { start: at(first), startChar, end: at(last), endChar };
  selRects.value = [...range.getClientRects()]
    .filter((q) => q.width >= 1 && q.height >= 1 && q.height < base.height)
    .map((q) => ({ x: q.left - base.left, y: q.top - base.top, width: q.width, height: q.height }));
}

const carets = computed(() => {
  const rs = selRects.value;
  if (!rs.length) return null;
  const f = rs[0];
  const l = rs[rs.length - 1];
  return {
    start: { x: f.x - 1, y: f.y, width: 2, height: f.height },
    end: { x: l.x + l.width - 1, y: l.y, width: 2, height: l.height },
  };
});

function selectionText(): string {
  return current.value && picked.value ? textOf(current.value, offsets.value, picked.value) : "";
}

function selectAll(): void {
  const host = textEl.value;
  const selection = document.getSelection();
  if (!host || !selection) return;
  const range = document.createRange();
  range.selectNodeContents(host);
  selection.removeAllRanges();
  selection.addRange(range);
}

// ---------------------------------------------------------------------------------- copying

async function copy(text: string): Promise<void> {
  if (!text.trim()) return;
  try {
    await ocr_copy(text, current.value?.language ?? null, props.displayId);
  } catch (error) {
    console.warn("[glimpsfy] ocr_copy", error);
  }
}

function copySelection(): Promise<void> {
  return copy(selectionText());
}

function copyAll(): Promise<void> {
  return copy(current.value?.text ?? "");
}

function hasSelection(): boolean {
  return selectionText().length > 0;
}

/** The system's own copy (the Edit menu, a context menu) gets the same text as ⌘C. */
function onCopy(e: ClipboardEvent): void {
  const text = selectionText();
  if (!text || !e.clipboardData) return;
  e.preventDefault();
  e.clipboardData.setData("text/plain", text);
}

// ---------------------------------------------------------------------------- text actions

const actions = useEntities({
  result: current,
  shown,
  place,
  area: rect,
  root,
  copy,
  leave: () => (props.leaves ? (run) => emit("leave", run) : null),
});

/** ⌘C, ⇧⌘C and ⌘A belong to the layer while it shows, before the page's own shortcuts see them;
 * the found pieces' keys come first. */
function onKeyDown(e: KeyboardEvent): void {
  if (!shown.value || !current.value) return;
  const take = () => {
    e.preventDefault();
    e.stopImmediatePropagation();
  };
  if (actions.onKey(e)) return take();
  if (e.altKey || !(e.metaKey || e.ctrlKey)) return;
  const key = keyLetter(e);
  if (key === "c" && !e.shiftKey) {
    const text = selectionText();
    if (!text) return;
    take();
    void copy(text);
  } else if (key === "c" && e.shiftKey) {
    if (!current.value.text.trim()) return;
    take();
    void copyAll();
  } else if (key === "a" && !e.shiftKey && current.value.lines.length) {
    take();
    selectAll();
  }
}

function hide(): void {
  if (context) context.visible.value = false;
  emit("hide");
}

onMounted(() => {
  document.addEventListener("selectionchange", onSelectionChange);
  window.addEventListener("keydown", onKeyDown, true);
});
onBeforeUnmount(() => {
  clearTimeout(pending);
  document.removeEventListener("selectionchange", onSelectionChange);
  window.removeEventListener("keydown", onKeyDown, true);
});
watch(current, clearSelection);

defineExpose({ copySelection, copyAll, hasSelection });

// ------------------------------------------------------------------------------- the chips

/** The glass chip sits 16 px above the bottom of the image, centred, and inside the window. */
const chipAt = computed(() => {
  const r = rect.value;
  if (!r) return null;
  const room = root.value?.clientWidth ?? window.innerWidth;
  const center = Math.min(Math.max(r.x + r.width / 2, 180), Math.max(180, room - 180));
  const inside = r.height >= 96;
  return { left: `${center}px`, top: `${inside ? r.y + r.height - 16 - 40 : r.y + r.height + 12}px`, inside };
});

const summary = computed(() => {
  const result = current.value;
  if (!result) return "";
  const n = result.lines.length ? lineCount(result.text) : 0;
  const lines = n === 1 ? t("ocr.chip.lines.one") : t("ocr.chip.lines.many", { n });
  const name = languageName(result.language, language.value);
  return name ? `${lines} · ${name}` : lines;
});

/** The engine is PP-OCR and its models are not downloaded (`not_found`, as on a fresh Linux
 * install): the chip says so and opens Settings › Text recognition instead of the bare failure. */
const noModels = ref(false);
watch(
  () => recognition.problem.value,
  async (problem) => (noModels.value = problem === "unavailable" ? await ppOcrWithoutModels() : false),
);

function openModels(): void {
  void window_open_settings("ocr").catch((error) => console.warn("window_open_settings", error));
  emit("settings");
}

const message = computed(() => {
  if (status.value === "reading") return t("ocr.reading");
  if (status.value === "failed" && noModels.value) return t("ocr.modelsMissing");
  if (status.value === "failed") return recognition.problem.value === "unavailable" ? t("ocr.unavailable") : t("ocr.failed");
  if (status.value === "done" && current.value && !current.value.text.trim()) return t("ocr.empty");
  return null;
});

const codeChips = computed(() => {
  const p = place.value;
  const q = local.value;
  if (!p || !q) return [];
  return codes.value.map((code, i) => {
    const r = p(code.bounds);
    const o = q(code.bounds);
    return {
      key: i,
      code,
      // The outline lies on the sheet; the chip under it stays on the layer, off the bars.
      outline: { x: o.x - 5, y: o.y - 5, width: o.width + 10, height: o.height + 10 },
      at: { left: `${r.x - 5}px`, top: `${r.y + r.height + 12}px` },
      label: code.symbology === "qr" || code.symbology === "microQr" ? t("ocr.code.qr") : t("ocr.code.barcode"),
      shown: code.url ?? code.payload,
    };
  });
});

/** The tables of a finished reading, in reading order: at most three, the ones with the most
 * cells, because the layout also counts rows of buttons and the labels and values of a form as
 * tables. */
const tables = computed(() => {
  const result = current.value;
  if (status.value !== "done" || !result?.text.trim()) return [];
  const all = tablesOf(result);
  const kept = [...all].sort((a, b) => b.cells - a.cells).slice(0, 3);
  return all.filter((table) => kept.includes(table));
});

/** A table's chip sits 12 px under the table and 5 px left of it, as a code's chip does. */
const tableChips = computed(() => {
  const p = place.value;
  if (!p) return [];
  return tables.value.map((table, i) => {
    const r = p(table.bounds);
    return {
      key: i,
      table,
      at: { left: `${r.x - 5}px`, top: `${r.y + r.height + 12}px` },
      size: t("ocr.table.size", { rows: table.rows.length, columns: table.rows[0].length }),
    };
  });
});

/** How far each chip moves so that it stays off the page's bars (`clear` of the context), off
 * the chips placed before it and inside the layer: the summary chip first, then the code chips,
 * then the table chips (`chips.ts`). Under a small selection the overlay's tool bar stands where
 * the summary chip would go, over its Copy all text. A chip's size is known only once it is
 * drawn, so this runs after each render. */
const shifts = ref<{ x: number; y: number }[]>([]);
const summaryEl = ref<HTMLElement | null>(null);
const codeEls = ref<HTMLElement[]>([]);
const tableEls = ref<HTMLElement[]>([]);
const bars = computed(() => context?.clear?.value ?? []);

async function layoutChips(): Promise<void> {
  await nextTick();
  const host = root.value;
  if (!host) return;
  const base = host.getBoundingClientRect();
  const bounds: Box = { left: 8, top: 8, right: host.clientWidth - 8, bottom: host.clientHeight - 8 };
  const taken: Box[] = bars.value.map((b) => ({ left: b.x, top: b.y, right: b.x + b.width, bottom: b.y + b.height }));
  const els = [summaryEl.value, ...codeEls.value, ...tableEls.value];
  const next = els.map((el, i) => {
    if (!el) return { x: 0, y: 0 };
    const r = el.getBoundingClientRect();
    const was = shifts.value[i] ?? { x: 0, y: 0 };
    const left = r.left - base.left - was.x;
    const top = r.top - base.top - was.y;
    const home = { left, top, right: left + r.width, bottom: top + r.height };
    // The summary chip under a small selection moves around it, never over the text it read.
    const area = rect.value;
    const avoid = i === 0 && area && !chipAt.value?.inside ? [...taken, { left: area.x, top: area.y, right: area.x + area.width, bottom: area.y + area.height }] : taken;
    const spot = freeSpot(home, avoid, bounds);
    taken.push(spot);
    return { x: spot.left - home.left, y: spot.top - home.top };
  });
  const moved = (v: { x: number; y: number }, i: number) => Math.abs(v.x - (shifts.value[i]?.x ?? 0)) > 0.5 || Math.abs(v.y - (shifts.value[i]?.y ?? 0)) > 0.5;
  if (next.length !== shifts.value.length || next.some(moved)) shifts.value = next;
}
watch([codeChips, tableChips, chipAt, message, summary, shown, bars], layoutChips, { flush: "post" });

const shifted = (at: { left: string; top: string }, i: number) => ({
  left: `${parseFloat(at.left) + (shifts.value[i]?.x ?? 0)}px`,
  top: `${parseFloat(at.top) + (shifts.value[i]?.y ?? 0)}px`,
});

async function openLink(url: string): Promise<void> {
  try {
    await app_open_url(url);
  } catch (error) {
    console.warn("[glimpsfy] app_open_url", error);
  }
}
</script>

<template>
  <div v-if="shown && rect" ref="root" class="ocr-layer" :data-status="status">
    <div class="ocr-sheet" :style="sheetStyle">
      <div class="ocr-veil" />
      <span v-for="(box, i) in outlines" :key="`o${i}`" class="ocr-line" :style="css(box)" />
      <span v-for="chip in codeChips" :key="`q${chip.key}`" class="ocr-line" data-kind="code" :style="css(chip.outline)" />
      <div
        ref="textEl"
        class="ocr-text"
        role="document"
        :aria-label="t('ocr.layer')"
        :style="textStyle"
        :data-hover="actions.hovering.value || undefined"
        @pointerdown.stop="actions.press"
        @pointerup="actions.release"
        @pointermove="actions.move"
        @mousedown.stop
        @click.stop
        @dblclick.stop
        @copy="onCopy"
      >
        <span v-for="word in words" :key="word.key" class="ocr-word" :data-l="word.l" :data-w="word.w" :style="word.style">{{ word.text }}</span>
      </div>
    </div>
    <span v-for="(box, i) in selRects" :key="`s${i}`" class="ocr-sel" :style="css(box)" />
    <template v-if="carets">
      <span class="ocr-caret" data-end="start" :style="css(carets.start)" />
      <span class="ocr-caret" data-end="end" :style="css(carets.end)" />
    </template>
    <span v-for="(box, i) in actions.tints.value" :key="`h${i}`" class="ocr-hi" :style="css(box)" />
    <span v-for="(box, i) in actions.underlines.value" :key="`u${i}`" class="ocr-u" :style="css(box)" />

    <div v-if="chipAt && (message || (current && current.text.trim()))" ref="summaryEl" class="g-chip ocr-chip" :style="shifted(chipAt, 0)" @pointerdown.stop @mousedown.stop>
      <GIcon name="ocr" :size="16" />
      <span class="g-chip-text" role="status">
        <small>{{ t("ocr.chip.title") }}</small>{{ message ?? summary }}
      </span>
      <button
        v-if="!message && current"
        type="button"
        class="g-button"
        data-variant="primary"
        :aria-keyshortcuts="ariaKeys('Shift+Meta+C')"
        @click="copyAll"
      >
        <GIcon name="copy" :size="16" />{{ t("ocr.copyAll") }}
      </button>
      <button v-else-if="status === 'failed' && noModels" type="button" class="g-button" data-variant="primary" @click="openModels">
        <GIcon name="settings" :size="16" />{{ t("ocr.openSettings") }}
      </button>
      <button type="button" class="g-btn" :aria-label="t('ocr.hide')" :title="t('ocr.hide')" aria-keyshortcuts="Escape" @click="hide">
        <GIcon name="close" :size="16" />
      </button>
    </div>

    <div
      v-for="(chip, i) in codeChips"
      :key="`c${chip.key}`"
      ref="codeEls"
      class="g-chip ocr-code"
      :style="shifted(chip.at, i + 1)"
      @pointerdown.stop
      @mousedown.stop
    >
      <GIcon name="qr" :size="16" />
      <span class="g-chip-text"><small>{{ chip.label }}</small>{{ chip.shown }}</span>
      <button v-if="chip.code.url" type="button" class="g-button" data-variant="primary" @click="openLink(chip.code.url)">
        <GIcon name="external-link" :size="16" />{{ t("ocr.code.open") }}
      </button>
      <button type="button" class="g-button" @click="copy(chip.code.payload)">
        <GIcon name="copy" :size="16" />{{ t("ocr.code.copy") }}
      </button>
    </div>

    <div
      v-for="(chip, i) in tableChips"
      :key="`t${chip.key}`"
      ref="tableEls"
      class="g-chip ocr-table"
      :style="shifted(chip.at, 1 + codeChips.length + i)"
      @pointerdown.stop
      @mousedown.stop
    >
      <GIcon name="grid" :size="16" />
      <span class="g-chip-text"><small>{{ t("ocr.table.title") }}</small>{{ chip.size }}</span>
      <button type="button" class="g-button" data-variant="primary" @click="copy(toTsv(chip.table))">
        <GIcon name="copy" :size="16" />{{ t("ocr.table.tsv") }}
      </button>
      <button type="button" class="g-button" @click="copy(toMarkdown(chip.table))">{{ t("ocr.table.markdown") }}</button>
    </div>

    <EntityMenu
      v-if="actions.menu.value"
      v-bind="actions.menu.value"
      @run="actions.run"
      @hover="(row) => (actions.active.value = row)"
    />
  </div>
</template>

<style scoped>
.ocr-layer {
  position: absolute;
  inset: 0;
  pointer-events: none;
}
/* A pan moves this layer on the GPU; nothing on it is laid out or painted again. */
.ocr-sheet {
  position: absolute;
  left: 0;
  top: 0;
  will-change: transform;
}
.ocr-veil {
  position: absolute;
  inset: 0;
  background: var(--ocr-veil);
}
.ocr-line {
  position: absolute;
  border-radius: var(--radius-key);
  box-shadow:
    0 0 0 1.25px var(--ocr-line),
    0 0 0 3px var(--selection-inner);
}
.ocr-line[data-kind="code"] {
  border-radius: var(--radius-thumb);
}
.ocr-sel {
  position: absolute;
  border-radius: 2px;
  background: var(--iris-soft);
  mix-blend-mode: multiply;
}
.ocr-caret {
  position: absolute;
  z-index: 2;
  border-radius: 1px;
  background: var(--iris);
}
.ocr-caret::before {
  content: "";
  position: absolute;
  left: -3px;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--iris);
  box-shadow: 0 0 0 1.5px var(--handle);
}
.ocr-caret[data-end="start"]::before {
  top: -7px;
}
.ocr-caret[data-end="end"]::before {
  bottom: -7px;
}
/* The words are never seen (.ocr-sel draws the highlight). At opacity 0 WebKit does not paint
 * them, which every frame of a zoom would otherwise do, while hit testing and selection still
 * work. */
.ocr-text {
  position: absolute;
  left: 0;
  top: 0;
  z-index: 1;
  transform-origin: 0 0;
  opacity: 0;
  pointer-events: auto;
  cursor: text;
  -webkit-user-select: text;
  user-select: text;
}
.ocr-text[data-hover] {
  cursor: pointer;
}
/* A found piece: a 2 px iris line under it, and a tint while the keyboard or its menu is on it. */
.ocr-u {
  position: absolute;
  z-index: 2;
  border-radius: 1px;
  background: var(--iris);
  box-shadow: 0 0 0 1px var(--selection-inner);
}
.ocr-hi {
  position: absolute;
  z-index: 2;
  border-radius: 3px;
  background: var(--iris-soft);
  box-shadow: 0 0 0 1.25px var(--ocr-line);
}
/* The words stay invisible over the pixels; the highlight is drawn by .ocr-sel instead. */
.ocr-word {
  position: absolute;
  white-space: pre;
  color: transparent;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif;
  transform-origin: 0 0;
}
.ocr-word::selection {
  background: transparent;
  color: transparent;
}
.ocr-chip {
  position: absolute;
  z-index: 3;
  transform: translateX(-50%);
  pointer-events: auto;
}
.ocr-code,
.ocr-table {
  position: absolute;
  z-index: 3;
  pointer-events: auto;
}
.ocr-layer[data-status="reading"] .ocr-veil {
  animation: ocr-breathe 1.6s var(--ease-out, ease-out) infinite alternate;
}
@keyframes ocr-breathe {
  from {
    opacity: 1;
  }
  to {
    opacity: 0.55;
  }
}
@media (prefers-reduced-motion: reduce) {
  .ocr-layer[data-status="reading"] .ocr-veil {
    animation: none;
  }
}
</style>
