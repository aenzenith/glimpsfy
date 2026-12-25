<script setup lang="ts">
// The area watch that runs, at the top of the panel: what it waits for, where and for how long,
// and Stop. A second line says why nothing can happen yet: the area cannot be seen, or the text
// is on the screen already.
import { computed, onBeforeUnmount, onMounted, ref } from "vue";

import GIcon from "../components/GIcon.vue";
import type { WatchState } from "../lib/api/capture";
import { t } from "../lib/i18n";
import { ranFor, waitsFor } from "../lib/watch";

const props = defineProps<{ state: WatchState }>();
const emit = defineEmits<{ stop: [] }>();

const now = ref(Date.now());
let clock: ReturnType<typeof setInterval> | undefined;
onMounted(() => (clock = setInterval(() => (now.value = Date.now()), 1000)));
onBeforeUnmount(() => clearInterval(clock));

const title = computed(() => waitsFor(props.state));
const sub = computed(() => `${props.state.label} · ${ranFor((now.value - props.state.startedAtMs) / 1000)}`);
const note = computed(() => (props.state.blind ? t("watch.wait.blind") : props.state.textIsThere ? t("watch.wait.there") : null));
</script>

<template>
  <div class="s-watch" role="status">
    <span class="s-watch-ico"><GIcon name="eye" :size="16" /></span>
    <span class="s-watch-text">
      <b :title="title">{{ title }}</b>
      <span>{{ sub }}</span>
    </span>
    <button type="button" class="g-button" :aria-label="t('watch.stopLong')" @click="emit('stop')">{{ t("watch.stop") }}</button>
    <p v-if="note" class="s-watch-note">{{ note }}</p>
  </div>
</template>

<style>
.s-watch { display: flex; flex-wrap: wrap; align-items: center; gap: 0 10px; padding: 6px 4px 4px 6px; }
.s-watch-ico { flex: none; display: grid; place-items: center; width: 30px; height: 30px; border-radius: 9px; background: var(--win-selection-soft); color: var(--win-iris-text); }
.s-watch-text { flex: 1; min-width: 0; display: flex; flex-direction: column; }
.s-watch-text > * { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.s-watch-text > b { display: -webkit-box; white-space: normal; overflow-wrap: anywhere; -webkit-line-clamp: 2; -webkit-box-orient: vertical; font: var(--type-title); color: var(--win-text); }
.s-watch-text > span { font: var(--type-body); font-variant-numeric: tabular-nums; color: var(--win-text-2); }
.s-watch-note { flex: 1 0 100%; margin: 6px 0 0; padding-left: 40px; font: var(--type-body); color: var(--win-text-2); }
</style>
