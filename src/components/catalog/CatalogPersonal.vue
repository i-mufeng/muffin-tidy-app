<template>
  <section class="lib-screen" id="catalog-personal">
    <div class="lib-sheet lib-stack">
      <header class="lib-row">
        <h1>个人审美</h1>
        <span v-if="status">当前排序 · {{ sources[status.source] }}</span>
        <button class="lib-tail" :disabled="busy" @click="reload">刷新训练状态</button>
      </header>
      <p v-if="status?.source === 'semantic'" class="lib-warning">语义排序仅适用于同版离线包的本地 AI 初筛。普通建议与缺少完整特征的组使用固定规则。</p>
      <p class="lib-muted">只在本机学习你在「全组盲评」中封存的静态二选一。看过建议后的反馈、星级与筛选决定不参与训练。
        本页不会上传图片。原件、手动固定的代表图和筛选决定保持不变。</p>
      <p v-if="issue" class="lib-warning" role="alert">{{ issue }}</p>
      <template v-if="status">
        <section class="lib-box lib-stack" aria-label="训练条件">
          <div class="lib-row">
            <h2>训练与开发集</h2>
            <button class="lib-tail" :disabled="busy" @click="lib.panel = 'trials'">去全组盲评</button>
          </div>
          <dl class="lib-metrics">
            <div><dt>训练事件</dt><dd>{{ status.training.events }}</dd></div>
            <div><dt>有效比较</dt><dd>{{ status.training.pairs }} 对</dd></div>
            <div><dt>缺少特征</dt><dd>{{ status.training.missing_pairs }} 对</dd></div>
            <div><dt>开发集首选</dt><dd>{{ status.dev_groups }} 组</dd></div>
          </dl>
          <div>
            <p>技术修正 · 30 个事件、100 对 · {{ gap(status.training.need_events, status.training.need_pairs, "对") }}</p>
            <p>技术与语义 · 100 个事件、500 对 · {{ gap(100 - status.training.events, 500 - status.training.pairs, "对") }}</p>
            <small class="lib-muted">以上按当前已有技术特征估算，训练时先在本机补算再核对。语义分支另需同版离线模型包，只用两张图均有完整特征的比较对。</small>
          </div>
          <p v-if="status.source === 'other_s03'" class="lib-warning">当前旧版排序与 CPU 特征不兼容。要改用 CPU 评估，请先在「相似与评分」中回滚旧模型。</p>
          <p v-if="status.paused" class="lib-warning">本地分析已暂停。请先在「相似与评分」继续分析。</p>
          <p v-if="!status.dev_groups" class="lib-warning">还需要至少一组有明确首选的静态开发集，用于选择参数。</p>
          <VisionPackage label="设置语义模型包" :running="running || !!pending" />
          <div class="lib-row">
            <label>训练方式
              <select v-model="branch" :disabled="busy || !!pending">
                <option value="technical">技术修正</option>
                <option value="semantic">技术与语义</option>
              </select>
            </label>
            <button class="lib-primary" :disabled="busy || !!pending || !status.dev_groups || status.paused || status.source === 'other_s03' || !canFit"
              @click="ask('fit')">训练新候选…</button>
            <span v-if="!canFit" class="lib-muted">请先补齐训练对或独立事件。</span>
          </div>
          <div v-if="pending === 'fit'" class="lib-stack">
            <p>用封存的训练对拟合「{{ sources[branch] }}」，在开发集选择参数并冻结主对照。生成报告后，参与计算的开发集盲评不能再更正。
              {{ status.candidate ? "新候选将替换之前的候选，不会释放用过的测试事件。" : "" }}当前排序保持不变。</p>
            <div class="lib-row">
              <button :disabled="busy" @click="dismiss">取消</button>
              <button :disabled="busy" @click="compute('fit')">确认在本机训练</button>
            </div>
          </div>
        </section>

        <section class="lib-box lib-stack" aria-label="最终评估条件">
          <h2>独立测试 · 只可使用一次</h2>
          <div>
            <p>已封存首选 · {{ status.test_events }} 个事件、{{ status.test_groups }} 组 · {{ gap(30-status.test_events, 100-status.test_groups) }}</p>
            <p>其中压缩组 · {{ status.compressed_events }} 个事件、{{ status.compressed_groups }} 组 · {{ gap(30-status.compressed_events, 100-status.compressed_groups) }}</p>
          </div>
          <small class="lib-muted">仅统计有唯一首选的静态组，去重后原始成员超过四项的为压缩组。两项均需至少 30 个独立事件、100 组。
            与冻结时排序相比，端到端首选命中需提升至少 5 个百分点，95% 区间下界大于零，必留漏选不得恶化。
            压缩组首选入围率至少 97%，且不低于固定规则。</small>
        </section>

        <div v-if="running" role="status" class="lib-row task">
          <span>{{ working === "fit" ? "正在训练" : "正在独立测试" }} · 已处理 {{ completed }} 项</span>
          <button @click="stop">停止计算</button>
        </div>

        <PersonalModel v-if="status.candidate" :run="status.candidate" :key="status.candidate.report_digest" v-slot="{ canEnable }">
          <div v-if="!status.candidate.test" class="lib-row">
            <button :disabled="busy || !!pending || !testReady || status.paused || !status.candidate.current" @click="ask('test')">准备最终测试…</button>
            <small v-if="!testReady" class="lib-muted">请先补齐独立测试样本。</small>
          </div>
          <div v-if="pending === 'test'" class="lib-stack">
            <p class="lib-warning">确认后将使用全部可用的静态留出试验，其中有 {{ status.test_groups }} 组明确选出了首选。
              同一批事件不能再次测试。模型、特征、对照与评估方案已冻结，不会自动启用排序。</p>
            <label><input v-model="real" type="checkbox" :disabled="busy">确认这些是真实的独立留出事件，未用于训练或调参</label>
            <div class="lib-row">
              <button :disabled="busy" @click="dismiss">取消</button>
              <button class="lib-primary" :disabled="busy || !real || !testReady" @click="compute('test')">确认使用一次性测试集</button>
            </div>
          </div>
          <div v-if="status.candidate.test" class="lib-row">
            <button class="lib-primary" :disabled="busy || !!pending || !canEnable || status.paused" @click="ask('activate')">启用本次候选…</button>
          </div>
          <div v-if="pending === 'activate'" class="lib-stack">
            <p>将按报告 {{ status.candidate.report_digest.slice(0,12) }} 从「{{ sources[status.source] }}」切换至「{{ sources[status.candidate.branch] }}」。
              {{ status.candidate.branch === "semantic" ? "仅同版离线包的本地 AI 初筛可用，普通建议回退到固定规则。" : "仅应用于 CPU 建议。" }}旧版偏好不会同时启用。</p>
            <div class="lib-row">
              <button :disabled="busy" @click="dismiss">取消</button>
              <button :disabled="busy || !canEnable" @click="commit('activate')">确认启用本次报告</button>
            </div>
          </div>
        </PersonalModel>

        <PersonalModel v-if="status.active" :run="status.active" active>
          <div class="lib-row">
            <button :disabled="busy || !!pending" @click="ask('rollback')">回到固定规则…</button>
          </div>
          <div v-if="pending === 'rollback'" class="lib-row">
            将停用当前个人模型，不会自动恢复旧版偏好或更改人工选择。
            <button :disabled="busy" @click="dismiss">取消</button>
            <button :disabled="busy" @click="commit('rollback')">确认回到固定规则</button>
          </div>
        </PersonalModel>
        <section class="lib-box lib-stack" aria-label="删除偏好">
          <div class="lib-row">
            <h2>清除个人记录</h2>
            <button class="lib-tail" :disabled="busy || !!pending" @click="ask('forget')">忘记我的偏好…</button>
          </div>
          <div v-if="pending === 'forget'" class="lib-stack">
            <p class="lib-warning">将撤回本库所有盲评试验，删除两代偏好、盲评标注、模型和报告。保留曝光与已使用标记，不能重新利用测试事件。
              原件、人工分组、筛选决定与发布记录保持不变。此前的备份仍可能保留旧偏好。</p>
            <div class="lib-row">
              <button :disabled="busy" @click="dismiss">取消</button>
              <button :disabled="busy" @click="commit('forget')">确认忘记两代偏好</button>
            </div>
          </div>
        </section>
      </template>
    </div>
  </section>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { gap, sources, type Branch, type PersonalStatus } from "../../lib/personal";
import type { LocalConfig } from "../../lib/vision";
import { useVisionJob } from "../../lib/visionJob";
import VisionPackage from "./VisionPackage.vue";
import PersonalModel from "./PersonalModel.vue";

type Job = "fit" | "test";
type Change = "activate" | "rollback" | "forget";
const lib = useCatalogStore();
const status = shallowRef<PersonalStatus>();
const branch = ref<Branch>("technical");
const pending = ref<Job | Change>();
const working = ref<Job>();
const real = ref(false);
const issue = ref("");
const { result, running, completed, error, start, clear } = useVisionJob<PersonalStatus>();
const busy = computed(() => lib.busy || running.value);
// Each missing pair could add one new event when the native job fills
// uncached features. Only the host can confirm the final eligible sample.
const canFit = computed(() => {
  const t = status.value?.training;
  const semantic = branch.value === "semantic";
  return t && (t.pairs + t.missing_pairs >= (semantic ? 500 : 100))
    && (t.events + t.missing_pairs >= (semantic ? 100 : 30));
});
const testReady = computed(() => {
  const s = status.value;
  return s && s.test_groups >= 100 && s.test_events >= 30 && s.compressed_groups >= 100 && s.compressed_events >= 30;
});
let ticket = 0;

function ask(action: Job | Change) {
  if (busy.value || pending.value) return;
  real.value = false;
  pending.value = action;
}
function dismiss() {
  real.value = false;
  pending.value = undefined;
}
async function update(next: PersonalStatus) {
  status.value = next;
  if (lib.page?.seq !== next.seq) await lib.load();
  await lib.refreshStats();
}
function reload() {
  if (busy.value) return;
  issue.value = "";
  dismiss();
  return lib.run("核对训练与评估状态", async () => {
    status.value = undefined;
    await update(await lib.call<PersonalStatus>("preference_status"));
  });
}
function stop() {
  ticket++;
  clear();
  void reload();
}
async function compute(action: Job) {
  const s = status.value;
  if (!s || s.paused || busy.value || pending.value !== action) return;
  if (action === "fit" && (!canFit.value || !s.dev_groups)) return;
  if (action === "test" && (!s.candidate?.current || s.candidate.test || !real.value || !testReady.value)) return;
  const candidate = action === "test" ? s.candidate : null;
  const kind = candidate?.branch ?? branch.value;
  const id = ++ticket;
  issue.value = "";
  working.value = action;
  dismiss();
  await start(action === "fit" ? "preference_fit" : "preference_test", async () => {
    let revision = null;
    if (kind === "semantic" || s.source === "semantic") {
      const config = await lib.call<LocalConfig>("vision_status");
      if (!config.installed) throw new Error("请先选择同版离线语义模型包。");
      revision = config.revision;
    }
    return candidate ? {
      seq: s.seq, model_key: candidate.model_key, report_digest: candidate.report_digest, revision, real_events: true,
    } : { seq: s.seq, branch: kind, revision };
  });
  if (ticket !== id) return;
  const reply = result.value;
  if (reply) await lib.run("同步评估状态", () => update(reply));
  else {
    const message = error.value;
    await reload();
    if (ticket === id) issue.value = message;
  }
}
function commit(action: Change) {
  const s = status.value;
  if (!s || busy.value || pending.value !== action) return;
  const run = action === "activate" ? s.candidate : action === "rollback" ? s.active : null;
  if (action !== "forget" && (!run?.model_key || !run.report_digest)) return;
  if (action === "activate" && (s.paused || !run?.current || !run.eligible || !run.test?.eligible)) return;
  dismiss();
  issue.value = "";
  return lib.run("更新本库个人排序", async () => {
    status.value = undefined;
    const next = await lib.call<PersonalStatus>("preference_" + action, {
      seq: s.seq, operation_id: crypto.randomUUID(),
      ...(run ? { model_key: run.model_key, report_digest: run.report_digest } : {}),
    });
    await update(next);
  });
}

onMounted(reload);
onUnmounted(() => { ticket++; });
</script>

<style scoped>
.task { position: sticky; top: 0; padding: 10px; background: var(--bg-panel); z-index: 2; }
</style>
