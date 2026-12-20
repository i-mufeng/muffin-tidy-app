<template>
  <section class="lib-box lib-stack" aria-label="合成图试点">
    <div class="lib-row">
      <h2>接口试点 · {{ status.pilot?.verified ? "已核账" : "尚未验证" }}</h2>
      <span class="lib-muted">全程使用合成图</span>
      <button class="lib-tail" :aria-expanded="open" @click="open = !open">{{ open ? "收起试点" : "查看试点" }}</button>
    </div>
    <template v-if="open">
      <p class="lib-muted">使用个人照片前，先用三次独立请求核对模型响应、换序差异和账单。
        未配置时可以先看预演。每次发送都需要确认和可用预算。有效响应无法证明模型更符合你的偏好。</p>
      <div class="lib-row">
        <button v-for="(name,key) in pilots" :key="key" :disabled="busy || !!status.pilot?.[key] ||
          (key === 'four' && !status.pilot?.pair) || (key === 'reverse' && !status.pilot?.four)"
          @click="emit('preview',key)">{{ status.pilot?.[key] ? '已通过' : '预演' }} · {{ name }}</button>
      </div>
      <template v-if="status.pilot">
        <p>已请求 {{ status.pilot.requests }} 次 · 图片 {{ status.pilot.images }} 张 · 有效 {{ status.pilot.valid }} 次 ·
          {{ status.pilot.compared ? "换序首选变化 " + status.pilot.flips + " 次" : "暂无可比的换序首选" }} · 历史用量不明 {{ status.pilot.unknown }} 笔</p>
        <p>输入 {{ status.pilot.input_tokens }} · 输出 {{ status.pilot.output_tokens }} token · 估计 {{ money(status.pilot.estimated_micro) }}</p>
        <p v-if="status.pilot.verified && status.pilot.billed_micro != null">
          实际 {{ money(status.pilot.billed_micro) }} · 差额 {{ difference(status.pilot.billed_micro, status.pilot.estimated_micro) }}
        </p>
        <form v-else-if="status.pilot.pair && status.pilot.four && status.pilot.reverse && !status.unknown_micro" class="lib-row"
          @submit.prevent="verify">
          <label>试点实际总扣款（元）<input v-model="paid" inputmode="decimal" :disabled="busy"></label>
          <span v-if="micros(paid) >= 0">差额 {{ difference(micros(paid),status.pilot.estimated_micro) }}</span>
          <button :disabled="busy || micros(paid) < 0 || micros(paid) > 1_000_000_000" type="submit">确认试点账单</button>
        </form>
      </template>
    </template>
  </section>
</template>

<script setup lang="ts">
import { ref } from "vue";
import { money, micros, pilots, type ReviewPilot, type ReviewStatus } from "../../lib/review";
const props = defineProps<{status: ReviewStatus; busy: boolean}>();
const emit = defineEmits<{ preview: [pilot: ReviewPilot]; verify: [amount: number] }>();
const open = ref(!props.status.pilot?.verified);
const paid = ref("");
const difference = (billed: number, estimated: number) => (billed >= estimated ? "+" : "−") + money(Math.abs(billed - estimated));
function verify() {
  const amount = micros(paid.value);
  if (amount >= 0 && amount <= 1_000_000_000 && !props.busy) emit("verify",amount);
}
</script>

<style scoped>
input { width: 120px; margin-left: 8px; }
</style>
