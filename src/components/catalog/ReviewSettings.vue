<template>
  <section class="lib-box lib-stack" aria-label="DeepSeek 设置">
    <div class="lib-row">
      <h2>{{ status.model }} · {{ status.configured ? (status.enabled ? "已开启" : "已关闭") : "尚未连接" }}</h2>
      <small v-if="status.configured" class="lib-muted">凭据版本 {{ status.revision.slice(0, 8) }}</small>
      <button class="lib-tail" :aria-expanded="open" @click="open = !open">{{ open ? "收起设置" : "设置与限额" }}</button>
    </div>
    <dl class="lib-metrics">
      <div><dt>本批上限</dt><dd>{{ money(status.batch_micro) }}</dd></div>
      <div><dt>今日可用</dt><dd>{{ money(status.remaining_micro) }}</dd></div>
      <div><dt>剩余请求</dt><dd>{{ status.remaining_calls }} / {{ status.day_calls }}</dd></div>
      <div><dt>今日已计估算</dt><dd>{{ money(status.used_micro) }}</dd></div>
      <div><dt>已预留</dt><dd>{{ money(status.reserved_micro) }}</dd></div>
      <div><dt>跨日待核对</dt><dd :class="{ 'lib-warning': status.unknown_micro }">{{ money(status.unknown_micro) }}</dd></div>
    </dl>
    <small class="lib-muted">今日已用 {{ status.used_calls }} 次，预留 {{ status.reserved_calls }} 次。每日上限 {{ money(status.day_micro) }}，按北京时间计日，仅约束本库，实际费用以服务商账单为准。<span v-if="status.price_rev">计价版本 {{ status.price_rev }}。</span></small>
    <p v-if="status.note" class="lib-warning">{{ status.note }}</p>
    <div v-if="status.cleanup_pending" class="lib-row lib-warning">
      旧凭据已停用，系统凭据仍待清理。
      <button :disabled="busy" @click="update('cleanup')">重试清理凭据</button>
    </div>
    <template v-if="open">
      <p class="lib-muted">仅使用 DeepSeek 官方 API。经确认的图片可能由服务商保存、用于训练并计费。
        请核对账号设置与<a :href="policyLink" target="_blank" rel="noopener noreferrer">隐私政策</a>。
        在系统凭据框中，用户名填 DeepSeek，密码填专用 API Key。连接后请保存限额，再开启复评。更换或断开会停止待发任务，无法收回已发送的图片。</p>
      <div class="lib-row">
        <button :disabled="busy" @click="update('connect')">{{ status.configured ? "更换凭据" : "连接 DeepSeek" }}</button>
        <template v-if="status.configured">
          <button v-if="!status.enabled" :disabled="busy || !status.day_calls || !status.batch_micro || !status.day_micro" @click="update('enable')">开启复评</button>
          <button v-else :disabled="busy" @click="update('disable')">关闭复评</button>
          <button :disabled="busy" @click="ask = 'disconnect'">断开并删除凭据…</button>
        </template>
        <button class="lib-tail" :disabled="busy" @click="ask = 'clear'">清除复评缓存…</button>
      </div>
      <div v-if="ask" class="lib-row lib-warning">
        {{ ask === "disconnect" ? "断开后重新使用需再次录入凭据。" : "清除当前库的云端建议和映射，费用及曝光历史保留。" }}
        <button :disabled="busy" @click="update(ask)">确认{{ ask === 'disconnect' ? "断开" : "清除缓存" }}</button>
        <button @click="ask = null">取消</button>
      </div>
      <form class="lib-row" @submit.prevent="save">
        <label>每批上限（元）<input v-model="batch" inputmode="decimal" :disabled="busy"></label>
        <label>每日上限（元）<input v-model="day" inputmode="decimal" :disabled="busy"></label>
        <label>每日请求次数<input v-model="calls" inputmode="numeric" :disabled="busy"></label>
        <button type="submit" :disabled="busy || invalid">保存限额</button>
      </form>
      <small v-if="invalid" class="lib-warning">请填写正数，最多六位小数。每批和每天最多 1000 元，每日最多 100000 次。批次限额不可超过每日限额，请求次数须为正整数。</small>
    </template>
  </section>
</template>

<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { micros, money, policyLink, type ConfigAction, type ReviewStatus } from "../../lib/review";

const props = defineProps<{ status: ReviewStatus; busy: boolean }>();
const emit = defineEmits<{ configure: [update: ConfigAction, args?: Record<string, number>] }>();
const open = ref(!props.status.configured);
const ask = ref<"disconnect" | "clear" | null>(null);
const batch = ref(""), day = ref(""), calls = ref("");
watch([() => props.status.batch_micro, () => props.status.day_micro, () => props.status.day_calls], ([b, d, n]) => {
  batch.value = String(b ? b / 1_000_000 : 1);
  day.value = String(d ? d / 1_000_000 : 5);
  calls.value = String(n || 100);
}, { immediate:true });
const invalid = computed(() => micros(batch.value) <= 0 || micros(day.value) < micros(batch.value)
  || micros(day.value) > 1_000_000_000 || !/^[1-9]\d{0,5}$/.test(calls.value) || Number(calls.value) > 100000);
function update(action: ConfigAction) {
  ask.value = null;
  emit("configure", action);
}
function save() {
  if (!invalid.value && !props.busy) emit("configure", "limits", {
    batch_micro: micros(batch.value), day_micro: micros(day.value), day_calls: Number(calls.value),
  });
}
</script>

<style scoped>
input { width: 110px; margin-left: 6px; }
a { color: var(--accent); text-decoration: underline; }
label { display: inline-flex; align-items: center; }
.lib-metrics { grid-template-columns: repeat(auto-fit, minmax(128px, 1fr)); }
</style>
