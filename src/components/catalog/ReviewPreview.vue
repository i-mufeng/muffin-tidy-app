<template>
  <section class="lib-box lib-stack" aria-label="确认复评">
    <div class="lib-row">
      <h2>核对本批 · {{ plan.groups.length }} 组</h2>
      <span class="lib-muted">{{ plan.model }} · 每组最多输出 768 token</span>
      <button class="lib-tail" @click="emit('cancel')">撤销预演</button>
    </div>
    <p v-if="pilot" class="lib-good">接口试点 · 仅含 {{ pilots[pilot] }}，不使用个人照片。</p>
    <dl class="lib-metrics">
      <div><dt>将发送的封面</dt><dd>{{ sending }} 张</dd></div>
      <div><dt>最多请求</dt><dd>{{ plan.calls }} 次</dd></div>
      <div><dt>预算预留</dt><dd>{{ money(plan.reserve_micro) }}</dd></div>
      <div><dt>今日可用</dt><dd>{{ money(status.remaining_micro) }}</dd></div>
      <div><dt>剩余请求</dt><dd>{{ status.remaining_calls }} 次</dd></div>
    </dl>
    <p class="lib-muted">下方为实际送审 JPEG，仅比较每组内部的静态封面。点击图片可放大。
      标签顺序由本机分配，原名和本地排名只在本机显示。{{ reviewTime(plan.expires_at) }} 失效。</p>
    <section v-for="(g, i) in plan.groups" :key="g.request_id" class="lib-stack preview-group">
      <div class="lib-row">
        <strong>第 {{ i + 1 }} 组 · {{ g.mode === 'send' ? '将请求' : modes[g.mode] }}</strong>
        <span>{{ g.pictures.length }} 张 · {{ money(g.reserve_micro) }}</span>
        <span v-if="g.cached_at" class="lib-good">缓存于 {{ reviewTime(g.cached_at) }}</span>
        <span v-if="g.mode === 'send' && g.refresh && !pilot && !g.note" class="lib-warning">强制刷新，可能重复计费</span>
        <span v-if="g.note" class="lib-warning">{{ g.note }}</span>
      </div>
      <div class="pictures">
        <figure v-for="image in g.pictures" :key="image.label">
          <button :aria-label="'放大第 ' + (i+1) + ' 组 ' + image.label" :disabled="!valid(image)" @click="zoom(image)">
            <img v-if="previewUrl(image.url)" :src="previewUrl(image.url)" :alt="image.label + ' 的送审封面'"
              draggable="false" @contextmenu.prevent @load="loaded.add(image.url)" @error="failed.add(image.url)">
            <span v-else class="lib-error">预览不可用</span>
          </button>
          <figcaption>
            <strong>{{ image.label }}</strong> · {{ image.name }}
            <span v-if="image.local_rank" class="lib-muted"> · 本地第 {{ image.local_rank }}</span>
            <p class="lib-muted">{{ image.width }} × {{ image.height }} · {{ sizeText(image.bytes) }}</p>
          </figcaption>
        </figure>
      </div>
    </section>
    <p v-if="reason" role="alert" class="lib-warning">{{ reason }}</p>
    <template v-if="plan.calls">
      <p class="lib-warning">发送至 DeepSeek 官方服务，可能计费、保存或用于训练。已移除元数据，画面中的人脸、文字和地标仍可辨识。
        请核对<a :href="policyLink" target="_blank" rel="noopener noreferrer">隐私政策</a>及账号设置。发送后无法收回。</p>
      <label><input v-model="consent" type="checkbox" :disabled="busy || !!reason">已核对本次发送的图片、费用和用途，同意向 DeepSeek 发送本批封面</label>
    </template>
    <div class="lib-row">
      <button class="lib-primary" :disabled="busy || !!reason || (!!plan.calls && !consent)" @click="emit('confirm')">
        {{ plan.calls ? "确认授权 " + sending + " 张并预留费用" : "确认仅在本机处理" }}
      </button>
      <span class="lib-muted">{{ plan.calls ? "此步不发网，确认后需逐组手动发送。" : "本批不产生网络请求。" }}</span>
    </div>
    <dialog ref="modal" aria-label="检查送审封面" @close="large = undefined">
      <template v-if="large">
        <div class="lib-row"><strong>{{ large.label }} · {{ large.name }}</strong>
          <button class="lib-tail" @click="modal?.close()">关闭大图</button>
        </div>
        <img :src="previewUrl(large.url)" alt="放大后的送审封面" draggable="false" @contextmenu.prevent>
      </template>
    </dialog>
  </section>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, shallowRef } from "vue";
import { sizeText } from "../../lib/catalog";
import { modes, money, pilots, policyLink, previewUrl, reviewTime,
  type ReviewPicture, type ReviewPilot, type ReviewPlan, type ReviewStatus } from "../../lib/review";

const props = defineProps<{ plan: ReviewPlan; status: ReviewStatus; busy: boolean; pilot?: ReviewPilot }>();
const emit = defineEmits<{ confirm: []; cancel: [] }>();
const loaded = ref(new Set<string>()), failed = ref(new Set<string>());
const large = shallowRef<ReviewPicture>();
const modal = ref<HTMLDialogElement>();
const consent = ref(false);
const remote = computed(() => props.plan.groups.filter(g => g.mode === "send"));
const sending = computed(() => remote.value.reduce((n, g) => n + g.pictures.length, 0));
function valid(image: ReviewPicture) {
  return loaded.value.has(image.url) && !failed.value.has(image.url);
}
const reason = computed(() => {
  const { plan, status } = props;
  if (!plan.groups.length || plan.groups.length > 8 || remote.value.length !== plan.calls ||
      remote.value.some(g => g.pictures.length < 2 || g.pictures.length > 4))
    return "预演清单不完整，请撤销后重新准备。";
  const pictures = remote.value.flatMap(g => g.pictures);
  if (pictures.some(p => !previewUrl(p.url) || failed.value.has(p.url))) return "成品加载失败，请撤销后重新预演。";
  if (pictures.some(p => !valid(p))) return "请等待全部送审封面加载完成。";
  if (plan.calls && (!status.configured || !status.enabled || (!props.pilot && !status.can_send)))
    return "尚未获准发送。请返回核对凭据、开关、限额和接口试点。";
  if (plan.reserve_micro > status.batch_micro || plan.reserve_micro > status.remaining_micro || plan.calls > status.remaining_calls)
    return "本批超出可用预算或次数，请减少发送组数或调整限额。";
  return "";
});
async function zoom(image: ReviewPicture) {
  large.value = image;
  await nextTick();
  modal.value?.showModal();
}
</script>

<style scoped>
.preview-group { border-top: var(--line); padding-top: 14px; }
.pictures { display: grid; grid-template-columns: repeat(auto-fit,minmax(min(100%,210px),1fr)); gap: 12px; }
figure { min-width: 0; margin: 0; }
figure button { width: 100%; height: 190px; padding: 0; overflow: hidden; cursor: zoom-in; }
figure img { width: 100%; height: 100%; object-fit: contain; }
figcaption { padding-top: 5px; }
dialog { margin: auto; padding: 14px; border-radius: 12px; border: var(--line); background: var(--bg-panel); color: inherit; }
dialog::backdrop { background: rgb(0 0 0 / 78%); }
dialog img { margin-top: 10px; width: 100%; max-height: 80vh; object-fit: contain; }
a { color: var(--accent); text-decoration: underline; }
</style>
