<template>
  <article class="lib-box lib-stack" :aria-label="active ? '已启用的模型' : '候选模型'">
    <header class="lib-row">
      <h2>{{ active ? "已启用" : "候选" }} · {{ sources[run.branch] }}</h2>
      <span class="lib-muted">模型 {{ run.model_key.slice(0,12) }}</span>
      <span v-if="run.update_available" class="lib-warning">有新样本，可重新训练</span>
      <span v-if="!active" class="lib-tail" :class="canEnable ? 'lib-good' : 'lib-muted'">
        {{ !run.current ? "对照已变化" : !run.test ? "待独立测试" : canEnable ? "可手动启用" : "暂不能启用" }}
      </span>
    </header>
    <dl class="lib-metrics">
      <div><dt>训练事件</dt><dd>{{ run.stats.events }}</dd></div>
      <div><dt>有效比较</dt><dd>{{ run.stats.pairs }} 对</dd></div>
      <div><dt>特征缺失</dt><dd>{{ run.stats.missing_pairs }} 对</dd></div>
      <div><dt>正则系数 λ</dt><dd>{{ run.lambda }}</dd></div>
      <div><dt>开发集缺特征</dt><dd>{{ run.dev_missing }} 组</dd></div>
      <div><dt>开发集误差</dt><dd>{{ percent(run.dev_error) }}</dd></div>
    </dl>
    <details>
      <summary>查看模型与报告摘要</summary>
      <div class="lib-text">
        <p>主对照 · {{ sources[run.baseline as Source] || run.baseline }}</p>
        <p>模型 · {{ run.model_key }}</p>
        <p>报告 · {{ run.report_digest }}</p>
      </div>
    </details>
    <details :open="!run.test">
      <summary>开发集报告</summary>
      <PersonalReport title="开发集 · 参数选择" :data="run.dev" />
    </details>
    <PersonalReport v-if="run.test" title="一次性独立测试" :data="run.test" test />
    <p v-if="run.reason" class="lib-warning">{{ run.reason }}</p>
    <slot :can-enable="canEnable" />
  </article>
</template>

<script setup lang="ts">
import { computed } from "vue";
import { percent, sources, type PersonalRun, type Source } from "../../lib/personal";
import PersonalReport from "./PersonalReport.vue";

const props = defineProps<{ run: PersonalRun; active?: boolean }>();
const canEnable = computed(() => !!(props.run.current && props.run.eligible && props.run.test?.eligible
  && props.run.model_key && props.run.report_digest));
</script>

<style scoped>
summary { margin-bottom: 6px; }
</style>
