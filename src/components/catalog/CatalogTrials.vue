<template>
  <section class="lib-screen" id="catalog-trials">
    <div class="lib-sheet lib-stack">
      <header class="lib-row">
        <h1>全组盲评</h1>
        <button v-if="active" class="lib-tail" :disabled="lib.busy" @click="back">返回试验列表</button>
        <button v-else class="lib-tail" :disabled="lib.busy" @click="reload">刷新试验</button>
      </header>
      <template v-if="!active">
        <p class="lib-muted">先在「浏览照片」逐组勾选同一次连拍，包含不理想和未评分的照片。先划分真实组，再看图片选首选。
          看过推荐的事件不能参加。全程离线，不会更改筛选决定。</p>
        <div class="lib-box lib-stack">
          <h2>准备真实组 · {{ lib.blindDraft.length }} 组 / {{ total }} 项</h2>
          <div class="lib-row">
            <button :disabled="lib.busy" @click="lib.panel = 'browse'">去浏览勾选</button>
            <button :disabled="lib.busy || !lib.checked.size || total + lib.checked.size > 1024 || lib.blindDraft.length >= 128"
              @click="add">把跨页勾选的 {{ lib.checked.size }} 项移入新组</button>
          </div>
          <small class="lib-muted">每次最多 128 组、共 1024 项。移入后清空浏览勾选。未冻结草稿仅保留至关闭图库。</small>
          <div v-for="(row, i) in lib.blindDraft" :key="i" class="lib-row">
            <details class="lib-text"><summary>第 {{ i + 1 }} 组 · {{ row.members.length }} 项</summary>
              <p v-for="a in row.members" :key="a.asset_id">{{ a.name }}</p>
            </details>
            <label>拍摄事件
              <input v-model.number="row.event" type="number" min="1" max="128" step="1" :disabled="lib.busy">
            </label>
            <button :disabled="lib.busy" @click="lib.blindDraft.splice(i, 1)">移出草稿</button>
          </div>
          <small v-if="lib.blindDraft.length" class="lib-muted">同一场活动的多组照片请填相同编号（1–128）。系统也会自动合并同源事件，编号不同不能解除关联。</small>
          <label>事件用途
            <select v-model="split" :disabled="lib.busy">
              <option v-for="(title,id) in splits" :key="id" :value="id">{{ title }}</option>
            </select>
          </label>
          <label><input v-model="motion" type="checkbox" :disabled="lib.busy || split === 'train'">动态盲评（封面及两个瞬间）</label>
          <small v-if="motion" class="lib-muted">每组至少两项完整动态照片，逐项查看封面和约 25%、75% 的两个瞬间。只封存动态偏好，不会用于静态训练或发送图片。</small>
          <p class="lib-warning">同源事件共用一个用途，冻结后不能转用，撤回也不会释放。训练每组仅两张。开发集可看报告，静态测试集只供一次最终评估。</p>
          <div><button class="lib-primary" :disabled="lib.busy || !total || invalid"
            @click="freeze">冻结范围并开始</button></div>
        </div>
        <div class="lib-row">
          <span class="lib-muted">训练对与开发集封存后，可在「个人审美」查看样本缺口，训练本机候选。</span>
          <button class="lib-tail" :disabled="lib.busy || comparing" @click="lib.panel = 'personal'">查看训练条件</button>
        </div>
        <h2>已冻结试验</h2>
        <div v-if="trials.some(t => t.split === 'dev' && t.state === 'consumed')" class="lib-box lib-stack">
          <VisionPackage label="设置对照模型包" :running="comparing">
            <template #intro>
              <p class="lib-muted">在这里配置模型即可计算开发集对照，无需打开其他事件的建议。</p>
            </template>
          </VisionPackage>
        </div>
        <p v-if="!trials.length" class="lib-muted">尚无试验</p>
        <section v-for="t in trials" :key="t.trial_id" class="lib-stack lib-box">
          <div class="lib-row">
            <strong>{{ t.motion ? "动态盲评 · " : "" }}{{ splits[t.split] }} · {{ states[t.state] }}</strong>
            <span>{{ t.trial_id.slice(0, 8) }} · {{ new Set(t.groups.map(g => g.event_id)).size }} 事件 · {{ t.groups.length }} 组</span>
            <button v-if="t.state === 'open'" :disabled="lib.busy" @click="resume(t)">继续盲评</button>
            <button v-if="!t.motion && t.split === 'dev' && ['sealed','consumed'].includes(t.state)" :disabled="lib.busy"
              @click="report(t)">{{ t.state === "sealed" ? "计算并冻结报告" : "查看冻结报告" }}</button>
            <button v-if="t.state !== 'withdrawn'" :disabled="lib.busy" class="lib-tail" @click="confirming = t.trial_id">撤回试验…</button>
          </div>
          <div v-if="t.state === 'sealed' || t.state === 'open'" class="lib-row">
            <small class="lib-muted">若尚未看过建议或报告，可重新标注。</small>
            <button v-for="(g, i) in t.groups" :key="g.group_id" :disabled="lib.busy"
              @click="begin(t, g)">第 {{ i + 1 }} 组 · {{ g.status === "pending" ? "待标注" : "更正" }}</button>
          </div>
          <p v-if="t.motion && t.state === 'sealed'" class="lib-muted">动态偏好已单独封存，不参与封面训练或评分。</p>
          <p v-else-if="t.state === 'sealed' && t.split === 'dev'" class="lib-muted">生成报告时在本机分析全部组员。报告生成后不能更正，请先确认标注。</p>
          <p v-if="t.state === 'invalid'" class="lib-warning">事件或版本发生变化，此试验已失效。</p>
          <div v-if="confirming === t.trial_id" class="lib-row lib-warning">
            将废弃整次试验及其偏好，保留事件隔离记录。
            <button :disabled="lib.busy" @click="confirming = ''">取消</button>
            <button :disabled="lib.busy" @click="submit(t, 'withdraw')">确认撤回</button>
          </div>
          <SemanticComparison v-if="!t.motion && t.split === 'dev' && t.state === 'consumed'" :trial="t" v-model:comparing="comparing"
            @refresh="lib.run('刷新试验', refresh)" />
          <TrialReport v-if="t.state === 'consumed' && metrics?.id === t.trial_id" :data="metrics.data" />
        </section>
      </template>

      <template v-else-if="group">
        <p>{{ splits[active.split] }} · 第 {{ active.groups.findIndex(g => g.group_id === group?.group_id) + 1 }} / {{ active.groups.length }} 组 · 全部 {{ group.members.length }} 项</p>
        <p v-if="active.motion" class="lib-muted">动态盲评 · 按封面、较早和较晚瞬间的顺序展示。请综合判断每项。</p>
        <p v-if="group.blocked" class="lib-warning">有成员无法比较或仅凭封面不能区分，保留真实组并跳过。</p>
        <div v-else-if="failed" class="lib-row lib-warning">未能显示所有原片。不能提交首选或「无合格项」。
          <button :disabled="lib.busy" @click="begin(active, group)">重试全组</button>
        </div>
        <p v-else-if="!pageReady" role="status">正在载入当前页 {{ loaded }} / {{ expected }}</p>
        <p v-else-if="!ready" role="status">查看全组所有画面后可提交首选。</p>
        <p v-else class="lib-muted">选出一张首选{{ active.split === "train" ? "。" : "，首选自动计入可接受。可另外勾选多张可接受、必留。" }}</p>
        <div v-if="!group.blocked && pages > 1" class="lib-row">
          <button :disabled="lib.busy || !pageReady || !offset" @click="showPage(active, group, offset - PAGE)">上页画面</button>
          <span>第 {{ offset / PAGE + 1 }} / {{ pages }} 页 · 已查看 {{ viewed.size }} 页</span>
          <button :disabled="lib.busy || !pageReady || offset + PAGE >= group.members.length" @click="showPage(active, group, offset + PAGE)">下页画面</button>
        </div>
        <div v-if="!group.blocked" class="tiles" :key="generation">
          <article v-for="(r,i) in currentMembers" :key="r.asset_id" class="lib-box lib-stack">
            <div v-for="(src,j) in images[i]" :key="j" class="frame"><img :src="src" :alt="'照片 ' + (offset+i+1) + (j ? ' 瞬间 ' + j : ' 封面')"
              :data-gen="generation" @load="shown" @error="broken"></div>
            <label><input v-model="first" type="radio" name="winner" :value="r.asset_id" :disabled="!ready || lib.busy">照片 {{ offset+i+1 }} · 首选</label>
            <div v-if="active.split !== 'train'" class="lib-row">
              <label><input type="checkbox" :checked="first === r.asset_id || acceptable.has(r.asset_id)"
                :disabled="!ready || lib.busy || first === r.asset_id" @change="toggle(r.asset_id)">可接受</label>
              <label><input v-model="required" type="checkbox" :value="r.asset_id" :disabled="!ready || lib.busy">必留</label>
            </div>
          </article>
        </div>
        <div class="lib-row">
          <button class="lib-primary" :disabled="lib.busy || !ready || !first" @click="submit(active, 'choose')">提交首选</button>
          <button v-if="active.split !== 'train'" :disabled="lib.busy || !ready || !!first || acceptable.size > 0 || required.length > 0"
            @click="submit(active, 'none')">无合格项</button>
          <button v-if="ready" :disabled="lib.busy" @click="begin(active, group)">重载全组</button>
          <button :disabled="lib.busy" @click="reset">清空本组选择</button>
          <button class="lib-tail" :disabled="lib.busy" @click="submit(active, 'skip')">无法判断，跳过</button>
        </div>
      </template>
    </div>
  </section>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { keyOf } from "../../lib/catalog";
import type { Metrics, Split, Trial, TrialGroup } from "../../lib/vision";
import SemanticComparison from "./SemanticComparison.vue";
import VisionPackage from "./VisionPackage.vue";
import TrialReport from "./TrialReport.vue";

const lib = useCatalogStore();
const split = ref<Split>("dev");
const motion = ref(false);
watch(split, value => { if (value === "train") motion.value = false; });
const splits = { dev: "开发集", train: "训练对", test: "留出测试" };
const states = { open: "标注中", sealed: "已封存", consumed: "已生成报告", withdrawn: "已撤回", invalid: "已失效" };
const trials = shallowRef<Trial[]>([]);
const comparing = ref(false);
const active = shallowRef<Trial>();
const group = shallowRef<TrialGroup>();
const metrics = shallowRef<{ id: string; data: Metrics }>();
const confirming = ref("");
const total = computed(() => lib.blindDraft.reduce((sum, g) => sum + g.members.length, 0));
const invalid = computed(() => lib.blindDraft.some(g => !Number.isInteger(g.event) || g.event < 1 || g.event > 128
  || (split.value === "train" && g.members.length !== 2)));
const first = ref("");
const acceptable = ref(new Set<string>());
const required = ref<string[]>([]);
const generation = ref(0);
const images = ref<string[][]>([]);
const PAGE = 8;
const offset = ref(0);
const viewed = ref(new Set<number>());
// Both modes can contain up to 1,024 members. Keep only this page's JPEGs,
// retaining selections by asset ID and completion by page until the vote.
const pages = computed(() => Math.ceil((group.value?.members.length ?? 0) / PAGE));
const currentMembers = computed(() => group.value?.members.slice(offset.value, offset.value + PAGE) ?? []);
const expected = computed(() => currentMembers.value.length * (active.value?.motion ? 3 : 1));
const failed = ref(false);
const loaded = ref(0);
const ready = computed(() => pageReady.value && viewed.value.size === pages.value);
const pageReady = computed(() => !!group.value && !group.value.blocked && !failed.value && loaded.value === expected.value);
let start = 0;

function add() {
  const used = new Set(lib.blindDraft.map(g => g.event));
  let event = 1;
  while (used.has(event)) event++;
  lib.blindDraft.push({ event, members: [...lib.checked.values()] });
  lib.checked.clear();
}
function reset() {
  first.value = "";
  required.value = [];
  acceptable.value.clear();
}
function toggle(id: string) {
  if (acceptable.value.has(id)) acceptable.value.delete(id);
  else acceptable.value.add(id);
}
function back() {
  generation.value++;
  active.value = group.value = undefined;
  images.value = [];
  reset();
}
function currentImage(event: Event) {
  return Number((event.target as HTMLImageElement).dataset.gen) === generation.value;
}
function broken(event: Event) {
  if (currentImage(event)) failed.value = true;
}
function shown(event: Event) {
  if (!currentImage(event)) return;
  loaded.value++;
  if (pageReady.value) viewed.value.add(offset.value);
  if (ready.value && !start) start = performance.now();
}
function begin(t: Trial, g: TrialGroup) {
  back();
  active.value = t;
  group.value = g;
  viewed.value.clear();
  start = 0;
  return showPage(t, g, 0);
}
async function showPage(t: Trial, g: TrialGroup, at: number) {
  const ticket = ++generation.value;
  images.value = [];
  offset.value = at;
  confirming.value = "";
  loaded.value = 0;
  failed.value = false;
  if (g.blocked) return;
  for (const r of currentMembers.value) {
    try {
      const src = await lib.call<string | string[]>("analysis_crop", {
        ...(t.motion ? { motion: true, member: r } : {}),
        ...r, trial_id: t.trial_id, group_id: g.group_id, x: 0.5, y: 0.5, zoom: 1,
      });
      if (ticket !== generation.value) return;
      const views = Array.isArray(src) ? src : [src];
      if (views.length !== (t.motion ? 3 : 1)) throw new Error("预览不完整");
      images.value.push(views);
    } catch {
      if (ticket === generation.value) failed.value = true;
      return;
    }
  }
}
function resume(t: Trial) {
  const next = t.groups.find(g => g.status === "pending");
  if (next && t.state === "open") void begin(t, next);
  else back();
}
async function refresh() {
  trials.value = await lib.call<Trial[]>("trial_list");
  await lib.load();
  await lib.refreshStats();
}
function reload() {
  return lib.run("读取本地试验", async () => { trials.value = await lib.call<Trial[]>("trial_list"); });
}
function freeze() {
  return lib.run("冻结完整组与事件用途", async () => {
    const t = await lib.call<Trial>("trial_open", { motion: motion.value, operation_id: crypto.randomUUID(),
      plan: { seq: lib.page?.seq, split: split.value, groups: lib.blindDraft.map(g => g.members.map(keyOf)),
        events: lib.blindDraft.map(g => g.event) } });
    lib.blindDraft = [];
    await refresh();
    resume(t);
  });
}
function submit(t: Trial, action: "choose" | "skip" | "none" | "withdraw") {
  return lib.run("保存盲评记录", async () => {
    const chosen = action === "choose";
    const next = await lib.call<Trial>("trial_choice", { operation_id: crypto.randomUUID(), choice: {
      trial_id: t.trial_id, group_id: group.value?.group_id ?? "", seq: t.seq, action,
      first: chosen ? first.value : null, acceptable: chosen ? [...acceptable.value] : [],
      required: chosen ? [...required.value] : [], elapsed_ms: ready.value ? Math.floor(performance.now() - start) : 0,
    } });
    back();
    metrics.value = undefined;
    confirming.value = "";
    await refresh();
    resume(next);
    if (next.state === "sealed") lib.notice = "已封存标注。未修改原件或筛选决定。";
  });
}
function report(t: Trial) {
  return lib.run("读取 CPU 离线基线", async () => {
    metrics.value = { id: t.trial_id, data: await lib.intake<Metrics>("trial_report", { trial_id: t.trial_id }) };
    await refresh();
  });
}
onMounted(reload);
onUnmounted(back);
</script>

<style scoped>
.tiles { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 260px), 1fr)); gap: 12px; }
.frame { aspect-ratio: 4/3; background: #111; }
.frame img { object-fit: contain; width: 100%; height: 100%; display: block; }
</style>
