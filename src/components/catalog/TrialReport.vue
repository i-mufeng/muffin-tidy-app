<template>
  <section class="lib-box lib-stack" aria-label="开发集报告">
    <h2>开发集 · CPU 规则基线</h2>
    <p>{{ data.events }} 个事件、{{ data.groups }} 组。跳过 {{ data.skipped }} 组，无合格项 {{ data.no_qualified }} 组。</p>
    <table>
      <thead><tr><th>指标</th><th>命中 / 总数</th><th>事件平均</th></tr></thead>
      <tbody>
        <tr v-for="[label, key] in rows" :key="key">
          <th>{{ label }}</th>
          <td>{{ data[key].hits }} / {{ data[key].total }}</td>
          <td>{{ mean(data[key]) }}</td>
        </tr>
      </tbody>
    </table>
    <p>漏掉必留 {{ data.required_missed }} / {{ data.required }} 张，整组必留均落选 {{ data.all_required_missed }} 组。
      必留超过四张 {{ data.over_limit }} 组，至少漏掉 {{ data.unavoidable_required_misses }} 张。</p>
    <p>拆组 {{ data.split }} · 误合并 {{ data.merged }} · 整组缺失 {{ data.missing }} · 缺少成员 {{ data.missing_members }} · 未评分 {{ data.unscored }}</p>
    <details v-if="data.details.length">
      <summary>逐组核对漏选</summary>
      <p v-for="row in data.details" :key="row.reference">
        真实组 {{ row.reference }}（{{ row.size }} 项） ·
        {{ row.algorithm == null ? "无对应算法组" : "算法组 " + row.algorithm + "（" + row.algorithm_size + " 项）" }}
        · 重合 {{ row.overlap }} 项{{ row.split ? " · 拆组" : "" }}{{ row.merged ? " · 误合并" : "" }}
        · {{ row.hit == null ? "无首选" : row.hit ? "首选入围" : "首选落选" }} · 漏掉必留 {{ row.required_missed }} 项
      </p>
    </details>
    <small class="lib-muted">压缩组以原始真实组去重后超过四张为准。条件命中只看人选已入围且有有效首选的组。端到端命中包含漏选。</small>
  </section>
</template>
<script setup lang="ts">
import type { Metrics, Rate } from "../../lib/vision";
defineProps<{ data: Metrics }>();
const rows = [
  ["首选入围前四", "hit_at_four"], ["压缩组入围", "compressed_hit_at_four"],
  ["条件首选命中", "conditional_top1"], ["端到端首选命中", "end_to_end_top1"],
  ["可接受首选命中", "acceptable_top1"], ["必留漏选", "required_miss_rate"], ["无合格项时强推", "false_push_rate"],
] as const;
function mean(rate: Rate) {
  return rate.event_mean == null ? "—" : (rate.event_mean * 100).toFixed(1) + "% · " + rate.event_count + " 事件";
}
</script>
<style scoped>
th, td { text-align: left; padding: 6px 0; border-bottom: var(--line); font-variant-numeric: tabular-nums; }
</style>
