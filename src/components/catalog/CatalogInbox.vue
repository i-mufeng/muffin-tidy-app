<template>
  <section id="catalog-inbox" class="lib-screen">
    <div class="lib-sheet lib-stack">
      <h1>无线收件箱</h1>
      <p class="lib-muted">
        由手机或同步工具把照片和完成清单送到独立的私有目录。此处只读取已同步到本机的文件，
        不会启动网络服务、后台监听或删除来源。请让此目录与 Immich 扫描目录分开。
      </p>
      <div class="lib-box lib-stack">
        <FolderField v-model="folder" label="选择收件箱目录" hint="本机已同步的目录，不能包含图库索引或原片" />
        <div class="lib-row">
          <button class="lib-primary" :disabled="lib.busy || !folder" @click="scan">读取批次清单</button>
          <button v-if="lib.cancellable" :disabled="lib.stopping" @click="lib.stop()">
            {{ lib.stopping ? "等待当前文件完成…" : "暂停收件" }}
          </button>
          <button v-else :disabled="lib.busy || !folder" @click="folder = null">停止使用此目录</button>
        </div>
        <details>
          <summary>目录和完成清单怎么准备？</summary>
          <p>每批使用独立目录，如 phone01/20261220/files/DCIM/a.jpg。先传完 files 中所有文件，最后在 files 旁放置 complete.json。</p>
          <p>清单版本为 1，写明设备编号、批次编号以及每个文件相对于 files 的路径、字节数和 SHA-256。已有批次不可增删文件，补充照片请使用新批号。</p>
          <p>这里会先检查整批文件，再逐件接收和回读。接收回执只能证明当时已在此图库核验，不证明手机相册完整，也不能代替独立备份。</p>
        </details>
      </div>
      <template v-if="listing">
        <h2>本次读取 · {{ listing.rows.length }} 个批次</h2>
        <dl class="lib-metrics">
          <div><dt>待收件上限</dt><dd>{{ sizeText(listing.pending_bytes) }}</dd></div>
          <div><dt>收件盘可用</dt><dd>{{ sizeText(listing.inbox_free) }}</dd></div>
          <div><dt>原片盘可用</dt><dd>{{ sizeText(listing.media_free) }}</dd></div>
          <div><dt>索引盘可用</dt><dd>{{ sizeText(listing.index_free) }}</dd></div>
        </dl>
        <p v-if="listing.capacity_warning" class="lib-warning" role="status">
          预留容量偏低。收件盘建议至少留出 2 GiB 或一轮待收件容量，原片盘和索引盘也需有足够空间。离线积压不含尚未同步到本机的文件。
        </p>
        <p v-if="listing.skipped" class="lib-warning">另有 {{ listing.skipped }} 项未识别，请核对目录层级和编号。</p>
        <p v-if="!listing.rows.length" class="lib-muted">未发现设备批次。手机完成同步后，请再次读取清单。</p>
        <p v-else class="lib-muted">“待核验”仅表示读到了清单。确认接收后才会检查文件是否齐全。暂停后已核验的原件会保留。</p>

        <article v-for="row of listing.rows" :key="row.submission.device_id + '/' + row.submission.batch_id" class="lib-box lib-stack">
          <div class="lib-row">
            <h2 class="lib-text">{{ row.submission.device_id }} / {{ row.submission.batch_id }}</h2>
            <span :class="row.receipt ? 'lib-good' : row.reason ? 'lib-warning' : 'lib-muted'">{{ labels[row.state] }}</span>
            <button v-if="row.state === 'ready' || row.state === 'paused'" class="lib-tail"
              :disabled="lib.busy" @click="pending = row">
              {{ row.state === "paused" ? "继续收件…" : "核对批次…" }}
            </button>
            <button v-if="row.receipt" class="lib-tail" :disabled="lib.busy" @click="receive(row)">重新核验本地回执</button>
          </div>
          <p v-if="row.reason" class="lib-warning">{{ row.reason }}</p>
          <template v-if="row.submission.manifest_digest">
            <div class="lib-row">
              <span>{{ row.files }} 件 · {{ sizeText(row.bytes) }}</span>
              <span v-if="!row.receipt" class="lib-muted">待收件上限 {{ sizeText(row.remaining_bytes) }}</span>
            </div>
            <small class="lib-muted lib-text">清单摘要 {{ row.submission.manifest_digest }}</small>
          </template>
          <div v-if="pending === row" class="lib-stack">
            <p>确认将此批次清单内的文件接收到本地图库。原件会进入待备份队列，手机文件请继续保留。</p>
            <div class="lib-row">
              <button class="lib-primary" :disabled="lib.busy" @click="receive(row)">确认接收此批次</button>
              <button :disabled="lib.busy" @click="pending = null">暂不接收</button>
            </div>
          </div>
          <details v-if="row.receipt">
            <summary>查看当时的本地回执</summary>
            <p>核验时间 {{ new Date(row.receipt.accepted_at * 1000).toLocaleString() }}</p>
            <p class="lib-muted">请保留手机文件，另行核对手机端完整性和备份状态。</p>
            <pre class="lib-text">{{ JSON.stringify(row.receipt, null, 2) }}</pre>
          </details>
        </article>
      </template>
    </div>
  </section>
</template>

<script setup lang="ts">
import { ref, shallowRef, watch } from "vue";
import { type Folder, sizeText } from "../../lib/catalog";
import { useCatalogStore } from "../../stores/catalog";
import FolderField from "./FolderField.vue";

interface Submission { device_id: string; batch_id: string; manifest_digest: string }
interface Receipt {
  receipt_id: string; library_id: string; submission: Submission; import_id: string;
  files: number; bytes: number; accepted_at: number;
}
const labels = { ready: "待核验", paused: "待继续", waiting: "等待同步", blocked: "无法接收", received: "已有回执" };
interface Row {
  submission: Submission; files: number; bytes: number; remaining_bytes: number;
  state: keyof typeof labels; reason: string | null; receipt: Receipt | null;
}
interface Listing {
  rows: Row[]; skipped: number; inbox_free: number; media_free: number; index_free: number;
  pending_bytes: number; capacity_warning: boolean;
}
const lib = useCatalogStore();
const folder = ref<Folder | null>(null);
const listing = shallowRef<Listing>();
const pending = shallowRef<Row | null>(null);
function reset() {
  listing.value = undefined;
  pending.value = null;
}
watch(folder, reset);
async function read(source: string) {
  reset();
  listing.value = await lib.call<Listing>("inbox_list", { source });
}
function scan() {
  const source = folder.value?.token;
  if (source) return lib.run("读取设备批次清单", () => read(source));
}
function receive(row: Row) {
  const source = folder.value?.token;
  if (!source || !listing.value?.rows.includes(row) || (!row.receipt && pending.value !== row)) return;
  return lib.run(row.receipt ? "重新核验本地原件" : "核验来源、接收并回读原件", async () => {
    pending.value = null;
    const submission = row.submission;
    try {
      const result = await lib.intake<Receipt>("receive_batch", { source, submission });
      if (result.library_id !== lib.session?.library_id || result.submission.device_id !== submission.device_id ||
        result.submission.batch_id !== submission.batch_id || result.submission.manifest_digest !== submission.manifest_digest ||
        (row.receipt && row.receipt.receipt_id !== result.receipt_id)) throw new Error("回执不匹配，请重新读取批次清单");
      lib.notice = (row.receipt ? "已重新核验本地原件" : "已核验接收 " + result.files + " 件") + "。请保留手机文件并独立备份。";
    } finally {
      // The writer may have committed part of the journal before cancellation
      // or a lost response. Never reuse the old confirmation after a retry.
      await lib.load();
      await lib.refreshStats();
      await read(source);
    }
  });
}
</script>

<style scoped>
details p, pre { margin-top: 8px; }
pre { white-space: pre-wrap; overflow-wrap: anywhere; font-size: 12px; }
</style>
