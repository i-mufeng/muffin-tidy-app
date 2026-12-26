<template>
  <section class="lib-box lib-stack" aria-label="复评任务">
    <div class="lib-row">
      <h2>本机复评记录</h2>
      <span>近期已发 {{ sent }} 组 · 等待 {{ waiting }} 组 · 结果不明 {{ unknown }} 组 · 待核账 {{ status.unknown.length }} 笔</span>
      <button class="lib-tail" :disabled="busy" @click="emit('reload')">刷新记录</button>
      <button v-if="planId" :disabled="stopping.has('*')" @click="emit('cancel')">撤销整批</button>
    </div>
    <p v-if="planId" class="lib-warning">
      {{ expires ? "授权至 " + reviewTime(expires) + "。" : "" }}
      只发送点击的组，其他组不会自动发送。离开将撤销未发授权。撤销已发出的组会同时停止本批余下请求。已发送的图片无法收回，且可能计费。
      <span v-if="jobs.some(j => j.plan_id === planId && j.scope === 'with_frames')">若要更改附帧，请在发送前撤销授权，再重新选帧并预演。</span>
    </p>
    <p v-if="!status.jobs.length" class="lib-muted">尚无复评记录。预演、浏览和刷新均不会发起请求。</p>
    <section v-for="job in jobs" :key="job.request_id" class="entry">
      <div class="lib-row">
        <strong>{{ job.plan_id === planId ? "当前批次" : job.plan_id.slice(0,8) }} · 第 {{ job.number }} 组</strong>
        <span :class="color(job.state)">{{ stateLabel(job) }}</span>
        <span v-if="job.scope" class="lib-muted">{{ job.scope === "with_frames" ? "封面与附帧" : "仅封面" }}</span>
        <span>{{ chargeLabel(job) }} {{ money(job.amount_micro) }}</span>
        <small v-if="job.budget_day" class="lib-muted">{{ job.budget_day }} · {{ status.model }}</small>
        <span v-if="job.input_tokens != null" class="lib-muted">输入 {{ job.input_tokens }} · 输出 {{ job.output_tokens }} token</span>
        <template v-if="job.plan_id === planId && ['reserved','sending','dispatching'].includes(job.state)">
          <button v-if="job.state === 'reserved'" class="lib-primary lib-tail"
            :disabled="busy || stopping.size > 0 || !!sending || jobs.some(j => j.state === 'sending')" @click="emit('advance', job)">发送第 {{ job.number }} 组</button>
          <button :disabled="stopping.has(job.request_id) || stopping.has('*')" @click="emit('cancel', job.request_id)">
            撤销第 {{ job.number }} 组
          </button>
        </template>
      </div>
      <p v-if="job.note" class="lib-warning">{{ job.note }}</p>
      <p v-if="!setupOnly && job.labels?.length" class="lib-muted">
        <span v-for="item in job.labels" :key="item.label">{{ item.label }} · <template v-if="item.selection_no">组内原第 {{ item.selection_no }} 项 · </template>{{ item.name }}{{ localFirst(job) === item.label ? "（本地首选）" : "" }}<span
          v-for="frame in item.frames" :key="frame.slot"> · 附帧 {{ frame.slot }}（{{ frameTime(frame) }}）</span>　</span>
      </p>
      <template v-if="!setupOnly && ['ranked','cached','abstained'].includes(job.state) && job.result">
        <p v-if="job.result.reason">模型弃权 · {{ abstain[job.result.reason] || "无法判断" }}。保留本地结果。</p>
        <template v-else-if="job.result.order?.length">
          <ReviewOpinions :job="job">
            <p v-for="item in job.result.evidence" :key="item.id">
              {{ item.id }} · {{ evidenceSource(job, item.id, item.view) }} · {{ item.tags.map(tag => tags[tag] || "无法判断").join("、") }}
            </p>
          </ReviewOpinions>
        </template>
      </template>
    </section>
    <section v-if="status.unknown.length" class="lib-stack lib-warning">
      <h2>请求可能已发送，费用待核对</h2>
      <p>待核对金额继续占用预算，不能自动重试。请查阅 DeepSeek 账单，填写本次实际扣款。核账只调整费用，不会重发。</p>
      <form v-for="charge in status.unknown" :key="charge.attempt_id" class="lib-row" @submit.prevent="reconcile(charge)">
        <strong v-if="charge.plan_id && charge.number && charge.budget_day" class="lib-text">
          {{ charge.budget_day }} · 批次 {{ charge.plan_id.slice(0,8) }} · 第 {{ charge.number }} 组
        </strong>
        <span class="lib-text">{{ charge.attempt_id }}</span>
        <span>占用 {{ money(charge.amount_micro) }}</span>
        <label>实际扣款（元）<input v-model="amounts[charge.attempt_id]" inputmode="decimal" :disabled="busy"></label>
        <button type="submit" :disabled="busy || micros(amounts[charge.attempt_id] || '') < 0">{{ micros(amounts[charge.attempt_id] || '') === 0 ? "确认未扣款" : "确认已核账" }}</button>
      </form>
    </section>
  </section>
</template>

<script setup lang="ts">
import { computed, reactive } from "vue";
import ReviewOpinions from "./ReviewOpinions.vue";
import { frameTime, money, micros, reviewTime, type ReviewCharge, type ReviewJob, type ReviewStatus } from "../../lib/review";
const props = defineProps<{
  status: ReviewStatus; busy: boolean; setupOnly?: boolean; planId?: string; expires?: number; sending?: string; stopping: Set<string>;
}>();
const emit = defineEmits<{
  advance: [job: ReviewJob]; cancel: [requestId?: string]; reload: [];
  reconcile: [charge: ReviewCharge, amount: number];
}>();
const states: Record<string,string> = {
  dispatching: "请求处理中", reserved: "已预留，等待手动发送", sending: "已交付，等待结果", ranked: "已返回建议",
  abstained: "模型弃权", cached: "已用缓存", local: "仅本地", unsent: "未发出",
  cancelled: "已撤销", stale: "已失效，请重新预演", invalid: "响应无效", discarded: "已丢弃迟到结果",
  unknown: "状态不明，待核对",
};
const abstain: Record<string,string> = {
  too_similar: "差别太小", insufficient_detail: "细节不足", not_comparable: "不适合比较",
};
const tags: Record<string,string> = {
  clear_subject: "主体清晰", occlusion: "存在遮挡", eyes_closed: "可能闭眼", natural_expression: "表情自然",
  framing: "构图", peak_moment: "关键瞬间", blur: "模糊", little_difference: "差异很小",
};
const jobs = computed(() => props.status.jobs.map(j =>
  props.sending === j.request_id && j.state === "reserved" ? { ...j, state: "dispatching" } : j
).sort((a,b) => {
  if (a.plan_id !== props.planId) return b.plan_id === props.planId ? 1 : 0;
  return b.plan_id === props.planId ? a.number - b.number : -1;
}));

const sent = computed(() => jobs.value.filter(j => ["sending","ranked","abstained","invalid","discarded"].includes(j.state)).length);
const unknown = computed(() => jobs.value.filter(j => j.state === "unknown").length);
const waiting = computed(() => jobs.value.filter(j => j.state === "reserved").length);
function localFirst(job: ReviewJob) {
  if (!job.result || !["ranked","cached","abstained"].includes(job.state)) return;
  if (!job.fusion) return job.labels?.find(item => item.local_rank === 1)?.label;
  // A ranked result has its own comparison. Abstentions have no cloud order.
  if (job.result.reason) return job.fusion.local;
}
function evidenceSource(job: ReviewJob, id: string, view: string) {
  if (view === "cover") return "封面";
  const frame = job.labels?.find(item => item.label === id)?.frames?.find(f => "f" + f.slot === view);
  return frame ? "附帧 " + frame.slot + "（" + frameTime(frame) + "）" : "画面未核对";
}
function stateLabel(job: ReviewJob) {
  if (job.state === "unknown" && job.charge_state === "settled") return "未得到结果，费用已核对";
  return states[job.state] || "需核对";
}
function chargeLabel(job: ReviewJob) {
  switch (job.charge_state) {
    case "released": return "已释放";
    case "unknown": return "待核账占用";
    case "settled": return job.state === "unknown" ? "已核对" : "已计估算";
    case "reserved": case "dispatching": return "预留";
    default: return job.state === "reserved" ? "预留" : "估算";
  }
}
function color(state: string) {
  if (["ranked", "cached"].includes(state)) return "lib-good";
  if (["unknown","invalid","discarded","unsent","stale"].includes(state)) return "lib-warning";
  return "lib-muted";
}
const amounts = reactive<Record<string,string>>({});
function reconcile(charge: ReviewCharge) {
  const amount = micros(amounts[charge.attempt_id] || "");
  if (amount >= 0 && !props.busy) emit("reconcile",charge,amount);
}
</script>

<style scoped>
.entry { border-top: var(--line); padding-top: 10px; display: grid; gap: 6px; }
input { width: 105px; margin-left: 6px; }
</style>
