<script setup lang="ts">
// A recording's length as a thin bar with a mark at each moment the search found; the chosen
// moment's mark is light with an iris edge.
import { computed } from "vue";

const props = defineProps<{ moments: readonly { startMs: number }[]; durationMs: number; current: number | null; position?: number | null }>();

const at = (ms: number) => `${Math.min(100, Math.max(0, (ms / Math.max(1, props.durationMs)) * 100))}%`;
const chosen = computed(() => (props.current == null ? null : (props.moments[props.current] ?? null)));
</script>

<template>
  <div class="hv-strip" aria-hidden="true">
    <i v-if="position != null" class="hv-strip-played" :style="{ width: at(position) }" />
    <i v-for="(m, i) in moments" :key="i" class="hv-strip-mark" :style="{ left: at(m.startMs) }" />
    <i v-if="chosen" class="hv-strip-mark" data-on :style="{ left: at(chosen.startMs) }" />
  </div>
</template>
