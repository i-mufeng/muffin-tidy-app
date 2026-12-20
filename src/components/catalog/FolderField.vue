<template>
  <div class="lib-row folder-field">
    <button :disabled="lib.busy" @click="choose">
      <svg width="16" height="16" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
        <path d="M2 5q0-1.5 1.5-1.5H8l2 2h6.5Q18 5.5 18 7v8q0 1.5-1.5 1.5h-13Q2 16.5 2 15Z"/><path d="M2 8h16"/>
      </svg>
      {{ label }}
    </button>
    <span class="lib-text" :class="{ 'lib-muted': !model }">{{ model?.path || hint || "未选择" }}</span>
  </div>
</template>

<script setup lang="ts">
import { type Folder, catalogCall } from "../../lib/catalog";
import { useCatalogStore } from "../../stores/catalog";
defineProps<{ label: string; hint?: string }>();
const model = defineModel<Folder | null>({ required: true });
const lib = useCatalogStore();
function choose() {
  return lib.run("选择目录", async () => {
    const result = await catalogCall<Folder | null>("pick");
    if (result) model.value = result;
  });
}
</script>

<style scoped>
.folder-field button { display: inline-flex; align-items: center; gap: 7px; }
.folder-field svg { color: var(--accent); }
.folder-field span { flex: 1; min-width: 90px; }
</style>
