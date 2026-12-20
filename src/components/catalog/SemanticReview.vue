<template>
  <section class="lib-box lib-stack" aria-label="本地 AI 初筛">
    <VisionPackage label="本地 AI 初筛" :running="running" @clear="clear">
      <template #intro>
        <p class="lib-muted">只在大组里尝试补入构图不同的照片。保留固定项和技术首选，不判断闭眼或个人喜好。
          请先完成常规分析。临时结果只供对照，不更改筛选决定。</p>
      </template>
      <template #default="{ config }">
        <div class="lib-row">
          <button v-if="!running" :disabled="lib.busy || paused || !groups.length" class="lib-primary" @click="run(config)">
            {{ selection.length ? "初筛勾选的 " + selection.length + " 项" : "初筛当前页" }}
          </button>
          <template v-else>
            <span role="status">本机处理中 · 已检查 {{ completed }} 项</span>
            <button @click="clear">停止初筛</button>
          </template>
          <label><input v-model="retry" :disabled="running || lib.busy" type="checkbox">重试解码失败项</label>
          <button v-if="result" @click="clear">收起初筛结果</button>
        </div>
        <small v-if="selection.length" class="lib-muted">仅在跨页勾选范围内重新计算，不继承整组的临时换入。清空勾选后，初筛当前页会保留临时换入。</small>
        <p v-if="error" role="alert" class="lib-warning">{{ error }}。仍可使用原有规则。</p>
        <template v-if="result">
          <div><button :disabled="lib.busy" @click="emit('review', result.groups.map(r => r.group))">用初筛结果准备复评</button></div>
          <p role="status">新计算 {{ result.computed }} 项 · 命中缓存 {{ result.hits }} 项 · 后端降级 {{ result.retries }} 次</p>
          <article v-for="(row,i) in result.groups" :key="row.group.group_id" class="lib-stack">
            <div class="lib-row">
              <strong>第 {{ (selection.length ? 0 : offset) + i + 1 }} 组</strong>
              <span :class="row.backend === 'rules' ? 'lib-muted' : 'lib-good'">{{ names[row.backend] }} · {{ row.note }}</span>
              <button v-if="row.group.candidates.length < row.group.members.length" @click="expand(i)">
                {{ expanded.has(i) ? "只看入围" : "查看完整组" }}
              </button>
            </div>
            <div class="cards">
              <div v-for="m in visible(row.group,i)" :key="m.asset.asset_id">
                <div class="picture"><CatalogPhoto :asset="m.asset" /></div>
                <p class="lib-text">{{ m.asset.members[0]?.name }}</p>
                <small :class="m.selection ? 'lib-good' : 'lib-muted'">{{ m.selection || m.excluded || "未入围" }}</small>
              </div>
            </div>
          </article>
        </template>
      </template>
    </VisionPackage>
  </section>
</template>

<script setup lang="ts">
import { ref, watch } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { keyOf, type Asset } from "../../lib/catalog";
import { useVisionJob } from "../../lib/visionJob";
import type { CandidateGroup, LocalConfig, LocalResult } from "../../lib/vision";
import VisionPackage from "./VisionPackage.vue";
import CatalogPhoto from "./CatalogPhoto.vue";
const lib = useCatalogStore();
const emit = defineEmits<{ review: [groups: CandidateGroup[]] }>();
const props = defineProps<{
  seq: number; offset: number; paused: boolean; groups: CandidateGroup[]; selection: Asset[];
  options: Record<string, unknown>; preferred: Record<string, Asset[]>;
}>();
const retry = ref(false);
const expanded = ref(new Set<number>());
const names = { cpu: "CPU", cuda: "CUDA", rules: "规则" };
const { running, result, error, completed, start, clear } = useVisionJob<LocalResult>();
watch([() => props.groups, () => props.seq, () => props.paused, () => JSON.stringify(props.selection.map(keyOf)),
  () => JSON.stringify(props.preferred)], clear);
async function run(config: LocalConfig) {
  if (!config.installed) return;
  expanded.value.clear();
  const scope = props.selection.length ? { selected: props.selection.map(keyOf) } : {
    snapshots: props.groups.map(g => g.snapshot_id),
    preferred: Object.fromEntries(Object.entries(props.preferred).map(([s,a]) => [s,a.map(keyOf)])),
  };
  await start("vision_analyze", { ...props.options, ...scope, revision: config.revision, retry: retry.value, seq: props.seq });
  if (result.value && result.value.seq !== props.seq) clear();
}
function expand(i: number) {
  if (expanded.value.has(i)) expanded.value.delete(i);
  else expanded.value.add(i);
}
function visible(g: CandidateGroup, i: number) {
  return expanded.value.has(i) || !g.candidates.length ? g.members :
    g.candidates.flatMap(id => g.members.filter(m => m.asset.asset_id === id));
}
</script>

<style scoped>
.cards { display:grid; grid-template-columns:repeat(auto-fill,minmax(min(100%,190px),1fr)); gap:12px; }
.picture { aspect-ratio:4/3; overflow:hidden; border-radius:6px; }
</style>
