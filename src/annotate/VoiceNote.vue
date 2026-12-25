<script setup lang="ts">
// What a voice note says while it is spoken and read, and the cards for what is missing: the
// speech model or the microphone's permission. The overlay and the editor place it; the state is
// `useVoiceNotes.ts`'s. The placeholders on the image are `VoiceMarks.vue`.
import { computed, ref } from "vue";

import GIcon from "../components/GIcon.vue";
import { language, t, tp } from "../lib/i18n";
import { formatBytes } from "../settings/text";
import type { VoiceNotes } from "./useVoiceNotes";

const props = defineProps<{
  voice: VoiceNotes;
  /** Where the permission's question leaves the capture: the overlay has to close first, and its
   * image then goes to the history or the editor. The editor just asks. */
  surface: "overlay" | "editor";
}>();
const emit = defineEmits<{
  /** The card's Close and ask (overlay) or Ask (editor). */
  permission: [];
}>();

const { card, levels, pill, heldBy } = props.voice;
const quiet = computed(() => pill.value === "preparing" || pill.value === "reading");

const pillText = computed(() => {
  switch (pill.value) {
    case "listening":
      return { title: t("voice.listening"), hint: t(heldBy.value === "pointer" ? "voice.releaseButton" : "voice.releaseKey") };
    case "preparing":
      return { title: t("voice.preparing"), hint: t("voice.preparingHint") };
    case "reading":
      return { title: t("voice.reading"), hint: t("voice.readingHint") };
    case "unclear":
      return { title: t("voice.unclear"), hint: t("voice.unclearHint") };
    default:
      return null;
  }
});
/** A bar's height in px; a quiet wave stays flat with the rhythm of the last one gone. */
const bar = (level: number) => `${Math.round(3 + (quiet.value ? 0 : level) * 19)}px`;

const cardText = computed(() => {
  const c = card.value;
  if (c?.kind === "noModel") {
    const size = formatBytes(c.bytes);
    if (c.offline) return { title: t("voice.model.title"), text: t("voice.model.offline", { size }), later: t("voice.model.close"), go: null };
    if (c.downloading) return { title: t("voice.model.title"), text: t("voice.model.downloading", { size }), later: t("voice.model.close"), go: null };
    return { title: t("voice.model.title"), text: tp("voice.model.text", { size }), later: t("voice.model.later"), go: t("voice.model.download") };
  }
  if (c?.kind === "noPermission") {
    const title = t("voice.permission.title");
    const later = t("voice.permission.cancel");
    if (props.surface === "editor") {
      return { title, text: c.canAsk ? t("voice.permission.request") : tp("voice.permission.given"), later, go: c.canAsk ? t("voice.permission.requestGo") : tp("record.perm.open") };
    }
    const how = c.canAsk ? t("voice.permission.ask") : tp("voice.permission.settings");
    const kept = t(c.keeps ? "voice.permission.kept" : "voice.permission.editor");
    // Japanese and Chinese put no space between sentences.
    const text = [how, kept].join(/^(ja|zh)/.test(language.value) ? "" : " ");
    return { title, text, later, go: t(c.canAsk ? "voice.permission.closeAsk" : "voice.permission.closeSettings") };
  }
  return null;
});

function go(): void {
  if (card.value?.kind === "noModel") props.voice.download();
  else emit("permission");
}

const root = ref<HTMLElement | null>(null);
/** Return answers the open card, unless one of its buttons has the focus and takes the key
 * itself. Returns whether the key was used. */
function enter(e: KeyboardEvent): boolean {
  if (!card.value || e.key !== "Enter" || e.metaKey || e.ctrlKey || e.altKey) return false;
  if (e.target instanceof HTMLButtonElement && root.value?.contains(e.target)) return true;
  e.preventDefault();
  if (e.repeat) return true;
  if (cardText.value?.go) go();
  else props.voice.cancel();
  return true;
}
defineExpose({ enter });
</script>

<template>
  <div v-if="cardText" ref="root" class="g-glass v-card" role="alertdialog" :aria-label="cardText.title" @mousedown.stop @pointerdown.stop @dblclick.stop>
    <div class="v-card-title">{{ cardText.title }}</div>
    <p class="v-card-text">{{ cardText.text }}</p>
    <div class="v-card-acts">
      <button type="button" class="g-button" @click="voice.cancel()">{{ cardText.later }}</button>
      <button v-if="cardText.go" type="button" class="g-button" data-variant="primary" @click="go">{{ cardText.go }}</button>
    </div>
  </div>
  <div v-else-if="pillText" class="g-glass v-pill" role="status" :data-state="pill">
    <span class="v-mic"><GIcon name="microphone" :size="16" /></span>
    <span v-if="pill !== 'unclear'" class="v-wave" :data-quiet="quiet || undefined" aria-hidden="true">
      <i v-for="(level, i) in levels" :key="i" :style="{ height: bar(level) }" />
    </span>
    <span class="v-title">{{ pillText.title }}</span>
    <small class="v-hint">{{ pillText.hint }}</small>
  </div>
</template>

<style scoped>
.v-pill {
  display: flex;
  align-items: center;
  gap: 12px;
  height: 44px;
  padding: 0 16px 0 10px;
  border-radius: 22px;
  white-space: nowrap;
}
.v-mic {
  display: grid;
  place-items: center;
  flex: none;
  width: 28px;
  height: 28px;
  border-radius: 50%;
  background: var(--iris);
  color: var(--text-on-iris);
}
/* Amber, as every warning; white on it reads 5.9:1. */
[data-state="unclear"] .v-mic {
  background: #8a5a00;
}
.v-wave {
  display: flex;
  align-items: center;
  gap: 2px;
  height: 24px;
}
.v-wave > i {
  width: 3px;
  border-radius: 2px;
  background: var(--iris-text);
  transition: height 60ms linear;
}
.v-wave[data-quiet] > i {
  animation: v-quiet 1.2s ease-in-out infinite;
}
.v-wave[data-quiet] > i:nth-child(3n + 2) {
  animation-delay: 0.15s;
}
.v-wave[data-quiet] > i:nth-child(3n) {
  animation-delay: 0.3s;
}
@keyframes v-quiet {
  50% {
    transform: scaleY(2);
    opacity: 0.6;
  }
}
.v-title {
  font: 500 13px/18px var(--font);
  color: var(--text);
}
.v-hint {
  font: 400 12px/18px var(--font);
  color: var(--text-muted);
}
.v-card {
  box-sizing: border-box;
  width: 350px;
  padding: 14px;
  border-radius: var(--radius-card);
}
.v-card-title {
  font: 600 13px/18px var(--font);
  color: var(--text);
}
.v-card-text {
  margin: 4px 0 0;
  font: 400 12px/17px var(--font);
  color: var(--text-muted);
}
.v-card-acts {
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 12px;
}
@media (prefers-reduced-motion: reduce) {
  .v-wave > i {
    transition: none;
    animation: none !important;
  }
}
</style>
