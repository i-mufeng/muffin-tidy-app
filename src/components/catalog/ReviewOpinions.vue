<template>
  <p v-if="!validCloud" class="lib-warning">本次标签不完整，无法比较。保留本地结果。</p>
  <template v-else>
    <p class="lib-good">
      <span v-if="local">本地首选 · {{ local }}　</span>
      云端建议 · {{ order.join(" › ") }}
      <span v-if="local"> · {{ local === order[0] ? "与本地首选一致" : "与本地首选不同" }}</span>
    </p>
    <p v-if="shadow">模拟融合 · {{ shadow.order.join(" › ") }} · 第二意见，不改变本地排序、固定代表图或决定。</p>
    <small v-if="shadow" class="lib-muted">按同一组候选的名次计算，本地 65%、云端 35%，同分保留本地顺序。
      {{ shadow.order.map((id, i) => id + " " + shadow!.scores[i].toFixed(3)).join(" · ") }}
    </small>
    <small v-else class="lib-muted">{{ fallback }}</small>
    <slot />
  </template>
</template>

<script setup lang="ts">
import { computed } from "vue";
import type { ReviewJob } from "../../lib/review";

const props = defineProps<{ job: ReviewJob }>();
const order = computed(() => props.job.result?.order ?? []);
const labels = computed(() => props.job.labels?.map(item => item.label) ?? []);
function complete(ids: string[]) {
  const expected = labels.value;
  return expected.length >= 2 && expected.length <= 4 && ids.length === expected.length
    && new Set(expected).size === expected.length && new Set(ids).size === expected.length
    && ids.every(id => expected.includes(id) && /^[A-D]$/.test(id));
}
const validCloud = computed(() => complete(order.value));
const local = computed(() => {
  const { labels, fusion } = props.job;
  if (!fusion) return labels?.find(i => i.local_rank === 1)?.label;
  return fusion.local && order.value.includes(fusion.local) ? fusion.local : null;
});
// The renderer displays the native result only for the exact label set. It
// never combines a previous response with the current view, or computes ranks.
const shadow = computed(() => {
  const { fusion: f, scope } = props.job;
  return f && f.reason === "shadow" && scope === "cover_only" && order.value.length >= 3
    && validCloud.value && local.value && f.cloud === order.value[0] && complete(f.order)
    && f.fused === f.order[0] && f.scores.length === f.order.length
    && f.scores.every(score => Number.isFinite(score) && score >= 0 && score <= 1) ? f : null;
});
const fallback = computed(() => {
  if (props.job.scope === "with_frames") return "动态附帧结果独立展示，不参与静态融合。";
  if (order.value.length === 2) return "两项只并列比较，不计算融合排名。";
  switch (props.job.fusion?.reason) {
    case "unscored": return "本地评分不完整，无法融合。保留本地顺序。";
    case "abstain": return "云端弃权，保留本地顺序。";
    case "invalid": return "组员或排序证据不一致，无法融合。保留本地顺序。";
    default: return "未取得同版本完整排序，保留本地顺序。";
  }
});
</script>
