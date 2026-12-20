<template>
  <div class="lib-screen">
    <section class="lib-sheet lib-stack">
      <h1>{{ lib.workset ? "迁入临时工作集" : "接收原件" }}</h1>
      <div class="lib-box lib-stack">
        <template v-if="lib.workset">
          <strong class="lib-text">{{ lib.workset.path }}</strong>
          <p>临时记录有 {{ lib.workset.members.length }} 个成员，含 {{ unbound }} 个未匹配成员。将重新盘点来源并接收所有候选，包括已移除的文件。决定需在接收完成后逐项确认。</p>
          <p v-if="lib.workset.device" class="lib-warning">来源为手机导入的临时副本。原设备路径及字节未经核验，请勿清空手机。</p>
        </template>
        <FolderField v-else v-model="source" label="选择来源目录" hint="只读取来源，不会移动或删除原件" />
        <div class="lib-row">
          <label><input type="checkbox" :disabled="lib.busy" v-model="hidden">包含隐藏项</label>
          <label><input type="checkbox" :disabled="lib.busy" v-model="unknown">包含未知格式</label>
          <button :disabled="!token || lib.busy" class="lib-tail" @click="inspect">盘点来源</button>
        </div>
      </div>

      <CatalogPortable v-if="!lib.workset" :update="update" />

      <div v-if="inventory" class="lib-box lib-stack">
        <h2>盘点结果</h2>
        <p v-if="!inventory.enumeration_complete" class="lib-warning">枚举未完成，以下仅统计已发现的项目。未读到的子目录和文件数量未知。</p>
        <dl class="lib-metrics">
          <div><dt>候选</dt><dd>{{ inventory.candidates }}</dd></div>
          <div><dt>明确排除</dt><dd>{{ inventory.excluded }}</dd></div>
          <div><dt>未知格式</dt><dd>{{ inventory.unknown }}</dd></div>
          <div><dt>异常</dt><dd>{{ inventory.errors }}</dd></div>
          <div><dt>新增上限</dt><dd>{{ sizeText(inventory.upper_bytes) }}</dd></div>
          <div><dt>最大单件</dt><dd>{{ sizeText(inventory.largest_bytes) }}</dd></div>
          <div><dt>原片盘可用</dt><dd>{{ sizeText(inventory.available_bytes) }}</dd></div>
        </dl>
        <p class="lib-muted">未完成内容校验前，按候选全部新增估算。未知格式可能已计入排除或候选。</p>
        <p v-if="!inventory.space_ok" class="lib-warning">图库或原片目录可用空间不足，请腾出空间后重新盘点。</p>
      </div>

      <div v-if="batches.length" class="lib-box lib-stack">
        <div class="lib-row">
          <h2>接收记录</h2>
          <select :value="batch?.batch_id || ''" :disabled="lib.busy" aria-label="接收批次" @change="selectBatch">
            <option value="" disabled>选择历史批次</option>
            <option v-for="b in batches" :key="b.batch_id" :value="b.batch_id">
              {{ stateNames[b.state] || b.state }} · {{ b.batch_id.slice(0,12) }}
            </option>
          </select>
          <button :disabled="lib.busy" @click="refresh">刷新记录</button>
        </div>
        <template v-if="batch">
          <p class="lib-muted lib-text">批次　{{ batch.batch_id }}</p>
          <p v-if="!batch.enumeration_complete" class="lib-warning">本批未完整枚举，无法确认来源总量。请检查异常后重新盘点。</p>
          <p v-if="batch.state === 'restored'" class="lib-muted">恢复的历史记录仅供查阅。需要继续接收时，请重新盘点。</p>
          <div class="lib-row">
            <strong>{{ stateNames[batch.state] || batch.state }}</strong> · 新增 {{ batch.copied }} · 复用 {{ batch.reused }}
            · 待接收 {{ batch.pending }} · 排除 {{ batch.excluded }}
            <span :class="{ 'lib-warning': batch.errors }">· 异常 {{ batch.errors }}</span>
          </div>
          <div v-if="items.length" class="lib-table">
            <table>
              <thead><tr><th>来源相对路径</th><th>格式</th><th>大小</th><th>状态</th><th>核验与异常</th></tr></thead>
              <tbody><tr v-for="item in items.slice(0,limit)" :key="item.item_id">
                <td>{{ item.source_relpath }}</td>
                <td>{{ roleNames[item.kind] || stateNames[item.kind] || item.kind }}</td>
                <td>{{ sizeText(item.bytes) }}</td>
                <td>{{ stateNames[item.outcome] || item.outcome }}</td>
                <td class="lib-warning">
                  {{ item.source_verify === "device_unverified" ? "设备源未核验" : "" }}
                  {{ item.error }}
                </td>
              </tr></tbody>
            </table>
          </div>
          <div v-if="offset || items.length > limit" class="lib-row">
            <button :disabled="lib.busy || !offset" @click="turn(offset - limit)">上一页</button>
            第 {{ offset / limit + 1 }} 页
            <button :disabled="lib.busy || items.length <= limit" @click="turn(offset + limit)">下一页</button>
          </div>
          <p v-if="specialSource && (batch.pending || batch.errors || batch.state !== 'succeeded')" class="lib-muted">
            请在「{{ specialSource }}」重新核对设备和接收记录，无法通过普通来源目录继续。
          </p>
          <p v-else-if="lib.workset && !lib.worksetBatches.has(batch.batch_id) && batch.pending" class="lib-muted">
            这是历史批次。请先返回并从首页进入本地图库，手动选择原来源目录后继续。
          </p>
          <div v-if="canImport" class="lib-stack">
            <p v-if="!inventory" class="lib-warning">
              {{ lib.workset ? "本批沿用临时工作集来源。" : "请在上方重新选择原来源目录。" }}
              核对记录后继续，筛选选项沿用本批盘点时的设置。
            </p>
            <div class="lib-row">
              <button class="lib-primary" :disabled="!token || lib.busy" @click="receive">
                {{ inventory ? "确认接收原件" : "继续接收本批" }}
              </button>
              <span class="lib-muted">逐件校验，重复内容可复用。取消会保留已接收的原件。</span>
            </div>
          </div>
          <div class="lib-row" v-if="batch.copied || batch.reused">
            <button :disabled="lib.busy" @click="browse">浏览图库</button>
            <button v-if="lib.worksetBatches.has(batch.batch_id) && complete" :disabled="lib.busy" @click="previewMapping">核对迁入决定</button>
          </div>
        </template>
      </div>
      <CatalogMapping v-if="batch && mapping" :key="batch.batch_id" :batch-id="batch.batch_id"
        :rows="mapping" @applied="mapping = null" />
      <p v-if="!batches.length && !lib.busy" class="lib-muted">盘点后将在这里显示批次记录和逐项清单。</p>
    </section>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref, shallowRef, watch } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { roleNames, sizeText, stateNames, type Batch, type Folder, type Inventory, type Proposal, type SourceItem } from "../../lib/catalog";
import FolderField from "./FolderField.vue";
import CatalogMapping from "./CatalogMapping.vue";
import CatalogPortable from "./CatalogPortable.vue";
const lib = useCatalogStore();
const source = ref<Folder | null>(null);
const hidden = ref(false);
const unknown = ref(false);
const inventory = shallowRef<Inventory | null>(null);
type IntakeBatch = Batch & { origin?: string };
const batches = shallowRef<IntakeBatch[]>([]);
const batch = shallowRef<IntakeBatch | null>(null);
const specialSource = computed(() => batch.value?.origin === "portable" ? "手机分批接收"
  : batch.value?.origin === "inbox" ? "无线收件箱" : "");
const items = shallowRef<SourceItem[]>([]);
const offset = ref(0);
const limit = 50;
const mapping = shallowRef<Proposal[] | null>(null);
const token = computed(() => lib.workset ? "workspace" : source.value?.token);
const unbound = computed(() => lib.workset?.members.filter(row => row.pending).length ?? 0);
const complete = computed(() => batch.value?.state === "succeeded" && batch.value.enumeration_complete &&
  !batch.value.errors && !batch.value.pending);
const canImport = computed(() => {
  const current = batch.value;
  if (!current || specialSource.value || !["ready", "running", "blocked", "partial", "cancelled", "failed"].includes(current.state)) return false;
  if (lib.workset && !lib.worksetBatches.has(current.batch_id)) return false;
  if (current.state === "cancelled" && !current.enumeration_complete && !current.copied && !current.reused) return false;
  if (inventory.value && (!inventory.value.space_ok || !inventory.value.candidates || current.state === "cancelled")) return false;
  return !!(current.pending || current.errors);
});
watch([source, hidden, unknown], () => {
  // Never convert a changed or cancelled inventory into a one-click retry.
  if (inventory.value) batch.value = null;
  inventory.value = null;
  mapping.value = null;
});
async function readItems(start: number) {
  items.value = [];
  if (!batch.value) return;
  items.value = await lib.call<SourceItem[]>("items", { batch_id: batch.value.batch_id, offset: start, limit: limit + 1 });
  offset.value = start;
}
async function show(id?: string) {
  mapping.value = null;
  batch.value = batches.value.find(b => b.batch_id === id) || batches.value[0] || null;
  if (inventory.value?.batch_id !== batch.value?.batch_id) inventory.value = null;
  await readItems(0);
}
function selectBatch(event: Event) {
  const id = (event.target as HTMLSelectElement).value;
  return lib.run("读取记录", () => show(id));
}
function turn(start: number) { return lib.run("读取明细", () => readItems(start)); }
async function records(id?: string) {
  batches.value = await lib.call<IntakeBatch[]>("batches");
  await show(id);
}
function refresh() { return lib.run("读取记录", () => records(batch.value?.batch_id)); }
onMounted(refresh);
async function update(id?: string) {
  await records(id);
  await lib.refreshStats();
  await lib.load();
}
function inspect() {
  if (!token.value) return;
  return lib.run("盘点来源", async () => {
    inventory.value = null;
    mapping.value = null;
    try {
      inventory.value = await lib.intake<Inventory>("inventory", {
        source: token.value,
        include_hidden: hidden.value, include_unknown: unknown.value,
        edits: lib.workset?.members, generation: lib.workset?.generation,
      });
      if (lib.workset) lib.worksetBatches.add(inventory.value.batch_id);
    } finally {
      await update(inventory.value?.batch_id);
    }
  });
}
function receive() {
  if (!batch.value || !token.value || !canImport.value) return;
  const batch_id = batch.value.batch_id;
  return lib.run("接收原件", async () => {
    inventory.value = null;
    try {
      await lib.intake<Batch>("import", {
        source: token.value, generation: lib.workset?.generation, batch_id,
      });
    } finally {
      await update(batch_id);
    }
    if (lib.worksetBatches.has(batch_id) && complete.value) await readMapping();
  });
}
function browse() {
  lib.panel = "browse";
  void lib.navigate("all");
}
async function readMapping() {
  mapping.value = null;
  mapping.value = await lib.call<Proposal[]>("migration", { batch_id: batch.value?.batch_id });
}
function previewMapping() { return lib.run("核对迁入决定", readMapping); }
</script>
