<script setup lang="ts">
// The menu behind More at the end of the action bar (DESIGN.md "Annotation bars"): the actions used
// less often, each with its icon, its name and its key (`MORE` in `tools.ts`). Like the send list
// it never takes the keyboard: the page hands it its keys (`key`) while it is open, and Esc stays
// the page's, which closes only the menu.
import { computed, ref } from "vue";

import GIcon from "../components/GIcon.vue";
import { t } from "../lib/i18n";
import { chord } from "../lib/keys";
import type { Action, ActionId } from "./tools";

const props = defineProps<{
  /** The rows this platform and this capture offer; `null` is a separator. */
  items: (Action | null)[];
}>();

const emit = defineEmits<{ pick: [id: ActionId] }>();

const rows = computed(() => props.items.filter((item): item is Action => item !== null));
/** The row the keyboard or the pointer is on. */
const hot = ref<ActionId | undefined>(rows.value[0]?.id);

/** A key of the page while the menu is open: ↑ and ↓ go through the rows and Return takes one.
 * Returns whether the key was the menu's. */
function key(e: KeyboardEvent): boolean {
  if (e.metaKey || e.ctrlKey || e.altKey) return false;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    const n = rows.value.length;
    const at = rows.value.findIndex((row) => row.id === hot.value);
    hot.value = rows.value[(at + (e.key === "ArrowDown" ? 1 : n - 1)) % n]?.id;
    return true;
  }
  if (e.key === "Enter") {
    if (hot.value) emit("pick", hot.value);
    return true;
  }
  return false;
}

defineExpose({ key });
</script>

<template>
  <div class="g-pop" role="menu" :aria-label="t('action.more')" style="--pop-w: 264px" @mousedown.stop @dblclick.stop>
    <template v-for="(item, i) in items" :key="item ? item.id : `d${i}`">
      <hr v-if="!item" class="g-pop-sep" />
      <button
        v-else
        type="button"
        class="g-pop-item o-more-row"
        role="menuitem"
        :data-id="item.id"
        :data-hot="hot === item.id ? '' : undefined"
        @mousedown.prevent
        @mouseenter="hot = item.id"
        @click="emit('pick', item.id)"
      >
        <GIcon :name="item.icon" :size="16" />
        <span class="g-pop-name">{{ t(item.label) }}</span>
        <kbd class="g-kbd">{{ chord(item.key) }}</kbd>
      </button>
    </template>
  </div>
</template>

<style scoped>
/* The send list's rows, which open in the same place. */
.o-more-row {
  gap: 10px;
  padding: 0 6px 0 8px;
}
.o-more-row[data-hot] {
  background: var(--iris-soft);
}
.o-more-row > .g-kbd {
  min-width: 20px;
}
</style>
