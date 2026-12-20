<template>
  <div ref="sheet" class="lib-sheet lib-stack review-sheet">
    <header class="lib-row">
      <h1>DeepSeek 视觉复评</h1>
      <button class="lib-tail" @click="leave">{{setupOnly ? "返回浏览照片" : "返回相似与评分"}}</button>
    </header>
    <p v-if="setupOnly" class="lib-muted">在这里连接账号并用合成图核对接口，不显示个人照片或排序。准备好后可在「相似与评分」中选择候选。</p>
    <p v-else class="lib-muted">默认只比较封面，可另选动态照片中的瞬间。只发送预演确认的 JPEG，不发原件、视频、音轨或文件名。结果仅作建议，不会自动精选、删除、发布或训练。离开此页会撤销未发送的授权。</p>
    <p v-if="error" role="alert" class="lib-warning">{{ error }}</p>
    <p v-if="task" role="status" class="lib-muted">
      {{ task === "review_advance" ? "正在处理当前组，其他请求仍待手动发送。" : task === "review_preview" ? "正在本机准备送审图片…" : "正在核对本机状态…" }}
      <button v-if="task === 'review_preview'" @click="abandon">停止预演</button>
    </p>
    <template v-if="status">
      <ReviewPreview v-if="plan" :key="plan.plan_id" :plan="plan" :status="status" :pilot="pilot"
        :busy="busy" @cancel="abandon" @confirm="confirm" @remove-frame="removeFrame" />
      <template v-else-if="!active">
        <ReviewSettings :status="status" :busy="busy" @configure="configure" />
        <ReviewPilot :key="status.revision" :status="status" :busy="busy" @preview="test => preview([], test)" @verify="verify" />
        <section v-if="!setupOnly" class="lib-box lib-stack" aria-label="准备复评">
          <div class="lib-row">
            <h2>{{ source.semantic ? "本地 AI 入围" : source.selected.length ? "跨页勾选" : "当前页候选" }}</h2>
            <span>{{ filters[source.query.filter] }}</span>
            <span v-if="source.selected.length">已勾选 {{ source.selected.length }} 项</span>
            <span class="lib-tail">{{ rows.length }} 组 · {{ itemCount }} 项</span>
          </div>
          <div v-if="source.selected.length" class="lib-row">
            <button v-if="source.selected.length > 1" :disabled="busy" :aria-pressed="manual" @click="manual = true; index = 0">按勾选顺序分组</button>
            <button v-if="source.selected.length > 1" :disabled="busy" :aria-pressed="!manual" @click="manual = false; index = 0">
              {{ source.semantic ? "初筛候选分组" : "按原组取候选" }}
            </button>
            <button class="lib-tail" :disabled="busy || stale" @click="exclude(true)">禁止勾选项外发</button>
            <button :disabled="busy || stale" @click="allow = true">解除外发排除…</button>
          </div>
          <div v-if="allow" class="lib-row lib-warning">
            确认解除勾选 {{ source.selected.length }} 项的排除标记？解除后仍需逐批授权。
            <button :disabled="busy || stale" @click="allow = false; exclude(false)">确认解除</button>
            <button @click="allow = false">取消</button>
          </div>
          <p v-if="stale" class="lib-warning">图库已更新，请返回并重新核对勾选和分组。</p>
          <p v-if="manual" class="lib-muted">按勾选顺序每 2–4 张一组，包含未入围的勾选项。各组独立比较，不改变图库分组。</p>
          <p v-else class="lib-muted">每组取已入围的 2–4 张。{{ source.groups.length - rows.length }} 个组缺少可比较的候选，留在本机。</p>
          <small class="lib-muted">静图支持 JPEG 和非动画 PNG。HEIC 仅试验性支持配对 MOV，方向或色彩无法核验时留在本机。已排除、缺件、剔除、单独 RAW 或视频等不可外发。</small>
          <p v-if="!status.can_send" class="lib-warning">个人照片发送尚未开放，请先核对凭据、开关、预算和试点账单。可先在本机预演。</p>
          <template v-if="rows.length">
            <div class="lib-row">
              <button :disabled="busy" @click="applyMode('send')">本批全部允许请求</button>
              <button :disabled="busy" @click="applyMode('cache_only')">本批仅用缓存</button>
              <button :disabled="busy" @click="applyMode('local_only')">本批留在本机</button>
            </div>
            <section v-if="visible.some(row => row.motion.length)" class="frame-guide">
              <div class="lib-row">
                <strong>动态附帧 · 试验性</strong>
                <span>本批已选 {{ frameCount }} 帧</span>
                <button v-if="frameCount" class="lib-tail" :disabled="busy" @click="coversOnly">本批改为仅封面</button>
              </div>
              <p class="lib-muted">每项可勾选视频约 25% 和 75% 处的画面。实际时间、画面和额外费用在预演中核对。同封面不同视频时，请分别勾选附帧。</p>
              <p v-if="error && frameCount" class="lib-warning">预演未完成。可取消有关附帧后重新预演，或将无法处理的组移出本批。</p>
            </section>
            <div v-for="r in visible" :key="r.number" class="lib-row member-list">
              <label><input v-model="r.included" type="checkbox" :disabled="busy">第 {{ r.number }} 组加入本批</label>
              <div class="names">{{ r.names.join(" · ") }}</div>
              <select :value="r.group.mode" :aria-label="'第 ' + r.number + ' 组处理方式'" :disabled="busy || !r.included"
                @change="setMode(r, ($event.target as HTMLSelectElement).value as ReviewMode)">
                <option v-for="(text, id) in modes" :key="id" :value="id">{{ text }}</option>
              </select>
              <label><input v-model="r.group.refresh" :disabled="busy || !r.included || r.group.mode !== 'send'" type="checkbox">强制刷新</label>
              <div v-for="item in r.motion" :key="item.asset_id" class="lib-row frame-choice">
                <span class="names">{{ item.index + 1 }} · {{ item.name }}</span>
                <label v-for="slot in frameSlots" :key="slot">
                  <input v-model="r.group.frames" type="checkbox" :value="{ asset_id: item.asset_id, slot }"
                    :aria-label="`第 ${r.number} 组第 ${item.index+1} 项 ${item.name} 附帧 ${slot}`"
                    :disabled="busy || !r.included || stale">附帧 {{ slot }}（约 {{ slot === 1 ? 25 : 75 }}%）
                </label>
              </div>
            </div>
            <p v-if="included.some(r => r.group.refresh)" class="lib-warning">强制刷新将跳过已有结果，可能重复计费。</p>
            <div class="lib-row">
              <button :disabled="busy || index === 0" @click="index--">上一批</button>
              <span>{{ index + 1 }} / {{ Math.ceil(rows.length / 8) }}</span>
              <button :disabled="busy || (index + 1) * 8 >= rows.length" @click="index++">下一批</button>
              <button class="lib-tail lib-primary" :disabled="busy || stale || !included.length" @click="preview(included.map(r => r.group))">预演本批 {{ included.length }} 组</button>
            </div>
            <small class="lib-muted">每批最多 8 组，可取消勾选不可处理的组。预演仅在本机处理，确认只授权当前批次，下一批须重新预演。</small>
          </template>
          <p v-else class="lib-muted">暂无可比较的组。请返回勾选至少两张照片，或完成本地分析。</p>
        </section>
      </template>
      <ReviewJobs v-if="!plan" :status="status" :busy="busy" :setup-only="setupOnly" :plan-id="active?.id" :expires="active?.expires"
        :sending="sending" :stopping="stopping" @reload="reload" @advance="advance" @cancel="cancel" @reconcile="reconcile" />
    </template>
    <button v-else-if="!task" :disabled="busy" @click="reset">重新读取复评状态</button>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { filters } from "../../lib/catalog";
import { candidateRows, manualRows, modes, type FrameChoice, type ReviewMode, type ReviewRow, type ReviewSource } from "../../lib/review";
import { useReviewSession } from "../../lib/reviewSession";
import ReviewSettings from "./ReviewSettings.vue";
import ReviewPreview from "./ReviewPreview.vue";
import ReviewJobs from "./ReviewJobs.vue";
import ReviewPilot from "./ReviewPilot.vue";
const props = defineProps<{ source: ReviewSource; setupOnly?: boolean }>();
const emit = defineEmits<{ back: [] }>();
const { status, plan, pilot, active, task, busy, error, sending, stopping, preview, confirm, advance, cancel,
  reload, reset, configure, reconcile, verify, exclude, dispose, abandon } = useReviewSession(props.source);
const sheet = ref<HTMLElement>();
const manual = ref(!props.source.semantic && props.source.selected.length > 1);
const choices = ref(manualRows(props.source.selected));
const ranked = ref(candidateRows(props.source.groups));
const rows = computed(() => manual.value ? choices.value : ranked.value);
const itemCount = computed(() => rows.value.reduce((total, r) => total + r.group.selected.length, 0));
const stale = computed(() => status.value?.seq !== props.source.seq);
const index = ref(0);
const allow = ref(false);
const visible = computed(() => rows.value.slice(index.value * 8, index.value * 8 + 8));
const included = computed(() => visible.value.filter(row => row.included));
const frameSlots = [1, 2] as const;
const frameCount = computed(() => included.value.reduce((n, r) => n + r.group.frames.length, 0));
function coversOnly() {
  for (const row of visible.value) row.group.frames = [];
}
function removeFrame(choice: FrameChoice) {
  if (busy.value || !plan.value) return;
  abandon();
  for (const r of included.value) {
    r.group.frames = r.group.frames.filter(f => f.asset_id !== choice.asset_id || f.slot !== choice.slot);
  }
}
function setMode(row: ReviewRow, mode: ReviewMode) {
  row.group.mode = mode;
  if (mode !== "send") row.group.refresh = false;
}
function applyMode(mode: ReviewMode) {
  included.value.forEach(r => setMode(r,mode));
}
watch([plan, () => active.value?.id, error], () => {
  void nextTick(() => sheet.value?.scrollIntoView());
});
function leave() {
  dispose();
  emit("back");
}
</script>

<style scoped>
.review-sheet { max-width: 1100px; width: calc(100% - 32px); }
.member-list { border-top: var(--line); padding-top: 12px; }
.frame-guide, .frame-choice { padding: 10px 12px; border-radius: 8px; background: var(--bg-card); }
.frame-choice { flex: 1 0 100%; }
.frame-choice label { white-space: nowrap; }
.frame-guide p { margin-top: 4px; }
.names { flex: 1 1 290px; }
@media (max-width:640px) {
  .review-sheet { width: calc(100% - 16px); }
  .names { flex-basis: 100%; }
}
</style>
