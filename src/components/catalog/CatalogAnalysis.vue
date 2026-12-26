<template>
  <section id="catalog-analysis" ref="screen" class="lib-screen">
    <ReviewWorkspace v-if="review" :source="review" @back="backFromReview" />
    <AnalysisCompare v-if="pair" :pair="pair" :blind="blind" @back="closeCompare" @prefer="prefer" />
    <div v-if="scope" class="lib-sheet lib-stack analysis">
      <div class="lib-row">
        <h1>跨页候选 · 仅已勾选的 {{ count }} 项</h1>
        <button class="lib-tail" @click="closeScope">返回完整分组</button>
      </div>
      <p class="lib-muted">按原分组划分，仅在已选范围内产生候选。不会补入未勾选的成员，不改变人工分组。</p>
      <section v-for="(g, i) in scope" :key="g.group_id" class="lib-box lib-stack">
        <h2>第 {{ i + 1 }} 组 · 入围 {{ g.candidates.length }} / {{ g.members.length }}</h2>
        <div class="members">
          <article v-for="card in g.members" :key="card.asset.asset_id" class="member" :class="{ candidate: card.selection }">
            <span class="thumb"><CatalogPhoto :asset="card.asset" /></span>
            <p class="lib-text">{{ card.asset.members[0]?.name }}</p>
            <span v-if="card.selection" class="lib-good">候选 {{ g.candidates.indexOf(card.asset.asset_id) + 1 }} · {{ card.selection }}</span>
            <span v-else>{{ card.excluded || "未入围" }}</span>
            <p class="lib-muted">{{ card.reason }}</p>
          </article>
        </div>
      </section>
    </div>
    <div v-else v-show="!pair && !review" class="lib-sheet lib-stack analysis">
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
          本地分析不会改动原件、星级或筛选决定，也不会上传照片。回到「浏览照片」可按原顺序查看。
          已显示建议的拍摄事件不能再用于独立盲评。
        </p>
      </header>

      <SemanticReview v-if="result && !blind && !pair" :seq="result.seq" :paused="result.paused" :groups="result.groups" :offset="offset"
        :selection="[...chosen.values()]" :options="options(offset)" :preferred="preferences" @review="startReview" />
      <div v-if="result && !blind && !pair" class="lib-row lib-box">
        <button :disabled="lib.busy" @click="startReview()">准备 DeepSeek 复评</button>
        <span class="lib-muted">{{ count ? "使用跨页勾选的 " + count + " 项" : "使用当前页候选" }} · 可为动态照片单独选帧，先在本机核对图片与费用，逐组手动发送</span>
      </div>
      <details v-if="evaluation" class="lib-box">
        <summary>偏好与盲评 · {{ evaluation.personal_active ? "已启用个人审美" : evaluation.active ? "已启用个性化排序" : "使用规则排序" }}</summary>
        <div class="lib-stack experiment">
          <div class="lib-row">
            <span v-if="evaluation.personal_active" class="lib-warning">本库已启用个人审美。训练旧版不会切换，启用旧版或回滚全部模型会停用个人审美。</span>
            <button :disabled="lib.busy" @click="lib.panel = 'personal'">查看个人审美与评估</button>
          </div>
          <dl class="lib-metrics">
            <div><dt>全库偏好</dt><dd>{{ evaluation.preferences }} 对</dd></div>
            <div><dt>比较用时</dt><dd>{{ (evaluation.elapsed_ms / 1000).toFixed(1) }} 秒</dd></div>
            <div><dt>错误合组反馈</dt><dd>{{ evaluation.false_matches }} 次</dd></div>
            <div><dt>漏选反馈</dt><dd>{{ evaluation.missed_matches }} 次</dd></div>
          </dl>
          <p class="lib-muted">
            此处为旧版偏好评估。看过建议再选仅作反馈，隐藏分数不会恢复独立资格。新样本请先从「全组盲评」冻结。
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
              @click="legacy('activate')">启用个性化排序</button>
            <button :disabled="lib.busy || !(evaluation.personal_active || evaluation.has_models || evaluation.candidate_id)" @click="legacy('rollback')">回滚全部模型</button>
            <button class="lib-tail" :disabled="lib.busy" @click="switching = undefined; clearing = true">清除分析缓存…</button>
          </div>
          <div v-if="switching && evaluation.personal_active" class="lib-row lib-warning">
            当前个人审美将停用。{{ switching === "activate" ? "切换为旧版偏好排序。" : "所有排序恢复为固定规则。" }}
            <button :disabled="lib.busy" @click="switching = undefined">取消切换</button>
            <button :disabled="lib.busy" @click="legacy(switching, true)">确认切换排序</button>
          </div>
          <div v-if="clearing" class="lib-row lib-warning">
            清除本图库所有模型、常规特征、离线 AI 向量和复评缓存，保留费用、偏好、人工分组、反馈与原决定。解码失败的项目可重新分析。
            <button :disabled="lib.busy" @click="clearing = false">保留缓存</button>
            <button :disabled="lib.busy" @click="edit('clear', [])">确认清除</button>
          </div>
        </div>
      </details>

      <template v-if="result && result.total">
        <div ref="toolbar" class="toolbar lib-stack">
          <div class="lib-row">
            <strong>跨页已选 {{ count }} 项</strong>
            <button v-if="!blind" :disabled="lib.busy || !visiblePhotos.length || count + visiblePhotos.length > 1024"
              title="按页面顺序追加可复评照片与实况组合，最多跨页勾选 1024 项" @click="checkVisible">勾选本页可见照片</button>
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
            <button :disabled="lib.busy || !count" @click="showScope">仅看勾选范围</button>
            <button :disabled="lib.busy || count < 2" @click="edit('merge')">合为一组</button>
            <button :disabled="lib.busy || !count" @click="edit('split')">各自拆出</button>
            <button :disabled="lib.busy || !count" @click="edit('reset')">恢复自动分组</button>
            <button class="lib-tail" :disabled="lib.busy || count < 2" @click="edit('false_match')">反馈错误合组</button>
            <button :disabled="lib.busy || count < 2" @click="edit('missed_match')">反馈漏选</button>
          </div>
          <small v-else class="lib-muted">已隐藏建议分、文件名与代表图，随机安排左右位置。仅作反馈，不作为全组盲评。</small>
        </div>

        <div class="sets">
          <section v-for="(group, index) in groups" :key="group.group_id" class="lib-box set" :class="{ multiple: group.members.length > 1 }">
            <div class="lib-row">
              <h2>第 {{ offset + index + 1 }} 组 · {{ group.members.length }} 项</h2>
              <span v-if="!blind && group.manual" class="lib-good">人工分组</span>
              <template v-if="!blind">
                <span>候选 {{ group.candidates.length }} / {{ group.members.length }}</span>
                <span v-if="group.unscored" class="lib-warning">{{ group.unscored }} 项需人工看</span>
                <span v-if="group.review_hint" class="lib-muted">适合复评</span>
                <button v-if="group.candidates.length && group.candidates.length < group.members.length" :disabled="lib.busy"
                  @click="fold(group)">{{ compact.has(group.snapshot_id) ? "展开原组" : "仅看候选" }}</button>
                <button v-if="swaps.has(group.snapshot_id)" :disabled="lib.busy" @click="swap(group)">恢复算法候选</button>
              </template>
            </div>
            <div v-if="!blind && swaps.has(group.snapshot_id)" class="lib-muted">
              人工优先 {{ swaps.get(group.snapshot_id)?.selected.length }} 项 · 其余自动补位。仅本页会话，不计入算法成绩。
            </div>
            <div class="members">
              <article v-for="(card, i) in displayed(group)" :key="card.asset.asset_id" class="member"
                :class="{ marked: chosen.has(card.asset.asset_id), candidate: !blind && card.selection }">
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
                    <span v-if="group.pinned_id === card.asset.asset_id" class="lib-good">手动固定</span>
                    <span v-else-if="group.representative === card.asset.asset_id && group.members.length > 1" class="lib-good">代表图</span>
                    <button v-if="group.members.length > 1" class="lib-tail" :disabled="lib.busy"
                      @click="edit('pin', group.members.map(m => m.asset), card.asset.asset_id)">固定代表图</button>
                  </div>
                  <small class="lib-muted">{{ card.reason }}</small>
                  <div v-if="card.technical_score != null && card.technical_score !== card.score" class="lib-muted">
                    技术分 {{ card.technical_score.toFixed(1) }}
                  </div>
                  <div class="lib-row">
                    <small v-if="card.selection" class="lib-good">候选 {{ group.candidates.indexOf(card.asset.asset_id) + 1 }} · {{ card.selection }}</small>
                    <small v-else class="lib-muted">{{ card.excluded || "未入围" }}</small>
                    <button v-if="group.members.length > 1 && !card.excluded && !card.duplicate_of" class="lib-tail"
                      :disabled="lib.busy || (!forced(group,card.asset) && (swaps.get(group.snapshot_id)?.selected.length ?? 0) >= 4)"
                      @click="swap(group,card.asset)">{{ forced(group,card.asset) ? "取消优先" : "优先换入" }}</button>
                  </div>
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
import type { CandidateGroup as Group } from "../../lib/vision";
import ReviewWorkspace from "./ReviewWorkspace.vue";
import { reviewablePhoto, type ReviewSource } from "../../lib/review";
import SemanticReview from "./SemanticReview.vue";
import AnalysisCompare from "./AnalysisCompare.vue";
import CatalogPhoto from "./CatalogPhoto.vue";

interface Evaluation {
  preferences: number; elapsed_ms: number; false_matches: number; missed_matches: number;
  training_events: number; held_out_events: number; comparisons: number; baseline_hits: number; model_hits: number;
  eligible: boolean; active: boolean; personal_active: boolean; has_models: boolean; candidate_id: string | null;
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
const switching = ref<"activate" | "rollback">();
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
const review = shallowRef<ReviewSource>();
async function startReview(semantic?: Group[]) {
  if (!result.value || review.value || blind.value || lib.busy) return;
  const id = lib.session?.session;
  const seq = result.value.seq;
  const selected = [...chosen.value.values()];
  const range = options(offset.value);
  let candidates = semantic ?? groups.value;
  if (selected.length && !semantic) {
    let exact: Group[] | undefined;
    await lib.run("核对勾选项与候选范围", async () => {
      exact = await lib.call<Group[]>("vision_selection", { ...range, selected: selected.map(keyOf) });
    });
    if (!exact || id !== lib.session?.session || result.value?.seq !== seq || !screen.value) return;
    candidates = exact;
  }
  position = screen.value?.scrollTop ?? 0;
  review.value = { ...range, selected, seq, groups: candidates, semantic: !!semantic };
  screen.value?.scrollTo(0, 0);
}
function backFromReview() {
  review.value = undefined;
  void nextTick(() => screen.value?.scrollTo(0,position));
  void lib.run("同步复评状态", async () => {
    await lib.refreshStats();
    if (lib.stats?.change_seq !== result.value?.seq) {
      await lib.load();
      await read(offset.value);
    }
  });
}
const scope = shallowRef<Group[]>();
function showScope() {
  return lib.run("核对跨页勾选", async () => {
    const selected = [...chosen.value.values()].map(keyOf);
    scope.value = await lib.call<Group[]>("vision_selection", {
      ...options(0), selected,
    });
    position = screen.value?.scrollTop ?? 0;
    screen.value?.scrollTo(0, 0);
    await lib.refreshStats();
  });
}
function closeScope() {
  scope.value = undefined;
  void nextTick(() => screen.value?.scrollTo(0, position));
}
const compact = ref(new Set<string>());
const swaps = ref(new Map<string, { selected: Asset[]; group: Group }>());
const preferences = computed(() => Object.fromEntries((result.value?.groups ?? []).flatMap(g => {
  const swap = swaps.value.get(g.snapshot_id);
  return swap ? [[g.snapshot_id, swap.selected]] : [];
})));
function fold(g: Group) {
  if (compact.value.has(g.snapshot_id)) compact.value.delete(g.snapshot_id);
  else compact.value.add(g.snapshot_id);
}
function displayed(g: Group) {
  return !blind.value && compact.value.has(g.snapshot_id)
    ? g.members.filter(m => g.candidates.includes(m.asset.asset_id)) : g.members;
}
function forced(g: Group, a: Asset) {
  return swaps.value.get(g.snapshot_id)?.selected.some(item => item.asset_id === a.asset_id);
}
function swap(g: Group, a?: Asset) {
  return lib.run("核对本组候选", async () => {
    const prev = swaps.value.get(g.snapshot_id)?.selected ?? [];
    const selected = !a ? [] : forced(g, a) ? prev.filter(item => item.asset_id !== a.asset_id) : [...prev, a];
    if (!selected.length) {
      swaps.value.delete(g.snapshot_id);
    } else {
      const group = await lib.call<Group>("vision_swap", {
        ...options(offset.value), snapshot_id: g.snapshot_id, selected: selected.map(keyOf),
      });
      swaps.value.set(g.snapshot_id, { selected, group });
      await lib.refreshStats();
    }
    compact.value.delete(g.snapshot_id);
  });
}
const groups = computed(() => {
  const page = result.value?.groups ?? [];
  if (!blind.value) return page.map(g => swaps.value.get(g.snapshot_id)?.group ?? g);
  return page.map(g => ({ ...g, members: [...g.members].sort((a,b) => a.asset.asset_id.localeCompare(b.asset.asset_id)) }));
});

const visiblePhotos = computed(() => groups.value.flatMap(g => displayed(g).map(m => m.asset)).filter(a =>
  !chosen.value.has(a.asset_id) && reviewablePhoto(a)));
function checkVisible() {
  if (count.value + visiblePhotos.value.length > 1024) return;
  for (const asset of visiblePhotos.value) chosen.value.set(asset.asset_id, asset);
}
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
  if (result.value?.seq !== next.seq || result.value.backend !== next.backend || result.value.analyzed !== next.analyzed) {
    chosen.value.clear();
    swaps.value.clear();
    compact.value.clear();
  }
  switching.value = undefined;
  result.value = next;
  offset.value = start;
  await lib.refreshStats();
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
    const write = apply(action, assets, choice, elapsed);
    // The database can invalidate the cache before disk cleanup or the IPC
    // response fails. Drop the old grades and cancel any in-flight shortlist.
    if (action === "clear") {
      result.value = undefined;
      chosen.value.clear();
      compact.value.clear();
      swaps.value.clear();
      clearing.value = false;
    }
    const seq = await write;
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
function legacy(action: "activate" | "rollback", confirmed = false) {
  if (lib.busy || !evaluation.value) return;
  if (evaluation.value.personal_active && !confirmed) {
    clearing.value = false;
    switching.value = action;
    return;
  }
  switching.value = undefined;
  return edit(action, [], action === "activate" ? evaluation.value.candidate_id : undefined);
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
.member.candidate { box-shadow: inset 0 3px var(--accent); }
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
