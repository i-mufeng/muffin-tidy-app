<template>
  <span ref="surface" class="photo" :class="{ large }">
    <img v-if="src" :src="src" alt="" draggable="false" @error="fail">
    <span v-else class="placeholder">{{ unavailable ? "暂无预览" : "载入中…" }}</span>
  </span>
</template>

<script lang="ts">
import { createMediaQueue } from "../../composables/mediaQueue";
import { catalogCall } from "../../lib/catalog";

// Share in-flight work only within the same library session and revision.
const preview = createMediaQueue(async key => {
  const [session, asset_id, asset_rev, large] = JSON.parse(key);
  return catalogCall<string>("preview", { asset_id, asset_rev, large }, session);
}, 3);
</script>

<script setup lang="ts">
import { ref, watch } from "vue";
import { useIntersectionObserver } from "@vueuse/core";
import { useCatalogStore } from "../../stores/catalog";
import type { AssetKey } from "../../lib/catalog";
const props = defineProps<{ asset: AssetKey; large?: boolean }>();
const lib = useCatalogStore();
const src = ref("");
const unavailable = ref(false);
const surface = ref<HTMLElement>();
const visible = ref(false);
useIntersectionObserver(surface, ([entry]) => { visible.value = !!entry?.isIntersecting; }, { rootMargin: "150px" });
function fail() {
  src.value = "";
  unavailable.value = true;
}
// Decision revisions can change on every keypress. Keep an already-loaded
// preview until the underlying asset version or visibility actually changes.
watch(() => {
  const session = lib.session?.session;
  if (!session || (!props.large && !visible.value)) return null;
  return JSON.stringify([session, props.asset.asset_id, props.asset.asset_rev, !!props.large]);
}, (key, _old, cleanup) => {
  src.value = "";
  unavailable.value = false;
  if (!key) return;
  const request = new AbortController();
  cleanup(() => request.abort());
  void preview(key, request.signal).then(data => {
    if (request.signal.aborted) return;
    if (data) src.value = data;
    else fail();
  }, () => { if (!request.signal.aborted) fail(); });
}, { immediate: true });
</script>

<style scoped>
.photo { display: grid; place-items: center; width: 100%; height: 100%; position: relative; background: #101010; }
.photo img { position: absolute; width: 100%; height: 100%; object-fit: cover; }
.large { background: #080808; }
.large img { object-fit: contain; }
.placeholder { font-size: 12px; color: var(--text-secondary); }
</style>
