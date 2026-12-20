<template>
  <div :class="{ 'lib-screen': !offline }">
    <section class="lib-stack" :class="{ 'lib-sheet': !offline }">
      <template v-if="!offline">
        <h1>备份与核验</h1>
        <div v-if="lib.stats" class="lib-box lib-stack">
          <dl class="lib-metrics">
            <div><dt>已接收文件</dt><dd>{{ lib.stats.files }}</dd></div>
            <div><dt>最新变更序号</dt><dd>{{ lib.stats.change_seq }}</dd></div>
            <div><dt>建议展示序号 / 已备份</dt><dd>{{ lib.stats.exposure_seq }} / {{ lib.stats.last_snapshot?.exposure_seq ?? 0 }}</dd></div>
            <div><dt>费用序号 / 已备份</dt><dd>{{ lib.stats.charge_seq }} / {{ lib.stats.last_snapshot?.charge_seq ?? 0 }}</dd></div>
            <div><dt>未封入本地快照的文件</dt><dd>{{ lib.stats.pending_backup }}</dd></div>
            <div><dt>未封入本地快照的决定</dt><dd>{{ lib.stats.pending_decisions }}</dd></div>
            <div><dt>待核对或缺件</dt><dd>{{ lib.stats.incomplete }}</dd></div>
            <div><dt>历史来源错误</dt><dd>{{ lib.stats.source_errors }}</dd></div>
            <div><dt>未核对设备源</dt><dd>{{ lib.stats.device_unverified }}</dd></div>
          </dl>
          <div class="lib-muted lib-text">图库目录　{{ lib.session?.root }}<br>原片目录　{{ lib.session?.media }}</div>
        </div>
        <div class="lib-box lib-stack">
          <h2>完整本地快照</h2>
          <p>包括已剔除的原件、侧车、成员关系和筛选记录。快照含私密信息，请在独立磁盘上选择一个空目录。</p>
          <FolderField v-model="target" label="选择备份目录" />
          <div><button class="lib-primary" :disabled="lib.busy || !target" @click="snapshot">创建快照</button></div>
        </div>
      </template>
      <div v-if="latest" class="lib-box lib-stack lib-text" role="status">
        <h2 class="lib-good">{{ created ? "已创建快照" : "最近登记的快照" }} · {{ latest.files }} 件</h2>
        <p v-if="!created" class="lib-muted">以下为创建时的登记资料。请用另存的摘要定期核验当前副本。</p>
        <p class="lib-warning">离开前请将下方引导资料另存至安全位置。脱机核验和恢复需要使用原始摘要。</p>
        <p>快照目录　{{ latest.path }}<br>快照编号　{{ latest.generation_id }}<br>截至变更　{{ latest.through_seq }}</p>
        <label>引导摘要<input readonly type="text" :value="latest.digest" @focus="selectDigest"></label>
      </div>
      <div class="lib-box lib-stack">
        <h2>独立核验快照</h2>
        <FolderField v-model="backup" label="选择快照目录" />
        <label>引导摘要<input type="text" v-model.trim="digest" :disabled="lib.busy" spellcheck="false" placeholder="粘贴单独保存的摘要"></label>
        <div><button :disabled="lib.busy || !backup || !digest" @click="verify">核验快照</button></div>
        <p v-if="verified" role="status" class="lib-good lib-text">
          已核验 {{ verified.files }} 件 · 截至变更 {{ verified.through_seq }} · {{ verified.generation_id }}
        </p>
      </div>
      <p class="lib-muted">本地副本无法证明使用了独立物理磁盘或已完成异地备份，也无法核验手机上的源文件。请保留来源，定期在新目录做恢复演练。</p>
    </section>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { catalogCall, type Folder, type Snapshot } from "../../lib/catalog";
import { useCatalogStore } from "../../stores/catalog";
import FolderField from "./FolderField.vue";
defineProps<{ offline?: boolean }>();
const lib = useCatalogStore();
const target = ref<Folder | null>(null);
const backup = ref<Folder | null>(null);
const digest = ref("");
const created = ref<Snapshot | null>(null);
const latest = computed(() => created.value || lib.stats?.last_snapshot);
const verified = ref<Snapshot | null>(null);
watch([backup, digest], () => { verified.value = null; });
function selectDigest(event: FocusEvent) { (event.target as HTMLInputElement).select(); }
function snapshot() {
  if (!target.value) return;
  const token = target.value.token;
  return lib.run("创建快照", async () => {
    created.value = null;
    try {
      created.value = await lib.call<Snapshot>("snapshot", { operation_id: crypto.randomUUID(), target: token });
      target.value = null;
    } finally {
      await lib.refreshStats();
    }
  });
}
function verify() {
  if (!backup.value || !digest.value) return;
  const token = backup.value.token;
  return lib.run("核验快照", async () => {
    verified.value = null;
    verified.value = await catalogCall<Snapshot>("verify", { backup: token, digest: digest.value }, lib.session?.session);
  });
}
</script>
