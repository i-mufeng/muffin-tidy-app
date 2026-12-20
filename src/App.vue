<template>
  <div class="app-shell" :inert="store.modalOpen">
    <TitleBar />
    <div class="view-host">
      <CatalogView v-if="library.active" />
      <WorkspaceView v-else-if="store.phase === 'ready'" />
      <PreloadView v-else-if="store.phase === 'scanning' || store.phase === 'preloading'" />
      <HomeView v-else />
    </div>
  </div>
  <DeviceImportView />
</template>

<script setup lang="ts">
import { useEventListener } from "@vueuse/core";
import { useProjectStore } from "./stores/project";
import { useCatalogStore } from "./stores/catalog";
import CatalogView from "./views/CatalogView.vue";
import DeviceImportView from "./components/DeviceImportView.vue";
import TitleBar from "./components/TitleBar.vue";
import HomeView from "./views/HomeView.vue";
import PreloadView from "./views/PreloadView.vue";
import WorkspaceView from "./views/WorkspaceView.vue";

const store = useProjectStore();
const library = useCatalogStore();

// Guard native button activation too. Ignoring repeated shortcuts alone still lets
// the browser click a focused "Remove" button once for every repeated Enter.
useEventListener(window, "keydown", (event) => {
  if (event.repeat && event.key === "Enter" && event.target instanceof HTMLButtonElement) {
    event.preventDefault();
  }
  if (!library.active && store.phase === "idle" && !store.importOpen && !store.transferring) return;
  if (event.key === "F5" || ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "r")) {
    event.preventDefault();
  }
}, { capture: true });
</script>

<style scoped>
.app-shell {
  display: flex;
  flex-direction: column;
  height: 100vh;
  overflow: hidden;
}
.view-host {
  position: relative;
  flex: 1;
  min-height: 0;
}
</style>
