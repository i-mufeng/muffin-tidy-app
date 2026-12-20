<template>
  <div :class="{ 'lib-screen': !offline }">
    <section class="lib-stack" :class="{ 'lib-sheet': !offline }">
      <div v-if="!offline" class="lib-row">
        <h1>自动保护</h1>
        <button class="lib-tail" :disabled="lib.busy" @click="reload">刷新保护状态</button>
      </div>
      <p class="lib-muted">使用 Restic 0.20.0 加密仓库。密码仅在系统窗口输入，请另外保管仓库位置、密钥和恢复引导。</p>
      <p v-if="!offline" class="lib-muted">保护范围包括全部已接收原件、剔除项和筛选记录。系统仅在打开图库且相应目标可用时执行，错过的计划将在下次可用时补跑。请为暂存及恢复演练预留整库容量。</p>

      <ProtectionTarget v-for="target in targets" :key="target.target_id" :target="target" @updated="replace" />
      <div class="lib-box lib-stack">
        <h2>{{ offline ? '提取已核验代次' : '绑定备份仓库' }}</h2>
        <div class="lib-row">
          <button :disabled="lib.busy" :aria-pressed="!remote" @click="remote = false">本地磁盘</button>
          <button :disabled="lib.busy" :aria-pressed="remote" @click="remote = true">HTTPS 仓库</button>
        </div>
        <template v-if="remote">
          <label>Restic REST 地址
            <input type="text" v-model.trim="endpoint" placeholder="https://backup.example.org/library" autocomplete="off" spellcheck="false" :disabled="lib.busy">
          </label>
          <p class="lib-muted">仅填写不含凭据和查询参数的 HTTPS 服务地址。普通同步目录不能视为远端回读。</p>
          <label><input type="checkbox" v-model="authenticate" :disabled="lib.busy">服务另需账号和密码</label>
        </template>
        <FolderField v-else v-model="disk" label="选择仓库目录" hint="建议使用独立物理盘，避免活动同步目录" />
        <template v-if="offline">
          <FolderField v-model="index" label="选择独立引导目录" hint="包含 recovery.json 和加密索引" />
          <label>独立引导摘要<input type="text" v-model.trim="digest" :disabled="lib.busy" spellcheck="false" placeholder="另存的 64 位 SHA-256"></label>
          <FolderField v-model="output" label="选择提取空目录" hint="提取后为含原片与清单的明文快照" />
          <div>
            <button class="lib-primary" :disabled="lib.busy || !validDestination || !index || !output || !/^[0-9a-f]{64}$/i.test(digest)"
              @click="extract">提取并核验</button>
          </div>
          <div v-if="extracted" class="lib-text" role="status">
            <p class="lib-good">已核验 {{ extracted.files }} 件，代次 {{ extracted.generation_id }}</p>
            <p>请将下方快照摘要另存，进入「从快照恢复」，选择 {{ extracted.path }} 和两个新空目录。</p>
            <label>快照引导摘要<input type="text" readonly :value="extracted.digest" @focus="selectDigest"></label>
          </div>
        </template>
        <template v-else>
          <label><input type="checkbox" v-model="initialize" :disabled="lib.busy">在指定空目录初始化新仓库</label>
          <p v-if="initialize" class="lib-warning">将写入新的加密仓库配置。请核对目标，并在系统提示中设置单独保存的仓库密码。</p>
          <p v-else class="lib-muted">将核对已有仓库身份。绑定后默认仅手动执行，可按目标单独设置计划。</p>
          <div><button class="lib-primary" :disabled="lib.busy || !validDestination" @click="bind">
            {{ initialize ? '初始化并绑定' : '核对并绑定' }}
          </button></div>
        </template>
      </div>
    </section>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from "vue";
import { catalogCall, type Folder, type Snapshot } from "../../lib/catalog";
import { useCatalogStore } from "../../stores/catalog";
import FolderField from "./FolderField.vue";
import ProtectionTarget from "./ProtectionTarget.vue";
import { selectDigest, type Target } from "./protection";

const props = defineProps<{ offline?: boolean }>();
const lib = useCatalogStore();
const targets = shallowRef<Target[]>([]);
const remote = ref(false);
const endpoint = ref("");
const initialize = ref(false);
const authenticate = ref(false);
const disk = ref<Folder | null>(null), output = ref<Folder | null>(null), index = ref<Folder | null>(null);
const digest = ref("");
const extracted = shallowRef<Snapshot | null>(null);
const validDestination = computed(() => remote.value
  ? /^https:\/\/[a-z\d.-]+(?::\d+)?(?:\/[a-z\d_./-]*)?$/i.test(endpoint.value)
  : !!disk.value);
let ticket = 0;
let timer: ReturnType<typeof setInterval> | undefined;
watch([disk, remote, endpoint, digest, output, index, authenticate], () => { extracted.value = null; });
watch([remote, disk, endpoint], () => { initialize.value = false; });
function destination() {
  return remote.value ? { rest: endpoint.value, authenticate: authenticate.value } : { disk: disk.value?.token, authenticate: false };
}
function replace(target: Target) {
  ++ticket;
  const known = targets.value.some(t => t.target_id === target.target_id);
  targets.value = known ? targets.value.map(t => t.target_id === target.target_id ? target : t)
    : [...targets.value, target];
}
function bind() {
  return lib.run("核对备份仓库", async () => {
    const response = await lib.call<Target>("protect_bind", {
      ...destination(), initialize: initialize.value, interval_hours: 0, upload_kib: 0, download_kib: 0,
    });
    replace(response);
    initialize.value = false;
    endpoint.value = "";
    disk.value = null;
    lib.notice = "仓库已绑定。请执行首次备份并导出独立引导。";
  });
}
function extract() {
  if (!index.value || !output.value) return;
  const args = { ...destination(), index: index.value.token, digest: digest.value.toLowerCase(), output: output.value.token };
  return lib.run("提取并核验仓库快照", async () => {
    extracted.value = null;
    extracted.value = await catalogCall<Snapshot>("protect_extract", args);
  });
}
async function load() {
  const n = ++ticket;
  const session = lib.session?.session;
  const response = await lib.call<Target[]>("protect_status");
  if (n === ticket && session === lib.session?.session) targets.value = response;
}
function reload() { return lib.run("刷新保护状态", load); }
onMounted(() => {
  if (props.offline) return;
  void reload();
  timer = setInterval(() => {
    if (!lib.busy) void load().catch(() => { /* Manual refresh shows the error. */ });
  }, 15000);
});
onUnmounted(() => { ++ticket; clearInterval(timer); });
</script>
