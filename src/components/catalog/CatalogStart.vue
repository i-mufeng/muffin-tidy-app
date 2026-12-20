<template>
  <div class="lib-screen">
    <section class="lib-sheet narrow lib-stack">
      <h1>{{ lib.workset ? "将临时工作集迁入图库" : "本地图库" }}</h1>
      <p class="lib-muted">原片和筛选记录分开存放。每次打开时，请重新选择两个配套目录，程序会核对图库身份。</p>
      <div v-if="lib.workset" class="lib-box lib-stack">
        <strong class="lib-text">{{ lib.workset.path }}</strong>
        <p>会先盘点来源并接收原件，包含已移除项。收到后单独核对标记和移除记录。返回后仍可继续临时筛片。</p>
      </div>
      <div class="lib-row">
        <button v-for="(title, id) in titles" :key="id" :disabled="lib.busy"
          :aria-pressed="mode === id" @click="mode = id">{{ title }}</button>
      </div>
      <CatalogBackup v-if="mode === 'verify'" offline />
      <CatalogProtection v-else-if="mode === 'extract'" offline />
      <div v-else class="lib-box lib-stack" :key="mode">
        <template v-if="mode === 'restore'">
          <h2>从已保存的引导资料恢复</h2>
          <FolderField v-model="backup" label="选择快照目录" />
          <label>引导摘要<input v-model.trim="digest" type="text" placeholder="粘贴创建快照时单独保存的摘要" spellcheck="false" :disabled="lib.busy"></label>
          <label><input v-model="jsonOnly" type="checkbox" :disabled="lib.busy">只使用 JSONL 重建图库（不依赖原数据库副本）</label>
        </template>
        <h2>{{ mode === "open" ? "选择配套目录" : "选择两个独立的空目录" }}</h2>
        <FolderField v-model="root" label="选择图库目录" hint="存放索引和筛选记录" />
        <FolderField v-model="media" label="选择原片目录" hint="存放图库接收的原始文件" />
        <p v-if="mode !== 'open'" class="lib-muted">选择已存在、互不嵌套的空目录，建议原片放在容量充足的本地磁盘。请另行备份。</p>
        <p v-if="root && root.path === media?.path" class="lib-warning">请选择两个不同目录。</p>
        <div class="lib-row">
          <button class="lib-primary" :disabled="lib.busy || !root || !media || root.path === media.path ||
            (mode === 'restore' && (!backup || !digest))" @click="connect">
            {{ mode === "restore" ? "核验并恢复至新目录" : mode === "open" ? "打开图库" : "创建图库" }}
          </button>
        </div>
      </div>
    </section>
  </div>
</template>

<script setup lang="ts">
import { ref, watch } from "vue";
import type { Folder } from "../../lib/catalog";
import { useCatalogStore } from "../../stores/catalog";
import FolderField from "./FolderField.vue";
import CatalogBackup from "./CatalogBackup.vue";
import CatalogProtection from "./CatalogProtection.vue";
const lib = useCatalogStore();
const titles = { open: "打开已有图库", create: "新建图库", verify: "脱机核验", restore: "从快照恢复", extract: "从仓库提取" };
const mode = ref<keyof typeof titles>("open");
const root = ref<Folder | null>(null);
const media = ref<Folder | null>(null);
const backup = ref<Folder | null>(null);
const digest = ref("");
const jsonOnly = ref(false);
watch(mode, () => {
  root.value = media.value = backup.value = null;
  digest.value = "";
  jsonOnly.value = false;
  lib.error = "";
});
function connect() {
  if (!root.value || !media.value) return;
  const args = { root: root.value.token, media: media.value.token };
  if (mode.value === "restore") {
    if (backup.value && digest.value) void lib.connect("restore", {
      ...args, backup: backup.value.token, digest: digest.value, json_only: jsonOnly.value,
    });
  } else void lib.connect("open", { ...args, create: mode.value === "create" });
}
</script>
