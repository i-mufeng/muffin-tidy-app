<template>
  <section id="catalog-analysis" ref="screen" class="lib-screen">
    <AnalysisCompare v-if="pair" :pair="pair" :blind="blind" @back="closeCompare" @prefer="prefer" />
    <div v-show="!pair" class="lib-sheet lib-stack analysis">
      <header class="lib-stack">
        <div class="lib-row">
          <h1>相似与评分</h1>
          <span class="lib-muted">{{ filters[lib.view.filter] }} · 全部页面</span>
          <label class="lib-tail">
            本地计算
            <select :value="profile" :disabled="lib.busy" @change="changeProfile">
              <option value="cpu">CPU 规则</option>
              <option value="gpu">优先使用 GPU</option>
            </select>
          </label>
          <button :disabled="lib.busy" @click="refresh()">刷新建议</button>
          <button v-if="lib.cancellable" class="lib-primary" :disabled="lib.stopping" @click="lib.stop()">
            {{ lib.stopping ? "正在暂停…" : "暂停分析" }}
          </button>
          <button v-else class="lib-primary" :disabled="lib.busy || !result" @click="analyze">
            {{ result?.paused ? "继续分析" : "分析当前筛选" }}
          </button>
        </div>
        <div v-if="result" class="lib-row">
          <strong>{{ result.total }} 组</strong>
          <span>{{ result.analyzed }} 项有建议分 · {{ result.unavailable }} 项暂无评分</span>
          <span v-if="result.paused" class="lib-warning">已暂停，保留已完成的结果</span>
          <span class="lib-tail" :class="result.backend === 'cpu_fallback' ? 'lib-warning' : 'lib-muted'">
            {{ backends[result.backend] }} · {{ result.model_id || "本地规则" }}
          </span>
        </div>
        <p class="lib-muted">
          按设备、拍摄时间和画面相似度分组。缓存仅供参考，不能证明原件当前完好。
          建议不会改动原件、星级或筛选决定，也不会上传照片。回到「浏览照片」可按原顺序查看。
        </p>
      </header>

      <details v-if="evaluation" class="lib-box">
        <summary>偏好与盲评 · {{ evaluation.active ? "已启用个性化排序" : "使用规则排序" }}</summary>
        <div class="lib-stack experiment">
          <dl class="lib-metrics">
            <div><dt>全库偏好</dt><dd>{{ evaluation.preferences }} 对</dd></div>
            <div><dt>比较用时</dt><dd>{{ (evaluation.elapsed_ms / 1000).toFixed(1) }} 秒</dd></div>
            <div><dt>错误合组反馈</dt><dd>{{ evaluation.false_matches }} 次</dd></div>
            <div><dt>漏选反馈</dt><dd>{{ evaluation.missed_matches }} 次</dd></div>
          </dl>
          <p class="lib-muted">
            只使用明确选择的偏好。勾选盲评后再选照片，整次拍摄会留给评估。
            每对照片首次选择的用途固定。至少需要 3 个训练事件和 2 个盲评事件，且盲评命中数超过规则，才能启用个性化排序。
          </p>
          <dl v-if="evaluation.candidate_id" class="lib-metrics">
            <div><dt>训练事件</dt><dd>{{ evaluation.training_events }}</dd></div>
            <div><dt>留出事件</dt><dd>{{ evaluation.held_out_events }}</dd></div>
            <div><dt>规则命中</dt><dd>{{ evaluation.baseline_hits }} / {{ evaluation.comparisons }}</dd></div>
            <div><dt>偏好命中</dt><dd>{{ evaluation.model_hits }} / {{ evaluation.comparisons }}</dd></div>
          </dl>
          <p v-if="evaluation.candidate_id && !evaluation.eligible" class="lib-warning">样本不足、图库有变更或盲评没有提升，暂不能启用。可补充样本再评估。</p>
          <p v-if="evaluation.active" class="lib-muted">更新偏好或重新训练后会恢复规则排序，需再次评估并手动启用。</p>
          <div class="lib-row">
            <button :disabled="lib.busy || result?.paused || !evaluation.preferences" @click="train">训练并评估</button>
            <button :disabled="lib.busy || !evaluation.eligible || evaluation.active || !evaluation.candidate_id"
              @click="edit('activate', [], evaluation.candidate_id)">启用个性化排序</button>
            <button :disabled="lib.busy || !(evaluation.has_models || evaluation.candidate_id)" @click="edit('rollback', [])">回滚全部模型</button>
            <button class="lib-tail" :disabled="lib.busy" @click="clearing = true">清除分析缓存…</button>
          </div>
          <div v-if="clearing" class="lib-row lib-warning">
            清除全库所有模型和特征，保留偏好、人工分组、反馈与原决定。解码失败的项目可重新分析。
            <button :disabled="lib.busy" @click="clearing = false">保留缓存</button>
            <button :disabled="lib.busy" @click="edit('clear', [])">确认清除</button>
          </div>
        </div>
      </details>

      <template v-if="result && result.total">
        <div ref="toolbar" class="toolbar lib-stack">
          <div class="lib-row">
            <strong>跨页已选 {{ count }} 项</strong>
            <button :disabled="lib.busy || !count" @click="chosen.clear()">清空勾选</button>
            <label><input v-model="blind" type="checkbox" :disabled="lib.busy" @change="chosen.clear()">盲评模式</label>
            <button :disabled="lib.busy || !comparable" @click="compare">{{ blind ? "开始盲评" : "并排比较" }}</button>
            <small v-if="count === 2 && !comparable" class="lib-warning">请选择两张不同且完整的静态主图</small>
            <div class="lib-row lib-tail" aria-label="分组分页">
              <button :disabled="lib.busy || offset === 0" @click="refresh(offset - size)">上一页</button>
              <span>{{ offset / size + 1 }} / {{ Math.ceil(result.total / size) }}</span>
              <button :disabled="lib.busy || offset + size >= result.total" @click="refresh(offset + size)">下一页</button>
            </div>
          </div>
          <div v-if="!blind" class="lib-row">
            <button :disabled="lib.busy || count < 2" @click="edit('merge')">合为一组</button>
            <button :disabled="lib.busy || !count" @click="edit('split')">各自拆出</button>
            <button :disabled="lib.busy || !count" @click="edit('reset')">恢复自动分组</button>
            <button class="lib-tail" :disabled="lib.busy || count < 2" @click="edit('false_match')">反馈错误合组</button>
            <button :disabled="lib.busy || count < 2" @click="edit('missed_match')">反馈漏选</button>
          </div>
          <small v-else class="lib-muted">已隐藏建议分、文件名与代表图。勾选两张后随机安排左右位置。</small>
        </div>

        <div class="sets">
          <section v-for="(group, index) in groups" :key="group.group_id" class="lib-box set" :class="{ multiple: group.members.length > 1 }">
            <div class="lib-row">
              <h2>第 {{ offset + index + 1 }} 组 · {{ group.members.length }} 项</h2>
              <span v-if="!blind && group.manual" class="lib-good">人工分组</span>
            </div>
            <div class="members">
              <article v-for="(card, i) in group.members" :key="card.asset.asset_id" class="member"
                :class="{ marked: chosen.has(card.asset.asset_id) }">
                <label>
                  <span class="thumb"><CatalogPhoto :asset="card.asset" /></span>
                  <span class="lib-row caption">
                    <input type="checkbox" :checked="chosen.has(card.asset.asset_id)"
                      :disabled="lib.busy || (count >= 1024 && !chosen.has(card.asset.asset_id))" @change="toggle(card.asset)">
                    <span>{{ blind ? "照片 " + (i + 1) : card.asset.members[0]?.name || "未命名" }}</span>
                  </span>
                </label>
                <template v-if="!blind">
                  <div class="lib-row">
                    <strong>{{ card.score === null ? "暂无评分" : card.score.toFixed(1) + " 分" }}</strong>
                    <span v-if="group.representative === card.asset.asset_id && group.members.length > 1" class="lib-good">代表图</span>
                    <button v-if="group.members.length > 1" class="lib-tail" :disabled="lib.busy"
                      @click="edit('pin', group.members.map(m => m.asset), card.asset.asset_id)">固定代表图</button>
                  </div>
                  <small class="lib-muted">{{ card.reason }}</small>
                </template>
              </article>
            </div>
          </section>
        </div>
      </template>
      <p v-else-if="result" class="lib-box lib-muted">此筛选暂无照片。可在「浏览照片」切换筛选。</p>
    </div>
  </section>
</template>

<script setup lang="ts">
import { computed, nextTick, onMounted, ref, shallowRef } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { filters, keyOf, type Asset } from "../../lib/catalog";
import AnalysisCompare from "./AnalysisCompare.vue";
import CatalogPhoto from "./CatalogPhoto.vue";

interface Evaluation {
  preferences: number; elapsed_ms: number; false_matches: number; missed_matches: number;
  training_events: number; held_out_events: number; comparisons: number; baseline_hits: number; model_hits: number;
  eligible: boolean; active: boolean; has_models: boolean; candidate_id: string | null;
}
interface Group {
  group_id: string; representative: string; manual: boolean;
  members: { asset: Asset; score: number | null; reason: string; cached: boolean }[];
}
const backends = { cpu: "CPU", gpu: "GPU", cpu_fallback: "GPU 不可用，已切回 CPU" };
interface Suggestions {
  seq: number; total: number; analyzed: number; unavailable: number; paused: boolean;
  groups: Group[]; evaluation: Evaluation; backend: keyof typeof backends; model_id?: string;
}
type Profile = "cpu" | "gpu";
const lib = useCatalogStore();
const size = 12;
const profile = ref<Profile>("cpu");
const result = shallowRef<Suggestions>();
const evaluation = computed(() => result.value?.evaluation);
const blind = ref(false);
const clearing = ref(false);
const offset = ref(0);
const chosen = ref(new Map<string, Asset>());
const count = computed(() => chosen.value.size);
const comparable = computed(() => {
  if (count.value !== 2) return false;
  const files = [...chosen.value.values()].map(a => a.state === "complete"
    ? a.members.find(m => ["photo", "still", "embedded", "raw"].includes(m.role))?.file_id : undefined);
  return !!(files[0] && files[1] && files[0] !== files[1]);
});
const pair = shallowRef<Asset[] | null>(null);
const screen = ref<HTMLElement>();
const toolbar = ref<HTMLElement>();
let position = 0;
const groups = computed(() => {
  const page = result.value?.groups ?? [];
  if (!blind.value) return page;
  return page.map(g => ({ ...g, members: [...g.members].sort((a,b) => a.asset.asset_id.localeCompare(b.asset.asset_id)) }));
});

function toggle(asset: Asset) {
  if (chosen.value.has(asset.asset_id)) chosen.value.delete(asset.asset_id);
  else if (count.value < 1024) chosen.value.set(asset.asset_id, asset);
}
function compare() {
  if (lib.busy || !comparable.value) return;
  position = screen.value?.scrollTop ?? 0;
  const assets = [...chosen.value.values()];
  if (blind.value && crypto.getRandomValues(new Uint8Array(1))[0] % 2) assets.reverse();
  pair.value = assets;
  screen.value?.scrollTo(0, 0);
}
function closeCompare() {
  pair.value = null;
  void nextTick(() => screen.value?.scrollTo(0, position));
}
function prefer(choice: string, elapsed: number) {
  if (pair.value) void edit(blind.value ? "blind_prefer" : "prefer", pair.value, choice, elapsed);
}
function options(start: number) {
  return { profile: profile.value, query: { ...lib.query(), offset: start, limit: size, focus_id: null, seq: undefined } };
}
async function read(start: number, data?: Suggestions) {
  const next = data ?? await lib.call<Suggestions>("suggestions", options(start));
  if (next.total <= start && start > 0) return read(0);
  if (result.value?.seq !== next.seq || result.value.backend !== next.backend) chosen.value.clear();
  result.value = next;
  offset.value = start;
}
function refresh(start = 0) {
  return lib.run("读取相似分组", async () => {
    await read(start);
    await nextTick();
    if (start || count.value) toolbar.value?.scrollIntoView();
    else screen.value?.scrollTo(0, 0);
  });
}
function changeProfile(event: Event) {
  profile.value = (event.target as HTMLSelectElement).value === "gpu" ? "gpu" : "cpu";
  result.value = undefined;
  clearing.value = false;
  chosen.value.clear();
  void refresh();
}
function apply(action: string, assets: Asset[], choice?: string | null, elapsed?: number) {
  return lib.call<number>("analysis_edit", {
    operation_id: crypto.randomUUID(),
    edit: { action, seq: result.value?.seq, revisions: assets.map(keyOf), choice, elapsed_ms: elapsed },
  });
}
function analyze() {
  return lib.run("分析当前筛选内的照片", async () => {
    if (result.value?.paused) await apply("resume", []);
    chosen.value.clear();
    try {
      await read(0, await lib.intake<Suggestions>("analyze", options(0)));
    } catch (error) {
      await read(0);
      throw error;
    }
  });
}
function edit(action: string, assets = [...chosen.value.values()], choice?: string | null, elapsed?: number) {
  return lib.run("更新本地分析", async () => {
    const seq = await apply(action, assets, choice, elapsed);
    if (pair.value) closeCompare();
    clearing.value = false;
    chosen.value.clear();
    if (seq !== lib.page?.seq) {
      await lib.load();
      await lib.refreshStats();
    }
    await read(offset.value);
    if (action === "prefer" || action === "blind_prefer") lib.notice = "已记录偏好，原筛选决定保持不变。";
    if (action === "false_match" || action === "missed_match") lib.notice = "已记录反馈，分组保持不变。";
  });
}
function train() {
  return lib.run("本地评估偏好", async () => {
    await lib.call<Evaluation>("analysis_train", {
      operation_id: crypto.randomUUID(), profile: profile.value, seq: result.value?.seq,
    });
    await read(offset.value);
  });
}
onMounted(() => { void refresh(); });
</script>

<style scoped>
.analysis { max-width: 1340px; width: calc(100% - 32px); }
.experiment { margin-top: 14px; }
.toolbar { gap: 6px; position: sticky; top: 0; z-index: 1; padding: 10px 0; background: var(--bg-main, #141414); border-bottom: var(--line); }
.sets, .members { display: grid; gap: 12px; grid-template-columns: repeat(auto-fill,minmax(min(100%,230px),1fr)); }
.set { padding: 12px; }
.set h2 { margin-bottom: 8px; font-size: 14px; }
.multiple { grid-column: 1 / -1; }
.set:not(.multiple) .members { display: block; }
.member { background: var(--bg-card); padding: 8px; border: var(--line); border-radius: 8px; }
.member.marked { border-color: var(--accent); }
.member .lib-row { gap: 5px; }
.thumb { display: block; aspect-ratio: 4 / 3; overflow: hidden; border-radius: 5px; }
.caption { margin: 7px 0; flex-wrap: nowrap; }
.caption span { text-overflow: ellipsis; white-space: nowrap; overflow: hidden; }
.member button { font-size: 12px; padding: 3px 6px; }
@media (max-width: 640px) {
  .analysis { width: calc(100% - 16px); }
  .toolbar { position: static; }
}
</style>
