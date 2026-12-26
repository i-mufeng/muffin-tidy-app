<template>
  <section class="lib-stack">
    <div class="lib-row">
      <button :disabled="comparing || lib.busy" @click="run">开发集 · 读取或冻结四路对照</button>
      <button v-if="running" @click="clear">停止对照 · {{ completed }} 项</button>
    </div>
    <small class="lib-muted">首次计算请先在上方「设置对照模型包」选包。固定同一批标注和分组，只生成一次。以后无需模型包即可读回。</small>
    <p v-if="error" class="lib-warning" role="alert">{{ error }}</p>
    <template v-if="result">
      <p>语义组 {{ result.semantic_groups }} · 回退 {{ result.fallback_groups }} · {{ result.current_active ? "冻结时已启用旧版偏好" : "冻结时沿用规则" }}</p>
      <div class="report">
        <table>
          <thead><tr><th>路径</th><th>入围前四</th><th>压缩组入围</th><th>必留漏选</th><th>条件命中</th><th>端到端</th></tr></thead>
          <tbody>
            <tr v-for="[name, key] in arms" :key="key">
              <th>{{ name }}</th>
              <td v-for="metric in metrics" :key="metric">{{ rate(result[key][metric]) }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <small class="lib-muted">每格为组或成员计数和事件平均。压缩组指去重后超过四张的真实组。末位探索只用于开发集，对照不会自动启用排序。</small>
    </template>
  </section>
</template>
<script setup lang="ts">
import { onBeforeUnmount, watch } from "vue";
import type { Trial, LocalConfig, Comparison, Rate } from "../../lib/vision";
import { useVisionJob } from "../../lib/visionJob";
import { useCatalogStore } from "../../stores/catalog";
const emit = defineEmits<{ refresh: [] }>();
const comparing = defineModel<boolean>("comparing", { required: true });
const props = defineProps<{ trial: Trial }>();
const lib = useCatalogStore();
const { result, error, running, completed, start, clear } = useVisionJob<Comparison>();
watch(running, active => { comparing.value = active; }, { flush: "sync" });
onBeforeUnmount(() => { if (running.value) comparing.value = false; });
const arms = [["固定规则", "baseline"], ["旧版或固定规则（不含个人审美）", "current"], ["前半技术池", "quality_pool"], ["末位探索", "explore_last"]] as const;
const metrics = ["hit_at_four","compressed_hit_at_four","required_miss_rate","conditional_top1","end_to_end_top1"] as const;
function rate(r: Rate) {
  return r.hits + "/" + r.total + " · " + (r.event_mean == null ? "—" : (r.event_mean*100).toFixed(1)+"%");
}
async function run() {
  const trial = props.trial;
  try {
    await start("trial_comparison", async () => {
      const config = await lib.call<LocalConfig>("vision_status");
      if (trial !== props.trial) throw new Error("试验已更新，请重新打开");
      return { trial_id: trial.trial_id, seq: trial.seq, revision: config.installed ? config.revision : null };
    });
    if (result.value) emit("refresh");
  } catch (e) { error.value = String(e); }
}
</script>
<style scoped>
.report { overflow-x:auto; }
table { width:100%; white-space:nowrap; font-variant-numeric:tabular-nums; }
th,td { text-align:left; border-bottom:var(--line); padding:6px; }
</style>
