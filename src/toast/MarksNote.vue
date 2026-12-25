<script setup lang="ts">
// What became of the marks drawn for an agent (`agentMarks`): `sent`, the row of an ordinary
// success; `kept`, when the agent stopped waiting and may still collect them; `ready` and `alone`,
// after a marking the user started with or without a connected agent; and `locked`, when the
// screen lock ended the selection. A card about waiting marks leaves by itself once nothing waits
// any more, because an agent collected them or their 10 minutes are over.
import { computed, onMounted, onUnmounted, ref } from "vue";

import GIcon from "../components/GIcon.vue";
import TipWrap from "../components/TipWrap.vue";
import { agentName } from "../lib/agents";
import { onAgentsChanged } from "../lib/api/agents";
import { marks_copy } from "../lib/api/marks";
import { window_open, window_open_settings, type Toast } from "../lib/api/windows";
import { t } from "../lib/i18n";
import { fitIn } from "./agent";

const props = defineProps<{ toast: Toast }>();
const emit = defineEmits<{ dismiss: [] }>();

const news = computed(() => props.toast.agent?.marks ?? "sent");
const name = computed(() => agentName(props.toast.agent?.agent));
const picture = computed(() => fitIn(props.toast.width, props.toast.height, 76, 52));
const waits = computed(() => news.value === "kept" || news.value === "ready" || news.value === "alone");

const sentBody = computed(() => {
  const n = props.toast.agent?.count ?? 1;
  return n === 1 ? t("toast.marks.sentBody.one") : t("toast.marks.sentBody.other", { n });
});
const title = computed(() => {
  switch (news.value) {
    case "kept":
      return t("toast.marks.kept");
    case "ready":
      return t("toast.marks.ready");
    case "alone":
      return t("toast.marks.alone");
    case "lockedOwn":
      return t("toast.marks.lockedOwn");
    default:
      return t("toast.marks.locked");
  }
});
const body = computed(() => {
  switch (news.value) {
    case "kept":
      return t("toast.marks.keptBody", { agent: name.value });
    case "ready":
      return t("toast.marks.readyBody");
    case "alone":
      return t("toast.marks.aloneBody");
    case "lockedOwn":
      return t("toast.marks.lockedOwnBody");
    default:
      return t("toast.marks.lockedBody");
  }
});

// ------------------------------------------------------------------------------------ copying

const copied = ref<"no" | "yes" | "failed">("no");
let copiedTimer = 0;
async function copy(): Promise<void> {
  try {
    await marks_copy();
    copied.value = "yes";
  } catch (error) {
    console.warn("marks_copy", error);
    copied.value = "failed";
  }
  clearTimeout(copiedTimer);
  copiedTimer = window.setTimeout(() => (copied.value = "no"), 2000);
}
const copyIcon = computed(() => (copied.value === "yes" ? "check" : copied.value === "failed" ? "bang" : "copy"));
/** The copy button's words: what it does, or what the last press came to. */
const copyLabel = (idle: "toast.marks.copyText" | "toast.marks.copy") =>
  copied.value === "yes" ? t("toast.marks.copied") : copied.value === "failed" ? t("toast.marks.copyFailed") : t(idle);

function openHistory(): void {
  emit("dismiss");
  window_open("history").catch((error) => console.warn("window_open", error));
}

function openSettings(): void {
  emit("dismiss");
  window_open_settings("agents").catch((error) => console.warn("window_open_settings", error));
}

let stop: (() => void) | null = null;
let left = false;
onMounted(async () => {
  if (!waits.value) return;
  const off = await onAgentsChanged((state) => {
    if (!state.marks) emit("dismiss");
  });
  if (left) off();
  else stop = off;
});
onUnmounted(() => {
  left = true;
  stop?.();
  clearTimeout(copiedTimer);
});
</script>

<template>
  <div v-if="news === 'sent'" class="g-toast" role="status">
    <div class="g-toast-thumb">
      <img v-if="toast.thumbnail" :src="toast.thumbnail" alt="" draggable="false" />
      <span v-else class="mn-icon"><GIcon name="step" :size="18" /></span>
      <span class="g-status" data-status="ok"><GIcon name="check" :size="12" /></span>
    </div>
    <div class="g-toast-text">
      <div class="g-toast-title" :title="t('toast.agent.sent', { agent: name })">{{ t("toast.agent.sent", { agent: name }) }}</div>
      <div class="g-toast-body">{{ sentBody }}</div>
    </div>
    <div class="g-toast-actions">
      <TipWrap :tip="t('toast.marks.history')" side="left">
        <button type="button" class="g-btn" data-size="small" :aria-label="t('toast.marks.history')" @click="openHistory">
          <GIcon name="history" :size="16" />
        </button>
      </TipWrap>
      <TipWrap :tip="t('toast.dismiss')" side="left">
        <button type="button" class="g-btn" data-size="small" :aria-label="t('toast.dismiss')" @click="emit('dismiss')">
          <GIcon name="close" :size="16" />
        </button>
      </TipWrap>
    </div>
  </div>

  <div v-else class="g-toast mn-card" role="status">
    <div class="mn-top" :data-kept="news === 'kept' || undefined">
      <span v-if="news === 'kept'" class="ag-thumb">
        <span v-if="toast.thumbnail" class="ag-pic" :data-whole="picture ? undefined : ''" :style="picture ?? undefined">
          <img :src="toast.thumbnail" alt="" draggable="false" />
        </span>
        <span v-else class="ag-pic" data-ph><GIcon name="timer" :size="20" /></span>
        <span class="g-status" data-status="ok"><GIcon name="check" :size="12" /></span>
      </span>
      <div class="mn-text">
        <div class="mn-title">{{ title }}</div>
        <div class="mn-body">{{ body }}</div>
      </div>
      <div v-if="news === 'kept'" class="mn-icons">
        <TipWrap :tip="copyLabel('toast.marks.copyText')" side="left">
          <button type="button" class="g-btn" data-size="small" :aria-label="copyLabel('toast.marks.copyText')" @click="copy">
            <GIcon :name="copyIcon" :size="16" />
          </button>
        </TipWrap>
        <TipWrap :tip="t('toast.dismiss')" side="left">
          <button type="button" class="g-btn" data-size="small" :aria-label="t('toast.dismiss')" @click="emit('dismiss')">
            <GIcon name="close" :size="16" />
          </button>
        </TipWrap>
      </div>
    </div>
    <div v-if="news !== 'kept'" class="mn-acts">
      <template v-if="news === 'ready'">
        <button type="button" class="g-button" @click="copy"><span>{{ copyLabel("toast.marks.copyText") }}</span></button>
        <button type="button" class="g-button" data-variant="primary" @click="emit('dismiss')"><span>{{ t("toast.marks.ok") }}</span></button>
      </template>
      <template v-else-if="news === 'alone'">
        <button type="button" class="g-button" @click="openSettings"><span>{{ t("toast.marks.settings") }}</span></button>
        <button type="button" class="g-button" data-variant="primary" @click="copy"><span>{{ copyLabel("toast.marks.copy") }}</span></button>
      </template>
      <button v-else type="button" class="g-button" data-variant="primary" @click="emit('dismiss')"><span>{{ t("toast.marks.ok") }}</span></button>
    </div>
    <!-- Its two buttons leave no room for closing the card without an answer. -->
    <TipWrap v-if="news === 'alone'" class="mn-close" :tip="t('toast.dismiss')" side="left">
      <button type="button" class="g-btn" data-size="small" :aria-label="t('toast.dismiss')" @click="emit('dismiss')">
        <GIcon name="close" :size="16" />
      </button>
    </TipWrap>
  </div>
</template>

<style scoped>
.mn-icon {
  display: grid;
  place-items: center;
  background: var(--glass-solid);
  color: var(--iris-text);
}
.g-toast.mn-card {
  position: relative;
  display: block;
  width: 340px;
  max-width: none;
  padding: 10px;
}
.mn-top {
  padding: 2px 4px 0;
}
.mn-top[data-kept] {
  display: grid;
  grid-template-columns: 76px minmax(0, 1fr) auto;
  column-gap: 12px;
  align-items: start;
  padding: 0;
}
.mn-text {
  min-width: 0;
}
.mn-title {
  font: var(--type-title);
}
.mn-card:has(.mn-close) .mn-title {
  padding-right: 28px;
}
.mn-body {
  margin-top: 2px;
  font: var(--type-body);
  color: var(--text-muted);
  overflow-wrap: anywhere;
}
.mn-icons {
  display: flex;
}
.mn-icons .g-btn,
.mn-close .g-btn {
  color: var(--text-muted);
}
.mn-acts {
  display: flex;
  gap: 6px;
  margin-top: 10px;
}
.mn-acts > .g-button {
  flex: 1 1 auto;
  min-width: 0;
}
.mn-acts > .g-button > span {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.mn-close {
  position: absolute;
  top: 6px;
  right: 6px;
}
</style>
