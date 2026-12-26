<template>
  <div class="lib-screen">
    <section class="lib-sheet lib-stack">
      <div class="lib-row">
        <h1>发布到 Immich</h1>
        <button class="lib-tail" :disabled="lib.busy" @click="refresh">刷新本地记录</button>
      </div>
      <p class="lib-muted">只在绑定和执行已确认的计划时连接服务器。勾选不会替代精选，发布结果也不能代替原件备份。</p>

      <div class="lib-box lib-stack">
        <h2>目标与权限</h2>
        <div class="lib-row">
          <label>服务器
            <select v-model="revision" aria-label="发布目标" :disabled="lib.busy">
              <option value="">绑定新目标</option>
              <option v-for="b in bindings" :key="b.binding_rev" :value="b.binding_rev">
                {{ b.endpoint.api_base }} · {{ b.probe.account_id }} · {{ b.endpoint.destination_id }}
              </option>
            </select>
          </label>
          <button v-if="target" :disabled="lib.busy" @click="rotating = !rotating">
            {{ rotating ? "放弃重新绑定" : "重新核对或更换凭据…" }}
          </button>
        </div>
        <div v-if="!target || rotating" class="lib-stack">
          <div class="lib-row">
            <label>HTTPS 地址
              <input type="url" aria-label="Immich 地址" placeholder="https://photos.example.org/api"
                v-model.trim="url" :disabled="lib.busy || !!target" autocomplete="off" spellcheck="false">
            </label>
            <button :disabled="lib.busy || !validUrl" @click="bind">打开系统凭据窗口并只读核对</button>
          </div>
          <p class="lib-muted">仅填写可信服务器地址及挂载路径。API Key 在系统窗口中输入，由系统凭据管理器保存。</p>
          <p v-if="target" class="lib-warning">重新绑定成功会撤销此目标旧版本的待发布任务。更换服务器请另建目标。</p>
        </div>
        <template v-if="target">
          <p class="lib-text">实例 {{ target.probe.instance_id || "未核实" }} · 版本 {{ target.probe.version || "未知" }} · 账户 {{ target.probe.account_id || "未核实" }}</p>
          <p class="lib-text lib-muted">
            {{ target.probe.partners_clear ? "无伙伴暴露" : "伙伴关系未通过" }} ·
            {{ target.probe.permissions_ok ? "权限已核实" : "权限未核实" }} ·
            {{ target.probe.compatibility.contract || "尚无兼容证据" }} ·
            {{ target.probe.compatibility.isolated ? "隔离测试" : target.probe.compatibility.server_restore_verified ? "该版本已通过隔离恢复测试" : "该版本未通过隔离恢复测试" }}
          </p>
          <p v-if="!writable(target)" class="lib-warning">仅限只读核对。此部署尚未通过全部发布条件，可先使用「本地导出」。</p>
          <template v-else>
            <p class="lib-muted">已验证类型　{{ target.probe.compatibility.supported.map(k => kinds[k] || k).join("、") }}</p>
            <div class="lib-row" aria-label="动态照片兼容性">
              <span v-for="f in dynamicFormats" :key="f.kind">
                {{ f.label }}<b v-if="target.probe.compatibility.supported.includes(f.kind)" class="lib-good">已验证</b>
                <span v-else class="lib-muted">未验证</span>
              </span>
            </div>
            <p v-if="missingFormats" class="lib-muted">未验证的类型不会上传。若已升级应用或服务器，可选择「重新核对或更换凭据…」更新兼容性。</p>
          </template>
          <label>本人私有相册
            <select v-model="albumId" aria-label="目标相册" :disabled="lib.busy || rotating || !writable(target)">
              <option value="">请选择相册并核对 ID</option>
              <option v-for="(a,n) of target.probe.albums" :key="n" :value="a.id" :disabled="!albums?.has(a.id)">
                {{ a.name }} · {{ a.id }}{{ albums?.has(a.id) ? "" : "（未通过）" }}
              </option>
            </select>
          </label>
        </template>
      </div>

      <div class="lib-box lib-stack">
        <h2>选择原件</h2>
        <div class="lib-row">
          <label>候选范围
            <select aria-label="发布范围" v-model="scope" :disabled="lib.busy">
              <option value="page">当页精选（{{ selected.length }} 组）</option>
              <option value="checked">跨页勾选（{{ lib.checked.size }} 组）</option>
            </select>
          </label>
          <label><input type="checkbox" v-model="raw" :disabled="lib.busy || !target?.probe.compatibility.supported.includes('raw')">只发 RAW</label>
          <button :disabled="lib.busy || !mayPlan || !candidates.length" @click="preview(candidates)">预演发布</button>
        </div>
        <p class="lib-muted">只发布预演列出的精选成员。JPEG + RAW 默认只发 JPEG。动态照片按组核对，附带的 RAW 和侧车文件留在本地，配对未通过时不会单发静图。</p>
      </div>

      <div v-if="plan" class="lib-box lib-stack">
        <h2>预演清单 · {{ plan.items.length }} 组 · {{ files.length }} 件 · {{ sizeText(total) }}</h2>
        <p class="lib-text">{{ plan.api_base }} · 账户 {{ plan.account_id }} · 私有相册 {{ plan.album.name }}（{{ plan.album.id }}）</p>
        <p class="lib-text">计划摘要　{{ plan.digest }}</p>
        <details class="lib-text lib-muted">
          <summary>计划、图库与绑定版本</summary>
          <p>{{ plan.plan_id }} · 图库 {{ plan.library_id }} · 实例 {{ plan.epoch }}</p>
          <p>目标 {{ plan.destination_id }} · 绑定 {{ plan.binding_rev }} · 相册所有者 {{ plan.album.owner_id }}</p>
        </details>
        <div class="lib-table">
          <table>
            <thead><tr><th>资产及决定版本</th><th>文件、角色与校验信息</th><th>资格</th></tr></thead>
            <tbody>
              <tr v-for="c in plan.items" :key="c.item_id">
                <td>{{ names.get(c.asset_id) || c.asset_id }} · v{{ c.asset_rev }} / {{ c.decision_rev }}
                  <details><summary>标识</summary>{{ c.asset_id }} · {{ c.item_id }}</details>
                </td>
                <td>
                  <details v-for="f in c.parts" :key="f.file_id">
                    <summary>
                      {{ names.get(c.asset_id + "/" + f.file_id) || f.file_id }} · {{ roleNames[f.role] || f.role }} · {{ f.ext.toUpperCase() }} · {{ sizeText(f.bytes) }}
                      <strong v-if="f.publication_cid" class="lib-warning"> · 更换配对标识</strong>
                    </summary>
                    <p>{{ f.file_id }} · {{ f.ext }} · {{ f.bytes }} B · {{ f.source_identity }} · {{ f.modified_ms }} ms</p>
                    <p>原件 SHA-256 {{ f.sha256 }}</p><p>原件 SHA-1 {{ f.publication_cid ? f.original_sha1 || "暂无摘要" : f.sha1 }}</p>
                    <template v-if="f.published_sha256">
                      <p>发布副本 SHA-256 {{ f.published_sha256 }}</p>
                      <p>发布副本 SHA-1 {{ f.sha1 }}</p>
                    </template>
                    <template v-if="f.role === 'embedded' && f.embedded_motion_sha256">
                      <p>内嵌 MP4 · SHA-256 {{ f.embedded_motion_sha256 }}</p>
                      <p>内嵌 MP4 · SHA-1 {{ f.embedded_motion_sha1 }}</p>
                    </template>
                  </details>
                  <span v-if="!c.parts.length" class="lib-muted">无可发布成员</span>
                </td>
                <td v-if="blockedReason(c, target)" class="lib-warning">{{ blockedReason(c, target) }}</td>
                <td v-else class="lib-good">{{ c.kind && kinds[c.kind] }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <div v-if="dynamic.length" class="lib-text">
          <p>其中 {{ dynamic.length }} 组动态照片。双文件先发视频再关联静图，内嵌动态发送单个原件。配对核实后只把照片加入相册。</p>
          <p class="lib-warning">关联后视频不再单独显示在时间线上。若已有独立视频，需先核对，避免误关联。中断时可能只上传了部分成员。</p>
        </div>
        <p v-if="remapped" class="lib-warning">为避免 Immich 自动关联其他照片，{{ remapped }} 个文件将使用更换配对标识的发布副本。照片和视频不转码，副本校验摘要会变化，本地原件和备份保持不变。</p>
        <p class="lib-warning">文件可能含 GPS、拍摄时间和人物信息。确认后会发送查重摘要，上传缺失文件并加入相册，照片也可能显示在时间线中。</p>
        <p v-if="expired" class="lib-warning">授权已过期，请重新预演。</p>
        <div v-else-if="allowed.length !== plan.items.length" class="lib-row">
          <span class="lib-warning">有 {{ plan.items.length - allowed.length }} 组被阻止，不能确认整批。</span>
          <button :disabled="lib.busy || !allowed.length" @click="preview(allowed)">仅用可发布项重新预演</button>
        </div>
        <template v-else>
          <label><input type="checkbox" :disabled="lib.busy" v-model="accepted">已逐项核对文件、账户和相册，{{ remapped ? "同意更换发布副本的配对标识，" : "" }}授权至 {{ time(plan.expires_at) }}</label>
          <div class="lib-row">
            <button class="lib-primary" :disabled="lib.busy || !confirmable" @click="commit">确认并发布</button>
          </div>
        </template>
      </div>

      <h2>发布记录</h2>
      <p class="lib-muted">撤销可阻止后续请求，已发出的请求仍可能生效，远端已有内容不会被删除。遇到结果未知或中断，请先对账。过期或待人工核对的项目请核实远端后重新预演。</p>
      <p v-if="!reports.length" class="lib-muted">暂无已确认的计划。</p>
      <article v-for="{ report: r, rows } in histories" :key="r.plan.plan_id" class="lib-box lib-stack">
        <p class="lib-text">{{ r.plan.api_base }} · {{ r.plan.account_id }} · {{ r.plan.album.name }}（{{ r.plan.album.id }}）</p>
        <p class="lib-muted lib-text">摘要 {{ r.plan.digest }} · 授权至 {{ time(r.plan.expires_at) }}{{ r.plan.expires_at <= now ? "（已过期）" : "" }}</p>
        <div class="lib-row">
          <span aria-live="polite">已核验 {{ rows.filter(i => i.verified).length }} / {{ rows.length }} 组</span>
          <button :disabled="lib.busy || !resumable(r)" @click="resume(r)">继续发布与对账</button>
          <button :disabled="!r.items.some(canCancel) || cancelDisabled(r)" @click="cancel(r)">整批撤销</button>
          <span v-if="active === r.plan.plan_id && stopping" role="status">
            正在撤销{{ cancelItem ? "所选项" : "整批" }}，请等待撤销记录保存后再操作。
            {{ signalDelayed ? "暂未确认中断，当前请求仍可能完成。" : "" }}
          </span>
        </div>
        <div class="lib-table">
          <table>
            <thead><tr><th>资产</th><th>状态</th><th>远端记录及核对时间</th><th>操作</th></tr></thead>
            <tbody>
              <tr v-for="i of rows" :key="i.item_id">
                <td>{{ names.get(i.asset_id) || i.asset_id }}<p class="lib-muted" v-if="i.kind">{{ kinds[i.kind] || i.kind }}{{ i.remapped ? " · 发布副本" : "" }}</p></td>
                <td>
                  {{ i.label }}{{ i.revoked && i.state !== "cancelled" ? " · 已撤销" : "" }}
                  <p v-if="i.reason" class="lib-warning">{{ i.reason }}</p>
                  <p v-if="i.dynamic && !i.verified" class="lib-muted">配对或入册尚未核实</p>
                  <p v-if="!i.revoked && i.next_run > now">请在 {{ time(i.next_run) }} 后继续</p>
                </td>
                <td>
                  <template v-if="i.dynamic">
                    <p>静图 · {{ i.remote_id || "暂无回执" }}</p>
                    <p>视频 · {{ i.motion_id || "暂无回执" }}</p>
                  </template>
                  <template v-else>{{ i.remote_id || "—" }}</template>
                  <p v-if="i.checked_at">{{ time(i.checked_at) }}</p>
                </td>
                <td><button :disabled="!canCancel(i) || cancelDisabled(r)" @click="cancel(r,i.item_id)">
                  {{ active === r.plan.plan_id && stopping && (!cancelItem || cancelItem === i.item_id) && canCancel(i) ? "正在撤销…" : "撤销此项" }}
                </button></td>
              </tr>
            </tbody>
          </table>
        </div>
      </article>
    </section>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { cancelCatalog, keyOf, roleNames, sizeText, type AssetKey } from "../../lib/catalog";
import {
  blockedReason, canCancel, dynamicFormats, eligibleAlbums, historyRows, isDynamic, kinds, matchesPlan, matchesSelection,
  ready, time, writable, type Binding, type Preview, type Report,
} from "./publish";

const lib = useCatalogStore();
const bindings = shallowRef<Binding[]>([]);
const reports = shallowRef<Report[]>([]);
const histories = computed(() => reports.value.map(report => ({ report, rows: historyRows(report) })));
const plan = shallowRef<Preview>();
const revision = ref(""), albumId = ref(""), url = ref("");
const accepted = ref(false), raw = ref(false), rotating = ref(false);
const scope = ref(lib.checked.size ? "checked" : "page");
const byRevision = computed(() => new Map(bindings.value.map(binding =>
  [binding.binding_rev, { binding, albums: eligibleAlbums(binding) }] as const)));
const target = computed(() => byRevision.value.get(revision.value)?.binding);
const albums = computed(() => byRevision.value.get(revision.value)?.albums);
const missingFormats = computed(() => dynamicFormats.some(f => !target.value?.probe.compatibility.supported.includes(f.kind)));
const validUrl = computed(() => /^https:\/\/[^/?#@\\%\s]+(?:\/[^?#@\\%\s]*)?$/i.test(url.value));
const selected = computed(() => lib.page?.items.filter(a => a.decision === "select") || []);
const candidates = computed(() => scope.value === "checked" ? [...lib.checked.values()] : selected.value);
const names = computed(() => {
  const map = new Map<string, string>();
  for (const a of [...lib.checked.values(), ...lib.page?.items || []]) {
    map.set(a.asset_id, a.members[0]?.name || a.asset_id);
    for (const f of a.members) map.set(a.asset_id + "/" + f.file_id, f.name);
  }
  return map;
});
const allowed = computed(() => plan.value?.items.filter(i => !blockedReason(i, target.value)) || []);
const dynamic = computed(() => allowed.value.filter(i => isDynamic(i.kind)));
const files = computed(() => allowed.value.flatMap(i => i.parts));
const remapped = computed(() => files.value.filter(f => f.publication_cid).length);
const total = computed(() => files.value.reduce((n, f) => n + f.bytes, 0));
const clock = () => Math.floor(Date.now() / 1000);
const now = ref(clock());
const timer = window.setInterval(() => { now.value = clock(); }, 1000);
onUnmounted(() => window.clearInterval(timer));
const expired = computed(() => !plan.value || plan.value.expires_at <= now.value);
const mayPlan = computed(() => target.value && !rotating.value && writable(target.value) && albums.value?.has(albumId.value));
function bound(p: Preview) {
  const entry = byRevision.value.get(p.binding_rev);
  if (!entry) return false;
  const b = entry.binding;
  return p.library_id === lib.session?.library_id && p.epoch === lib.session?.epoch &&
    writable(b) && b.endpoint.destination_id === p.destination_id && b.endpoint.api_base === p.api_base &&
    p.account_id === b.probe.account_id && p.album.private && p.album.owner_id === p.account_id &&
    entry.albums.get(p.album.id)?.name === p.album.name;
}
const confirmable = computed(() => {
  const p = plan.value;
  return p && mayPlan.value && bound(p) && !expired.value && accepted.value &&
    p.binding_rev === revision.value && p.album.id === albumId.value &&
    p.items.length > 0 && p.items.length === allowed.value.length && p.items.every(i => i.parts.length > 0);
});
function reset() { plan.value = undefined; accepted.value = false; }
watch([albumId, scope, raw, rotating], reset);
watch(revision, () => {
  reset();
  rotating.value = false;
  raw.value = false;
  albumId.value = "";
  url.value = target.value?.endpoint.api_base || "";
});

async function reload() {
  bindings.value = await lib.call<Binding[]>("publish_targets");
  if (!target.value) revision.value = bindings.value[0]?.binding_rev || "";
  reports.value = (await lib.call<Report[]>("publications")).filter(r => r.confirmed);
}
async function refreshLibrary() {
  await lib.refreshStats();
  if (lib.stats?.change_seq !== lib.page?.seq) await lib.load();
}
function refresh() {
  return lib.run("读取发布记录", async () => { reset(); await reload(); });
}
onMounted(refresh);
function bind() {
  if (!validUrl.value) return;
  return lib.run("只读核对 Immich", async () => {
    reset();
    const b = await lib.call<Binding>("publish_bind", {
      operation_id: crypto.randomUUID(), api_base: url.value, destination_id: target.value?.endpoint.destination_id,
    });
    await reload();
    revision.value = b.binding_rev;
    await refreshLibrary();
  });
}
function preview(items: AssetKey[]) {
  if (!mayPlan.value || !items.length) return;
  const chosen = items.map(keyOf);
  return lib.run("预演发布", async () => {
    reset();
    const draft = await lib.call<Preview>("publish_plan", {
      operation_id: crypto.randomUUID(), binding_rev: revision.value, album_id: albumId.value,
      selected: chosen, raw: raw.value,
    });
    if (!bound(draft) || draft.binding_rev !== revision.value || draft.album.id !== albumId.value ||
        !matchesSelection(draft, chosen, raw.value)) throw new Error("预演与选定的原件或发布目标不一致，请刷新并重新预演。");
    plan.value = draft;
    await refreshLibrary();
  });
}

const active = ref("");
const stopping = ref(false);
const signalDelayed = ref(false);
const cancelItem = ref<string>();
let operation = "";
let cancelRetry: number | undefined;
onUnmounted(() => window.clearTimeout(cancelRetry));
function record(r: Report) {
  reports.value = [r, ...reports.value.filter(other => other.plan.plan_id !== r.plan.plan_id)];
  return r;
}
function resumable(r: Report) { return bound(r.plan) && ready(r, now.value); }
function cancelDisabled(r: Report) { return stopping.value || (lib.busy && active.value !== r.plan.plan_id); }
async function revoke(plan_id: string, item_id?: string) {
  record(await lib.call<Report>("publish_cancel", { operation_id: crypto.randomUUID(), plan_id, item_id }));
}
// The cancel IPC may arrive before the native advance operation registers.
// A single scope owns this interruption until its durable receipt returns.
// Each attempt must still target that exact session, plan, operation and item.
function interrupt(session: string, plan: string, op: string, item?: string) {
  const pending = () => stopping.value && active.value === plan && lib.session?.session === session &&
    operation === op && cancelItem.value === item;
  let attempts = 0;
  async function signal() {
    if (!pending()) return;
    attempts++;
    try { await cancelCatalog(session, op, item); }
    catch {
      if (!pending()) return;
      if (attempts < 60) cancelRetry = window.setTimeout(signal, 50);
      else signalDelayed.value = true;
    }
  }
  void signal();
}
function cancel(r: Report, item_id?: string) {
  if (cancelDisabled(r)) return;
  const plan_id = r.plan.plan_id;
  if (active.value === plan_id) {
    stopping.value = true;
    cancelItem.value = item_id;
    if (lib.session && operation) interrupt(lib.session.session, plan_id, operation, item_id);
    return;
  }
  return lib.run("撤销发布", async () => { await revoke(plan_id, item_id); await refreshLibrary(); });
}
async function advance(report: Report) {
  const plan_id = report.plan.plan_id;
  active.value = plan_id;
  try {
    let r = record(report);
    // This is a bounded foreground action. Never poll while waiting for a retry
    // deadline, resume on mount or advance unrelated plans.
    for (let n = 0; n < 10 * report.items.length && !stopping.value && bound(r.plan) && ready(r, clock()); n++) {
      operation = crypto.randomUUID();
      const next = await lib.call<Report>("publish_advance", { operation_id: operation, plan_id });
      if (!matchesPlan(next, report.plan)) throw new Error("发布回执与已确认的计划不一致，请核对发布记录。");
      r = record(next);
      operation = "";
    }
  } finally {
    operation = "";
    window.clearTimeout(cancelRetry);
    try {
      // Persist even if the interruption raced completion or lost its reply.
      if (stopping.value) await revoke(plan_id, cancelItem.value);
    } finally {
      active.value = "";
      stopping.value = false;
      signalDelayed.value = false;
      cancelItem.value = undefined;
      await reload();
      await refreshLibrary();
    }
  }
}
function resume(r: Report) {
  if (resumable(r)) return lib.run("继续发布与对账", () => advance(r));
}
function commit() {
  if (!plan.value || !confirmable.value) return;
  const frozen = plan.value;
  const { plan_id, digest } = frozen;
  return lib.run("确认并发布", async () => {
    reset();
    let report: Report;
    try {
      report = await lib.call<Report>("publish_commit", { operation_id: crypto.randomUUID(), plan_id, digest });
      if (!matchesPlan(report, frozen)) throw new Error("发布回执与已确认的计划不一致，请核对发布记录。");
    } catch (reason) {
      // Losing a reply does not prove that the confirmation failed. Recover
      // the local status without starting any potentially authorized request.
      await reload();
      await refreshLibrary();
      throw reason;
    }
    await advance(report);
  });
}
</script>

<style scoped>
select, input[type="url"] { max-width: 100%; }
input[type="url"] { width: min(26rem, 65vw); }
summary { cursor: pointer; }
td, details, label { overflow-wrap: anywhere; min-width: 0; }
</style>
