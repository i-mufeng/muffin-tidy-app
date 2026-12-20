<template>
  <section class="lib-box lib-stack">
    <div class="lib-row">
      <h2>手机分批接收</h2>
      <button :disabled="lib.busy" @click="toggle">{{ opened ? "收起设备接收" : "打开设备接收" }}</button>
    </div>
    <template v-if="opened">
      <p class="lib-warning">仅核验本地副本，设备端未核验。不会删除手机文件。Windows Shell 流尚未通过真机验收，建议保留原有整批导入或手工复制流程。</p>
      <p v-if="!supported" class="lib-muted">此系统不支持 USB 分批接收，请复制到电脑后选择来源目录。</p>
      <template v-else>
        <div class="lib-row">
          <button :disabled="lib.busy" @click="browse([])">重新枚举设备</button>
          <button v-if="trail.length" :disabled="lib.busy" @click="browse(trail.slice(0,-1))">返回上层</button>
          <span class="lib-text">{{ trail[trail.length - 1]?.path || "便携设备" }}</span>
        </div>
        <p v-if="nodes && !nodes.length" class="lib-warning">没有可访问的项目，请检查 USB 连接，解锁手机并允许文件传输。</p>
        <div v-if="nodes?.length" class="choices lib-stack">
          <div class="lib-row" v-for="node of nodes" :key="node.token">
            <label v-if="trail.length" class="lib-text">
              <input type="checkbox" :disabled="lib.busy" :checked="selected.has(node.token)" @change="choose(node)">
              {{ node.name }}
            </label>
            <span v-else>{{ node.name }}</span>
            <button class="lib-tail" v-if="node.folder" :disabled="lib.busy" @click="browse([...trail,node])">
              打开 {{ node.name }}
            </button>
          </div>
        </div>
        <div class="lib-row">
          <strong>已勾选 {{ selected.size }} 项</strong>
          <button :disabled="lib.busy || !selected.size" @click="clear">清空设备选择</button>
          <label>接收方式
            <select aria-label="设备接收方式" v-model="resume" :disabled="lib.busy" @change="authorized = false">
              <option value="">新建批次</option>
              <option v-for="b of resumable" :value="b.batch_id" :key="b.batch_id">
                重连核对 {{ b.device }} · {{ b.batch_id }}
              </option>
            </select>
          </label>
        </div>
        <ul v-if="selected.size" class="lib-text">
          <li v-for="item of selected.values()" :key="item.token">{{ item.path }}</li>
        </ul>
        <p v-if="resume" class="lib-muted">请选择同一设备及相同范围。重连后将重读已收到的文件，再补齐缺件。目录或已接收内容有变化时请新建批次。</p>
        <p class="lib-muted">选中的目录会递归读取照片、视频、RAW 及侧车，父子重复选择只读一次。其他类型仅记录为排除。中断后已登记的原件仍保留。</p>
        <label><input type="checkbox" v-model="authorized" :disabled="lib.busy || !selected.size">
          已核对本次设备与范围，允许试用逐件接收
        </label>
        <div class="lib-row">
          <button class="lib-primary" :disabled="lib.busy || !authorized || !selected.size" @click="receive">确认设备接收</button>
          <button v-if="active" :disabled="stopping" @click="stop">{{ stopping ? "等待设备返回…" : "取消设备接收" }}</button>
        </div>
      </template>
      <div class="lib-row">
        <label>设备历史
          <select aria-label="设备历史" :disabled="lib.busy || !batches.length" :value="current?.batch_id" @change="select">
            <option v-for="b of batches" :value="b.batch_id" :key="b.batch_id">
              {{ b.device }} · {{ b.created_at }} UTC · {{ b.batch_id }}
            </option>
          </select>
        </label>
        <button :disabled="lib.busy" @click="refresh">刷新设备记录</button>
      </div>
      <template v-if="current">
        <p class="lib-text">{{ stateNames[current.state] || current.state }} · 已登记 {{ current.received }} / {{ current.total }} 项 · {{ current.batch_id }}</p>
        <p v-if="!current.enumeration_complete" class="lib-warning">设备枚举不完整，未列出的文件数量未知。解锁后请重新枚举并新建批次。</p>
        <div class="lib-table">
          <table>
            <thead><tr><th>原始层次与名称</th><th>实际落位与校验</th><th>读取状态</th><th>本地接收</th></tr></thead>
            <tbody>
              <tr v-for="item of records" :key="item.path">
                <td>{{ item.path }}</td>
                <td>{{ item.actual || "—" }}
                  <details v-if="item.sha256"><summary>{{ sizeText(item.bytes) }}</summary>SHA-256 {{ item.sha256 }}</details>
                </td>
                <td>{{ callbacks[item.callback] || item.callback }}</td>
                <td>{{ stateNames[item.outcome] || item.outcome }}<p v-if="item.error" class="lib-warning">{{ item.error }}</p></td>
              </tr>
            </tbody>
          </table>
        </div>
        <div class="lib-row" v-if="current.total > 100">
          <button :disabled="lib.busy || !offset" @click="page(offset-100)">设备记录上一页</button>
          {{ offset / 100 + 1 }} / {{ Math.ceil(current.total/100) }}
          <button :disabled="lib.busy || offset + 100 >= current.total" @click="page(offset+100)">设备记录下一页</button>
        </div>
      </template>
    </template>
  </section>
</template>

<script setup lang="ts">
import { computed, ref, shallowRef } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import { cancelCatalog, stateNames, sizeText, type Batch } from "../../lib/catalog";

interface Choice { token: string; path: string; name: string; folder: boolean }
interface History {
  batch_id: string; device: string; state: string; enumeration_complete: boolean;
  total: number; received: number; created_at: string;
}
interface Item {
  path: string; actual: string | null; bytes: number; callback: string;
  outcome: string; error: string | null; sha256: string | null;
}
const callbacks: Record<string,string> = {
  gap: "枚举缺口", excluded: "已排除", pending: "待接收", reading: "读取未完成", checking: "比对未完成",
  cancelled: "已取消", error: "读取异常", received: "已读回", matched: "重连内容一致",
};
const props = defineProps<{ update: (id?: string) => Promise<void> }>();
const lib = useCatalogStore();
const opened = ref(false), supported = ref(false), authorized = ref(false);
const active = ref(""), stopping = ref(false), resume = ref("");
const selected = ref(new Map<string,Choice>());
const trail = shallowRef<Choice[]>([]);
const nodes = shallowRef<Choice[]>();
const batches = shallowRef<History[]>([]);
const current = shallowRef<History>();
const records = shallowRef<Item[]>([]);
const offset = ref(0);
const resumable = computed(() => batches.value.filter(b => b.state !== "restored" && b.enumeration_complete));
function history<T>(args = {}) {
  return lib.call<T>("portable_history", { operation_id: crypto.randomUUID(), ...args });
}
async function details(b?: History, start = 0) {
  current.value = b;
  records.value = [];
  offset.value = start;
  if (b) records.value = await history<Item[]>({ batch_id: b.batch_id, offset: start });
}
async function reload(id?: string) {
  const data = await history<{ supported: boolean; batches: History[] }>();
  supported.value = data.supported;
  batches.value = data.batches;
  await details(data.batches.find(b => b.batch_id === id) || data.batches[0]);
}
function select(event: Event) {
  const key = (event.target as HTMLSelectElement).value;
  return lib.run("读取设备明细", () => details(batches.value.find(b => b.batch_id === key)));
}
function page(start: number) { return lib.run("读取设备明细", () => details(current.value, start)); }
function refresh() { return lib.run("读取设备记录", () => reload(current.value?.batch_id)); }
function toggle() {
  opened.value = !opened.value;
  reset();
  if (opened.value) return refresh();
}
function clear() { authorized.value = false; selected.value.clear(); }
function reset() { clear(); nodes.value = undefined; trail.value = []; resume.value = ""; }
function choose(node: Choice) {
  authorized.value = false;
  if (selected.value.has(node.token)) selected.value.delete(node.token);
  else selected.value.set(node.token, node);
}
function browse(path: Choice[]) {
  return lib.run("枚举设备", async () => {
    if (!path.length) clear();
    try {
      nodes.value = await lib.call<Choice[]>("portable_browse", {
        operation_id: crypto.randomUUID(), parent: path[path.length - 1]?.token,
      });
      trail.value = path;
    } catch (reason) { reset(); throw reason; }
  });
}
async function stop() {
  if (!active.value || stopping.value || !lib.session) return;
  const op = active.value;
  stopping.value = true;
  try { await cancelCatalog(lib.session.session, op); }
  catch (error) {
    if (active.value === op) { stopping.value = false; lib.error = String(error); }
  }
}
function receive() {
  if (!selected.value.size || !authorized.value) return;
  return lib.run("逐件接收设备原件", async () => {
    const operation_id = crypto.randomUUID();
    active.value = operation_id;
    let id: string | undefined;
    let failure: unknown;
    try {
      const report = await lib.call<Batch>("portable_receive", {
        operation_id, selection: [...selected.value.keys()], resume: resume.value || undefined, authorized: true,
      });
      id = report.batch_id;
    } catch (error) {
      failure = error;
    } finally {
      reset();
      active.value = "";
      stopping.value = false;
      try { await props.update(id); } catch (error) { failure ??= error; }
      try { await reload(id); } catch (error) { failure ??= error; }
    }
    if (failure != null) throw failure;
  });
}
</script>

<style scoped>
.choices { max-height: 18rem; overflow: auto; }
select, label, button { min-width: 0; max-width: 100%; overflow-wrap: anywhere; }
td, details { overflow-wrap: anywhere; }
</style>
