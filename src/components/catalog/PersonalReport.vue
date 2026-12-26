<template>
  <section class="lib-stack" :aria-label="title">
    <h2>{{ title }}</h2>
    <p>{{ data.personal.events }} 个事件 · {{ data.personal.groups }} 组 · 无合格项 {{ data.personal.no_qualified }} 组</p>
    <div class="lib-table">
      <table>
        <thead><tr><th>同批事件</th><th v-for="[, label] in arms" :key="label">{{ label }}</th></tr></thead>
        <tbody>
          <tr v-for="[key, label] in measures" :key="key">
            <td>{{ label }}</td>
            <td v-for="[arm] in arms" :key="arm">{{ rate(data[arm][key]) }}</td>
          </tr>
          <tr v-for="[key, label] in counts" :key="key">
            <td>{{ label }}</td>
            <td v-for="[arm] in arms" :key="arm">{{ data[arm][key] }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <small class="lib-muted">每格列出分子 / 分母和事件平均值。条件命中只看人选入围且有有效结果的组。端到端命中包含全部有首选的组。</small>
    <details v-if="cases.length">
      <summary>核对必留遗漏与全组漏失 · {{ cases.length }} 条匿名记录</summary>
      <small class="lib-muted">组号按本次冻结清单编号。同一组可在多条排序路径中出现。全组漏失指没有匹配到算法组。</small>
      <div class="lib-table">
        <table>
          <thead><tr><th>真实组</th><th>路径</th><th>必留遗漏</th><th>分组与候选</th></tr></thead>
          <tbody>
            <tr v-for="item in cases" :key="item.label + item.index">
              <td>第 {{ item.reference }} 组</td>
              <td>{{ item.label }}</td>
              <td>{{ item.missed }}{{ item.all ? " · 必留均落选" : "" }}</td>
              <td>{{ item.notes }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </details>
    <div>
      <p v-for="[key, label] in intervals" :key="key">
        {{ label }} · {{ data[key].events }} 个独立事件 · {{ difference(data[key]) }}
      </p>
      <p v-if="data.vs_technical">语义相对同样本技术修正 · {{ difference(data.vs_technical) }}</p>
      <small class="lib-muted">差值以百分点表示，按事件成对重采样 2,000 次。区间越过零时，尚不能确认提升。</small>
    </div>
    <p v-if="!test" class="lib-muted">仅用于选择参数，开发集的成绩不能用于启用排序。</p>
    <template v-else>
      <p>首选样本 · {{ gap(data.missing_events, data.missing_groups) }}。压缩组 · {{ gap(data.missing_compressed_events, data.missing_compressed_groups) }}。</p>
      <p v-if="data.eligible" class="lib-good">这次独立评估通过。是否能启用还取决于候选与报告当前是否有效。</p>
      <p v-for="reason in data.reasons" :key="reason" class="lib-warning">{{ reason }}</p>
    </template>
  </section>
</template>

<script setup lang="ts">
import { computed } from "vue";
import { gap, percent, type Interval, type PersonalReport } from "../../lib/personal";
import type { Rate } from "../../lib/vision";

const props = defineProps<{ data: PersonalReport; title: string; test?: boolean }>();
const arms = [["fixed", "固定规则"], ["current", "冻结时排序"], ["personal", "个人候选"]] as const;
// Show only bounded group ordinals and counts. Older reports omit shortlist
// coverage, which cannot be inferred from the first choice or the overlap.
const cases = computed(() => arms.flatMap(([arm, label]) => {
  const metrics = props.data[arm];
  return (metrics.details ?? []).flatMap((row, index) => {
    const missed = Number.isSafeInteger(row.required_missed) && row.required_missed >= 0 ? row.required_missed : null;
    if (!(missed && missed > 0) && !row.all_required_missed && row.algorithm !== null && !row.none_shortlisted) return [];
    const notes = [
      row.algorithm === null && "全组漏失", row.none_shortlisted && "全组均未入围",
      row.split && "拆组", row.merged && "误合并", row.hit === false && "首选落选",
    ];
    return [{ label, index, reference: Number.isSafeInteger(row.reference) && row.reference > 0
      && row.reference <= metrics.groups ? row.reference : index + 1,
      missed: missed == null ? "—" : missed + " 项", all: row.all_required_missed,
      notes: notes.filter(Boolean).join(" · ") || "—" }];
  });
}));
const measures = [
  ["end_to_end_top1", "端到端首选命中"], ["conditional_top1", "条件首选命中"],
  ["hit_at_four", "首选入围前四"], ["compressed_hit_at_four", "压缩组首选入围"],
  ["required_miss_rate", "必留漏选"], ["acceptable_top1", "可接受首选命中"], ["false_push_rate", "无合格项时强推"],
  ["unavailable_rate", "没有推荐"], ["fallback_rate", "回退"],
] as const;
const counts = [
  ["all_required_missed", "整组必留均落选"], ["unavoidable_required_misses", "四个位置至少漏选"],
  ["skipped", "无法判断"], ["unscored", "未评分"], ["split", "拆组"], ["merged", "误合并"], ["missing", "整组缺失"],
] as const;
const intervals = [
  ["paired", "首选命中变化（对冻结排序）"], ["vs_fixed", "首选命中变化（对固定规则）"],
  ["coverage", "压缩组入围变化（对冻结排序）"], ["coverage_vs_fixed", "压缩组入围变化（对固定规则）"],
] as const;
function rate(r: Rate) {
  return r.hits + " / " + r.total + " · " + percent(r.event_mean);
}
function points(value: number) {
  return (value > 0 ? "+" : "") + (value * 100).toFixed(2);
}
function difference({ gain, lower, upper }: Interval) {
  if (gain == null || lower == null || upper == null) return "暂无配对结果";
  return points(gain) + "（95% 区间 " + points(lower) + " 至 " + points(upper) + "）";
}
</script>

<style scoped>
table { font-variant-numeric: tabular-nums; white-space: nowrap; }
details .lib-table { margin-top: 6px; }
</style>
