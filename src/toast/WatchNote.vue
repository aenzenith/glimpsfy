<script setup lang="ts">
// The area watch's toasts: it happened, with the ways to the window, to the picture and to the
// editor; the area cannot be looked at for now; the screen was locked; and the watch ended
// without it. Each stays until it is closed or what it tells is over (App.vue).
import { computed, ref } from "vue";

import GIcon from "../components/GIcon.vue";
import TipWrap from "../components/TipWrap.vue";
import { capture_watch_again, capture_watch_copy, capture_watch_done, capture_watch_source, type WatchNotice } from "../lib/api/capture";
import { history_open_in_editor } from "../lib/api/history";
import { permissions_open_settings } from "../lib/api/permissions";
import { t, tp, type Key } from "../lib/i18n";
import { can } from "../lib/platform";
import { ranFor } from "../lib/watch";

const props = defineProps<{ notice: WatchNotice }>();
const emit = defineEmits<{ dismiss: [] }>();

const n = computed(() => props.notice);
const met = computed(() => n.value.what === "met");
const warns = computed(() => n.value.what === "paused" || n.value.what === "ended");
const icon = computed(() => (n.value.what === "unlocked" ? "lock" : n.value.end === "timeUp" ? "timer" : "eye"));

const MET: Record<WatchNotice["condition"], Key> = { text: "watch.met.text", change: "watch.met.change", still: "watch.met.still" };
const MISSED: Record<WatchNotice["condition"], Key> = { text: "watch.ended.noText", change: "watch.ended.noChange", still: "watch.ended.noStill" };

const title = computed(() => {
  switch (n.value.what) {
    case "met":
      return t(MET[n.value.condition], { text: n.value.text });
    case "paused":
      return t("watch.paused.title");
    case "unlocked":
      return t("watch.unlocked.title");
    case "ended":
      return t(n.value.end === "timeUp" ? "watch.ended.timeUp" : n.value.end === "restless" ? "watch.ended.restless" : "watch.ended.title");
  }
});

const body = computed(() => {
  const { what, blind, end, label, seconds, text, condition } = n.value;
  if (what === "met") return t("watch.met.after", { label, time: ranFor(seconds) });
  if (what === "unlocked") {
    const minutes = Math.max(1, Math.round(seconds / 60));
    return minutes === 1 ? t("watch.unlocked.one") : t("watch.unlocked.many", { n: minutes });
  }
  if (what === "paused") return t(blind && blind !== "locked" ? `watch.paused.${blind}` : "watch.paused.noPicture", { label });
  if (end === "closed") return t("watch.ended.closed", { label });
  if (end === "restless") return t("watch.ended.restlessText");
  if (end === "permission") return t("watch.ended.permission");
  if (end === "reading") return t("watch.ended.reading");
  return t(MISSED[condition], { text });
});

const copied = ref(false);
/** The window was closed since. */
const gone = ref(false);
let copiedTimer = 0;

async function copy(): Promise<void> {
  try {
    await capture_watch_copy();
    copied.value = true;
    clearTimeout(copiedTimer);
    copiedTimer = window.setTimeout(() => (copied.value = false), 1600);
  } catch (error) {
    console.warn("capture_watch_copy", error);
  }
}

async function goToSource(): Promise<void> {
  try {
    if (!(await capture_watch_source())) gone.value = true;
  } catch (error) {
    gone.value = true;
    console.warn("capture_watch_source", error);
  }
}

function openEntry(): void {
  const id = n.value.entryId;
  if (id) history_open_in_editor(id).catch((error) => console.warn("history_open_in_editor", error));
}

function close(): void {
  emit("dismiss");
  // The picture for Copy is let go with the notice that offered it.
  if (met.value || n.value.what === "ended") capture_watch_done().catch((error) => console.warn("capture_watch_done", error));
}

function again(): void {
  emit("dismiss");
  capture_watch_again().catch((error) => console.warn("capture_watch_again", error));
}

function openSettings(): void {
  permissions_open_settings("screenRecording").catch((error) => console.warn("permissions_open_settings", error));
}
</script>

<template>
  <div class="g-toast wn-toast" :role="warns ? 'alert' : 'status'" :data-tall="met ? undefined : ''">
    <div class="g-toast-thumb">
      <button v-if="notice.entryId" type="button" class="wn-icon" :aria-label="t('history.action.open')" :title="t('history.action.open')" @click="openEntry">
        <GIcon :name="icon" :size="18" />
      </button>
      <span v-else class="wn-icon"><GIcon :name="icon" :size="18" /></span>
      <span class="g-status" :data-status="warns ? 'warn' : 'ok'"><GIcon :name="warns ? 'bang' : 'check'" :size="12" /></span>
    </div>
    <div class="g-toast-text">
      <div class="g-toast-title" :title="title">{{ title }}</div>
      <div class="g-toast-body" data-kind="wrap">{{ body }}</div>
    </div>
    <div class="g-toast-actions">
      <!-- The tips open to the left: the window leaves no room above or below the stack. -->
      <TipWrap v-if="met && notice.inWindow && !gone" :tip="t('live.source', { app: notice.label })" side="left">
        <button type="button" class="g-btn" data-size="small" :aria-label="t('live.source', { app: notice.label })" @click="goToSource"><GIcon name="external-link" :size="16" /></button>
      </TipWrap>
      <TipWrap v-if="notice.captured" :tip="t(copied ? 'watch.copied' : 'watch.copy')" side="left">
        <button type="button" class="g-btn" data-size="small" :aria-label="t('watch.copy')" @click="copy"><GIcon :name="copied ? 'check' : 'copy'" :size="16" /></button>
      </TipWrap>
      <TipWrap v-if="notice.end === 'timeUp'" :tip="t('watch.again')" side="left">
        <button type="button" class="g-btn" data-size="small" :aria-label="t('watch.again')" @click="again"><GIcon name="retry" :size="16" /></button>
      </TipWrap>
      <TipWrap :tip="t('toast.dismiss')" side="left">
        <button type="button" class="g-btn" data-size="small" :aria-label="t('toast.dismiss')" @click="close"><GIcon name="close" :size="16" /></button>
      </TipWrap>
    </div>
    <div v-if="notice.end === 'permission' && can('systemSettingsPanes')" class="g-toast-foot">
      <button type="button" class="g-button" data-variant="primary" @click="openSettings">{{ tp("toast.openSettings") }}</button>
    </div>
  </div>
</template>

<style scoped>
/* As wide as the agents' card, and never cut: the text waited for and the window's app are the
   user's own words. */
.g-toast.wn-toast {
  width: 340px;
  max-width: none;
}
.wn-toast .g-toast-title {
  display: -webkit-box;
  overflow: hidden;
  white-space: normal;
  overflow-wrap: anywhere;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
}
.wn-icon {
  display: grid;
  place-items: center;
  width: 100%;
  height: 100%;
  border: 0;
  padding: 0;
  background: var(--glass-solid);
  color: var(--iris-text);
}
button.wn-icon {
  cursor: pointer;
}
</style>
