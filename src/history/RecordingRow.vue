<script setup lang="ts">
// A recording among the results of a search: its picture and length on the left, and on the right
// the sentences and on-screen lines that hold the searched words. A click on a sentence chooses that moment, which
// the inspector then shows; a double click opens the recording at it.
import { computed, inject, onBeforeUnmount, onMounted, onUpdated, ref } from "vue";

import GIcon from "../components/GIcon.vue";
import { entryName, thumbUrl, type HistoryItem } from "../lib/api/history";
import { t } from "../lib/i18n";
import { commandHeld } from "../lib/keys";
import { HISTORY, type HistoryContext } from "./context";
import Marked from "./Marked.vue";
import { firstMoments, formatBytes, formatDuration, formatWhen } from "./model";
import MomentStrip from "./MomentStrip.vue";
import { uploadLine, useDragOut } from "./rows";
import Shot from "./Shot.vue";

const props = defineProps<{ item: HistoryItem; box: { w: number; h: number }; narrow: boolean; index: number; count: number }>();
const emit = defineEmits<{ height: [px: number] }>();
const ctx = inject(HISTORY) as HistoryContext;

const entry = computed(() => props.item.entry);
const id = computed(() => entry.value.id);
const match = computed(() => props.item.textMatch);
const moments = computed(() => match.value?.moments ?? []);
const selected = computed(() => ctx.selection.value.ids.includes(id.value));
/** The chosen moment, while this recording alone is selected. */
const current = computed(() => (selected.value && ctx.selection.value.ids.length === 1 ? ctx.moment.value : null));
const open = computed(() => ctx.openMoments.value.has(id.value));
const shown = computed(() => (open.value ? moments.value.map((_, i) => i) : firstMoments(moments.value)));
const hidden = computed(() => (match.value?.momentCount ?? 0) - shown.value.length);
/** The words around a line that stood on the screen. */
const onScreen = computed(() => t("history.moment.onScreen").split("{text}"));
const upload = computed(() => ctx.uploads.value.get(id.value) ?? null);
const words = computed(() => ({ today: t("history.today"), yesterday: t("history.yesterday") }));
const sub = computed(() =>
  [formatWhen(entry.value.createdAtMs, ctx.now.value, ctx.lang.value, words.value), formatDuration(entry.value.durationMs), formatBytes(entry.value.fileBytes, ctx.lang.value)]
    .filter(Boolean)
    .join(" · "),
);

// The sentences wrap, so the row's height is known only once it is drawn.
const root = ref<HTMLElement | null>(null);
let observer: ResizeObserver | null = null;
onMounted(() => {
  observer = new ResizeObserver(tell);
  if (root.value) observer.observe(root.value);
});
// The observer speaks after the next frame; a row that just opened is scrolled in before that.
onUpdated(tell);
function tell(): void {
  if (root.value) emit("height", root.value.offsetHeight);
}
onBeforeUnmount(() => observer?.disconnect());

const down = useDragOut(ctx, () => entry.value);
function click(event: MouseEvent): void {
  if ((event.target as HTMLElement).closest("button")) return;
  ctx.act.pick(id.value, event.shiftKey ? "range" : commandHeld(event) ? "toggle" : "one");
}
function choose(event: MouseEvent, i: number): void {
  if (event.shiftKey || commandHeld(event)) ctx.act.pick(id.value, event.shiftKey ? "range" : "toggle");
  else ctx.act.pickMoment(id.value, i);
}
function more(event: MouseEvent): void {
  const r = (event.currentTarget as HTMLElement).getBoundingClientRect();
  ctx.act.menu(id.value, { x: r.left, y: r.bottom + 4 });
}
</script>

<template>
  <div
    ref="root"
    class="g-card hv-rec"
    role="option"
    :data-narrow="narrow ? '' : undefined"
    :aria-selected="selected"
    :aria-posinset="index + 1"
    :aria-setsize="count"
    :tabindex="ctx.focusId.value === id ? 0 : -1"
    :data-id="id"
    @mousedown="down"
    @click="click"
    @dblclick="ctx.act.open(id)"
    @contextmenu.prevent="ctx.act.menu(id, { x: $event.clientX, y: $event.clientY })"
  >
    <div class="hv-rec-side" :style="{ width: `${box.w}px` }">
      <div class="g-card-media" :style="{ aspectRatio: 'auto', height: `${box.h}px` }">
        <Shot :src="thumbUrl(entry)" :size="entry.size" mode="cover" :box="box" :scale="entry.scale">
          <template #missing>
            <div class="hv-placeholder"><GIcon name="film" :size="24" /></div>
          </template>
        </Shot>
        <div class="g-card-actions g-glass">
          <button type="button" class="g-btn" data-size="small" :aria-label="t('history.action.more')" :data-tip="t('history.action.more')" @click="more">
            <GIcon name="more" :size="16" />
          </button>
        </div>
      </div>
      <MomentStrip v-if="moments.length && entry.durationMs" :moments="moments" :duration-ms="entry.durationMs" :current="current" />
    </div>
    <div class="hv-rec-text">
      <div class="hv-rec-head">
        <div class="hv-rec-name"><Marked :text="entryName(entry)" :query="ctx.query.value" /></div>
        <div class="hv-rec-sub">
          <span v-if="upload" :class="{ 'hv-warn': upload.state === 'failed' }">{{ uploadLine(upload, ctx.lang.value) }}</span><template v-else>{{ sub }}</template>
        </div>
      </div>
      <div v-if="moments.length" class="hv-moments" role="group" :aria-label="t('history.moment.list')">
        <button
          v-for="i in shown"
          :key="i"
          type="button"
          class="hv-moment"
          :aria-pressed="current === i"
          :data-moment="i"
          @click="choose($event, i)"
          @dblclick.stop="ctx.act.openMoment(id, i)"
          @keydown.enter.exact.prevent.stop="ctx.act.openMoment(id, i)"
        >
          <span class="hv-moment-time">{{ formatDuration(moments[i].startMs) }}</span>
          <GIcon :name="moments[i].kind === 'screen' ? 'image' : 'speaker'" :size="14" />
          <span v-if="moments[i].kind === 'screen'" class="hv-moment-text"
            >{{ onScreen[0] }}<Marked :text="moments[i].text" :ranges="moments[i].highlights" />{{ onScreen[1] }}</span
          >
          <span v-else class="hv-moment-text"><Marked :text="moments[i].text" :ranges="moments[i].highlights" /></span>
        </button>
        <button v-if="!open && hidden > 0" type="button" class="g-button hv-moments-more" data-variant="plain" @click="ctx.act.showMoments(id)">
          {{ hidden === 1 ? t("history.moment.more.one") : t("history.moment.more.other", { n: hidden }) }}
        </button>
        <p v-else-if="hidden > 0" class="g-help hv-moments-more">{{ t("history.moment.capped", { n: moments.length }) }}</p>
      </div>
      <div v-else-if="match && !match.inName" class="hv-rec-snip"><Marked :text="match.snippet" :ranges="match.highlights" /></div>
    </div>
  </div>
</template>
