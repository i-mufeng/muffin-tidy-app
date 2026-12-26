<template>
  <main class="catalog" :aria-busy="lib.busy">
    <nav v-if="lib.session && lib.panel !== 'lightbox'" aria-label="图库工具" class="lib-row lib-nav">
      <button v-for="item of tabs" :key="item.id" :aria-current="lib.panel === item.id ? 'page' : undefined"
        :disabled="lib.busy" @click="switchTab(item.id)">{{ item.label }}</button>
      <span v-if="lib.stats" class="lib-muted lib-tail">
        {{ lib.stats.assets }} 组 · {{ lib.stats.files }} 件
        <span v-if="lib.stats.pending_changes || lib.stats.pending_backup || lib.stats.pending_decisions" class="lib-warning"> · 有变更未封入本地快照</span>
      </span>
    </nav>
    <div v-if="lib.stats?.unassembled" class="lib-row lib-status lib-warning">
      {{ lib.stats.unassembled }} 批原件尚未组装，暂时无法在图库中完整浏览
      <button :disabled="lib.busy" @click="assemble">继续组装</button>
    </div>
    <div v-if="lib.task || lib.saving || lib.loading" class="lib-row lib-status" role="status">
      {{ lib.task || (lib.saving ? '待保存 ' + lib.pending.length + ' 个操作' : '读取图库') }}
      <span v-if="lib.progress != null">已处理 {{ lib.progress }} 项</span>
      <button v-if="lib.cancellable" :disabled="lib.stopping" @click="lib.stop()">
        {{ lib.stopping ? "正在停止…" : "取消" }}
      </button>
      <template v-if="lib.saving && !lib.processing">
        <button @click="lib.drain()">重试保存</button>
        <button v-if="!discard" @click="discard = true">停止重试…</button>
        <button v-else @click="lib.discardPending()">确认丢弃未提交的决定并重读</button>
      </template>
    </div>
    <div v-else-if="lib.notice" class="lib-row lib-status" role="status">
      {{ lib.notice }}<button aria-label="收起提示" @click="lib.notice = ''">×</button>
    </div>
    <div v-if="lib.error" class="lib-row lib-status lib-error" role="alert">
      {{ lib.error }} <button v-if="!lib.saving" aria-label="关闭错误" @click="lib.error = ''">×</button>
    </div>
    <div v-if="lib.conflicts.length" class="lib-status lib-warning" role="alert">
      <button class="lib-tail" @click="lib.conflicts = []">收起冲突</button>
      {{ lib.conflicts.length }} 项未更改，请核对后重新勾选
      <p v-for="(reason,i) of lib.conflicts" :key="i">{{ reason }}</p>
    </div>
    <CatalogStart v-if="!lib.session" />
    <CatalogBrowse v-else-if="lib.panel === 'browse' || lib.panel === 'lightbox'" />
    <CatalogIntake v-else-if="lib.panel === 'intake'" />
    <CatalogExport v-else-if="lib.panel === 'export'" />
    <CatalogBackup v-else-if="lib.panel === 'backup'" />
    <CatalogInbox v-else-if="lib.panel === 'inbox'" />
    <CatalogTrials v-else-if="lib.panel === 'trials'" />
    <CatalogPersonal v-else-if="lib.panel === 'personal'" />
    <CatalogAnalysis v-else-if="lib.panel === 'analysis'" />
    <section v-else-if="lib.panel === 'review'" class="lib-screen">
      <ReviewWorkspace :source="settings" setup-only @back="lib.panel = 'browse'" />
    </section>
    <CatalogPublish v-else-if="lib.panel === 'publish'" />
    <CatalogProtection v-else-if="lib.panel === 'protection'" />
    <CatalogMerge v-else />
  </main>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { useCatalogStore } from "../stores/catalog";
import { onProgress } from "../lib/catalog";
import CatalogStart from "../components/catalog/CatalogStart.vue";
import CatalogBrowse from "../components/catalog/CatalogBrowse.vue";
import CatalogIntake from "../components/catalog/CatalogIntake.vue";
import CatalogExport from "../components/catalog/CatalogExport.vue";
import CatalogBackup from "../components/catalog/CatalogBackup.vue";
import CatalogTrials from "../components/catalog/CatalogTrials.vue";
import CatalogPersonal from "../components/catalog/CatalogPersonal.vue";
import ReviewWorkspace from "../components/catalog/ReviewWorkspace.vue";
import type { ReviewSource } from "../lib/review";
import CatalogAnalysis from "../components/catalog/CatalogAnalysis.vue";
import CatalogInbox from "../components/catalog/CatalogInbox.vue";
import CatalogPublish from "../components/catalog/CatalogPublish.vue";
import CatalogProtection from "../components/catalog/CatalogProtection.vue";
import CatalogMerge from "../components/catalog/CatalogMerge.vue";
import "../components/catalog/catalog.css";

const lib = useCatalogStore();
const settings = computed<ReviewSource>(() => ({
  seq: lib.stats?.change_seq ?? 0, query: { ...lib.query(), seq: undefined, focus_id: null },
  profile: "cpu", groups: [], selected: [], semantic: false,
}));
const tabs = computed(() => [
  { id: "browse", label: "浏览照片" }, { id: "intake", label: lib.workset ? "迁入工作集" : "接收原件" },
  { id: "inbox", label: "无线收件箱" }, { id: "trials", label: "全组盲评" },
  { id: "personal", label: "个人审美" }, { id: "analysis", label: "相似与评分" },
  { id: "review", label: "复评设置" }, { id: "export", label: "本地导出" },
  { id: "publish", label: "发布到 Immich" }, { id: "backup", label: "备份与核验" },
  { id: "protection", label: "自动保护" },
] as const);
function switchTab(id: typeof lib.panel) {
  if (lib.busy || lib.panel === id) return;
  lib.notice = "";
  lib.error = "";
  lib.panel = id;
}
function assemble() {
  return lib.run("组装原件", async () => {
    const tried = await lib.call<number>("assemble");
    await lib.load();
    await lib.refreshStats();
    const remaining = lib.stats?.unassembled;
    lib.notice = remaining ? "已尝试组装 " + tried + " 批，仍有 " + remaining + " 批待核验。请检查原片和接收记录。"
      : "已完成 " + tried + " 批原件的组装。";
  });
}
const discard = ref(false);
watch(() => lib.processing, () => { discard.value = false; });
let stop: (() => void) | undefined;
let disposed = false;
onMounted(async () => {
  try {
    stop = await onProgress(lib.reportProgress);
    if (disposed) stop();
  } catch { /* Operations also return a final report without progress events. */ }
});
onUnmounted(() => { disposed = true; stop?.(); });
</script>
