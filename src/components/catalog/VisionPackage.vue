<template>
  <div class="lib-row">
    <button :aria-expanded="opened" :disabled="lib.busy || running" @click="toggle">{{ label }}</button>
    <span class="lib-muted">可选 · DINOv2 Small · 离线</span>
    <span v-if="config?.installed" class="lib-tail">ORT {{ config.ort }} · {{ config.cuda ? "优先 CUDA" : "CPU" }}</span>
  </div>
  <template v-if="opened">
    <slot name="intro" />
    <div class="lib-row">
      <label><input v-model="cuda" type="checkbox" :disabled="running || lib.busy">下次选包优先 CUDA</label>
      <button :disabled="running || lib.busy" @click="choose">{{ config?.installed ? "重新选择模型包" : "选择离线模型包" }}</button>
      <button v-if="config?.installed" :disabled="lib.busy || running" @click="disconnect">停用模型包</button>
    </div>
    <small class="lib-muted">手动选择包含 manifest.json 的受支持目录。本次图库会话有效，程序不会自动下载。
      {{ config?.installed && !config.cuda_available ? "当前为 CPU 包。" : "" }}</small>
    <slot v-if="config?.installed" :config="config" />
  </template>
</template>

<script setup lang="ts">
import { ref, shallowRef } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { catalogCall, type Folder } from "../../lib/catalog";
import type { LocalConfig } from "../../lib/vision";

defineProps<{ label: string; running: boolean }>();
const emit = defineEmits<{ clear: [] }>();
const lib = useCatalogStore();
const opened = ref(false);
const config = shallowRef<LocalConfig>();
const cuda = ref(true);
function update(next: LocalConfig) {
  config.value = next;
  if (next.installed) cuda.value = next.cuda;
}
function toggle() {
  opened.value = !opened.value;
  if (!opened.value) return emit("clear");
  return lib.run("读取离线配置", async () => {
    update(await lib.call<LocalConfig>("vision_status"));
  });
}
function choose() {
  return lib.run("核验本机模型包", async () => {
    const folder = await catalogCall<Folder | null>("pick");
    if (!folder) return;
    emit("clear");
    update(await lib.call<LocalConfig>("vision_configure", {
      package: folder.token, cuda: cuda.value, operation_id: crypto.randomUUID(),
    }));
  });
}
function disconnect() {
  return lib.run("停用本地模型", async () => {
    emit("clear");
    update(await lib.call<LocalConfig>("vision_disconnect", { operation_id: crypto.randomUUID() }));
  });
}
</script>
