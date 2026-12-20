<template>
  <section class="lib-box lib-stack">
    <div class="lib-row">
      <h2>{{ local ? "磁盘仓库" : "HTTPS 仓库" }} · {{ target.repo_id.slice(0, 12) }}</h2>
      <span class="lib-tail" :class="{ 'lib-warning': target.failure }">{{ states[target.state] || target.state }}</span>
      <button class="lib-primary" :disabled="busy" @click="perform('protect_run')">{{ target.failure ? '立即重试' : '立即备份' }}</button>
    </div>
    <p class="lib-text lib-muted">{{ 'Disk' in target.destination ? target.destination.Disk : target.destination.Rest }}</p>
    <p v-if="!target.independent" class="lib-warning">与原片同盘、目标离线或无法确认物理盘独立性，暂不计入独立保护。</p>
    <p v-if="!local" class="lib-muted">HTTPS 回读只证明该仓库内容，异地和介质独立性需另行确认。</p>
    <p v-if="target.history.some(h => h.phase === 'review')" class="lib-warning">部分代次可能共用异常数据，已暂停计入覆盖。请逐代重新读回核验。</p>
    <p v-if="target.failure" class="lib-warning">{{ failures[target.failure] || '任务未完成，请核对目标' }}。连续失败 {{ target.attempts }} 次。</p>
    <dl class="lib-metrics">
      <div><dt>未保护文件</dt><dd>{{ target.pending_files }}</dd></div>
      <div v-if="target.pending_changes" class="lib-warning"><dt>图库记录</dt><dd>有未保护变更</dd></div>
      <div><dt>未保护决定</dt><dd>{{ target.pending_decisions }}</dd></div>
      <div><dt>当前可核验代次</dt><dd>{{ target.history.filter(h => h.phase === 'verified').length }}</dd></div>
    </dl>
    <div class="lib-muted">
      <p>最近尝试　{{ date(target.last_attempt) }}　上次读回成功　{{ date(target.last_verified) }}</p>
      <p v-if="target.settings.interval_hours">每 {{ target.settings.interval_hours }} 小时执行，下次计划　{{ target.next_due ? date(target.next_due) : "等待补跑" }}</p>
      <p v-else>自动调度已暂停，可手动备份。</p>
      <p v-if="target.latest">最新可用代次　{{ target.latest.generation_id }} · {{ target.latest.files }} 件</p>
      <p v-else class="lib-warning">尚无完整核验通过的恢复点。</p>
    </div>
    <details>
      <summary>调度与限速</summary>
      <div class="lib-stack settings">
        <div class="lib-row">
          <label>间隔（小时）<input type="number" min="0" max="8760" v-model.number="draft.interval_hours" :disabled="busy"></label>
          <label>上传 KiB/s<input type="number" min="0" max="1000000" v-model.number="draft.upload_kib" :disabled="busy"></label>
          <label>下载 KiB/s<input type="number" min="0" max="1000000" v-model.number="draft.download_kib" :disabled="busy"></label>
        </div>
        <p class="lib-muted">间隔填 0 暂停调度，速率填 0 不限速。开启计划后会自动发送本库全部已接收内容的加密副本。</p>
        <div class="lib-row">
          <button :disabled="busy || !valid" @click="perform('protect_configure')">保存计划</button>
          <button v-if="target.settings.interval_hours" :disabled="busy" @click="pause">暂停计划</button>
        </div>
      </div>
    </details>
    <details>
      <summary>重新绑定凭据</summary>
      <div class="lib-stack settings">
        <p class="lib-muted">仅核对当前仓库，成功后会更换本机的凭据引用。仓库身份和已有备份保持不变。已开启的自动计划将补跑。</p>
        <label v-if="!local"><input type="checkbox" v-model="authenticate" :disabled="busy">服务另需账号和密码</label>
        <div><button :disabled="busy" @click="rebind">用系统窗口重新核对</button></div>
      </div>
    </details>
    <div v-if="target.pending_files">
      <button :disabled="busy" @click="list(0)">查看未保护文件</button>
      <template v-if="gaps">
        <div class="lib-table">
          <table>
            <thead><tr><th>文件 ID</th><th>大小</th><th>关联资产</th></tr></thead>
            <tbody><tr v-for="gap in gaps.slice(0, size)" :key="gap.file_id">
              <td>{{ gap.file_id }}</td><td>{{ sizeText(gap.bytes) }}</td>
              <td>{{ gap.asset_ids.join("、") || '未组装' }}</td>
            </tr></tbody>
          </table>
        </div>
        <div class="lib-row">
          <button :disabled="busy || !offset" @click="list(offset - size)">上一页</button>
          <button :disabled="busy || gaps.length <= size" @click="list(offset + size)">下一页</button>
          <button @click="gaps = null">收起清单</button>
        </div>
      </template>
    </div>
    <div v-if="target.history.length" class="lib-stack">
      <label>检查代次
        <select v-model="chosen" :disabled="busy">
          <option v-for="g of target.history" :key="g.generation_id" :value="g.generation_id">
            {{ g.generation_id.slice(0, 8) }} · 变更 {{ g.through_seq }} · {{ states[g.phase] || g.phase }}
          </option>
        </select>
      </label>
      <template v-if="selected">
        <div class="lib-muted lib-text">
          <p>代次　{{ selected.generation_id }}</p>
          <p v-if="selected.snapshot_id">快照　{{ selected.snapshot_id }}</p>
          <p v-if="selected.card">索引　{{ selected.card.index_id }}</p>
          <p>最近核对　{{ date(selected.checked_at) }}　上次成功　{{ date(selected.verified_at) }}</p>
        </div>
        <div v-if="selected.card" class="lib-row">
          <button :disabled="busy" @click="perform('protect_verify')">重新读回核验</button>
        </div>
        <template v-if="selected.phase === 'verified' && selected.card">
          <p v-if="selected.detached_at || digest" class="lib-good">
            已导出独立引导{{ selected.detached_at ? "　" + date(selected.detached_at) : "" }}。请确认介质独立可读。
          </p>
          <p v-else class="lib-warning">引导尚未独立导出。请先导出并另存摘要，再进行脱机恢复演练。</p>
          <p>将加密索引与恢复引导另存至受信目录。请将引导摘要、仓库位置和密钥另行保管，定期进行空目录恢复演练。</p>
          <FolderField label="选择独立引导空目录" v-model="output" />
          <div><button :disabled="busy || !output" @click="exportIndex">导出加密索引</button></div>
        </template>
      </template>
      <label v-if="digest && selected?.phase === 'verified' && selected.card" class="lib-good">请独立保存此引导摘要
        <input type="text" readonly :value="digest" @focus="selectDigest">
      </label>
    </div>
  </section>
</template>

<script setup lang="ts">
import { computed, ref, shallowRef, watch } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { type Folder, sizeText } from "../../lib/catalog";
import { date, failures, selectDigest, states, type Gap, type Target } from "./protection";
import FolderField from "./FolderField.vue";
const props = defineProps<{ target: Target }>();
const emit = defineEmits<{ updated: [Target] }>();
const lib = useCatalogStore();
const local = computed(() => "Disk" in props.target.destination);
const authenticate = ref(!local.value);
const busy = computed(() => lib.busy || props.target.state === "running");
const draft = ref({ ...props.target.settings });
const valid = computed(() => [draft.value.interval_hours, draft.value.upload_kib, draft.value.download_kib]
  .every((n, i) => Number.isInteger(n) && n >= 0 && n <= (i === 0 ? 8760 : 1000000)));
const size = 30;
const offset = ref(0);
const gaps = shallowRef<Gap[] | null>(null);
const output = ref<Folder | null>(null);
const digest = ref("");
const chosen = ref(props.target.history[0]?.generation_id);
const selected = computed(() => props.target.history.find(g => g.generation_id === chosen.value));
watch(() => props.target.history[0]?.generation_id, (next, prior) => {
  if (next && (!chosen.value || chosen.value === prior) && !digest.value) chosen.value = next;
});
watch([() => props.target.last_attempt, () => props.target.pending_files], () => { gaps.value = null; });
watch([chosen, () => selected.value?.phase, () => selected.value?.card?.index_id],
  () => { output.value = null; digest.value = ""; });
function list(start: number) {
  return lib.run("查询缺件", async () => {
    gaps.value = await lib.call<Gap[]>("protect_missing", { target_id: props.target.target_id, offset: start, limit: size + 1 });
    offset.value = start;
  });
}
function rebind() {
  return lib.run("重新核对凭据和仓库身份", async () => {
    const updated = await lib.call<Target>("protect_rebind", { target_id: props.target.target_id,
      authenticate: !local.value && authenticate.value });
    emit("updated", updated);
    lib.notice = "已重新绑定凭据，请再次执行读回核验。";
  });
}
function pause() {
  draft.value = { ...props.target.settings, interval_hours: 0 };
  return perform("protect_configure");
}
function perform(action: "protect_run" | "protect_verify" | "protect_configure") {
  const { interval_hours, upload_kib, download_kib } = draft.value;
  const args = action === "protect_verify" ? { generation_id: chosen.value } :
    action === "protect_configure" ? { interval_hours, upload_kib, download_kib } : {};
  const title = { protect_run: "封代、写入及读回核验", protect_verify: "核验已有快照", protect_configure: "更新备份计划" };
  return lib.run(title[action], async () => {
    const updated = await lib.call<Target>(action, { target_id: props.target.target_id, ...args });
    emit("updated", updated);
    if (action === "protect_configure") draft.value = { ...updated.settings };
    else if (action === "protect_run" && updated.history.length) chosen.value = updated.history[0].generation_id;
  });
}
function exportIndex() {
  const token = output.value?.token;
  if (!token || !selected.value?.card) return;
  return lib.run("导出并核验独立索引", async () => {
    digest.value = "";
    digest.value = await lib.call<string>("protect_index", { target_id: props.target.target_id,
      generation_id: chosen.value, output: token });
    output.value = null;
  });
}
</script>

<style scoped>
.settings { margin-top: 12px; }
input[type=number] { display: block; width: 128px; max-width: 100%; }
select { max-width: 100%; }
</style>
