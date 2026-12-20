<template>
  <section class="comparison lib-stack" aria-label="并排查看原图">
    <div class="lib-row">
      <h1>{{ blind ? "盲评这两张" : "并排查看原图" }}</h1>
      <button class="lib-tail" :disabled="lib.busy" @click="emit('back')">返回分组</button>
    </div>
    <p class="lib-muted">
      {{ blind ? "顺序已打乱，隐藏文件名与建议。两张照片所属的拍摄事件都将留作评估。" : "明确选择偏好后，这一对才会参与本地训练。" }}
      偏好不会改变筛选决定。可在同一模式下更新偏好，不能更换这对照片的评估用途。
    </p>
    <div class="pair">
      <article v-for="(asset,index) of pair" :key="asset.asset_id" class="lib-stack">
        <div class="crop">
          <img v-if="views" :src="views[index]" :alt="labels[index]" draggable="false">
          <p v-else>{{ failed ? "暂时无法查看原图" : "读取原图…" }}</p>
        </div>
        <small v-if="!blind">{{ asset.members[0]?.name }}</small>
        <button class="lib-primary" :disabled="!views || lib.busy" @click="prefer(asset)">偏好{{ labels[index] }}</button>
      </article>
    </div>
    <div class="lib-row">
      <label>同步缩放 {{ zoom }}×<input v-model.number="zoom" type="range" aria-label="同步缩放" min="1" max="16" step="1"></label>
      <label>水平位置<input v-model.number="x" type="range" aria-label="水平位置" min="0" max="1" step="0.01" :disabled="zoom === 1"></label>
      <label>垂直位置<input v-model.number="y" type="range" aria-label="垂直位置" min="0" max="1" step="0.01" :disabled="zoom === 1"></label>
      <button @click="zoom = 1; x = 0.5; y = 0.5">还原视野</button>
    </div>
    <div v-if="failed" class="lib-row lib-warning" role="alert">
      两张原图均可查看时才能记录偏好。请检查格式、解码器与原片盘。
      <button @click="request()">重试查看</button>
    </div>
  </section>
</template>

<script setup lang="ts">
import { onUnmounted, ref, shallowRef, watch } from "vue";
import { useCatalogStore } from "../../stores/catalog";
import type { Asset } from "../../lib/catalog";

const props = defineProps<{ pair: Asset[]; blind: boolean }>();
const emit = defineEmits<{ back: []; prefer: [choice: string, elapsed: number] }>();
const lib = useCatalogStore();
const labels = ["左图", "右图"];
const x = ref(0.5), y = ref(0.5), zoom = ref(1);
const views = shallowRef<string[] | null>(null);
const failed = ref(false);
let started: number | null = null;
let latest = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
let running = false;
let disposed = false;

async function decode(asset: Asset, center: { x: number; y: number; zoom: number }) {
  const data = await lib.call<string>("analysis_crop", { asset_id: asset.asset_id, asset_rev: asset.asset_rev, ...center });
  const probe = new Image();
  probe.src = data;
  await probe.decode();
  return data;
}

// Coalesce slider moves. Keep at most one pair of decodes in flight and
// publish both results together, never a mixed pair from two different zooms.
async function read() {
  if (running || disposed) return;
  running = true;
  const token = latest;
  const session = lib.session?.session;
  try {
    const center = { x: x.value, y: y.value, zoom: zoom.value };
    const images = await Promise.allSettled(props.pair.map(a => decode(a, center)));
    if (token !== latest || disposed || session !== lib.session?.session) return;
    if (images.length !== 2 || images.some(i => i.status === "rejected")) {
      failed.value = true;
      return;
    }
    views.value = images.map(i => i.status === "fulfilled" ? i.value : "");
    started ??= performance.now();
  } finally {
    running = false;
    if (!disposed && token !== latest) schedule();
  }
}
function schedule() {
  clearTimeout(timer);
  timer = setTimeout(read, 100);
}
function request() {
  ++latest;
  views.value = null;
  failed.value = false;
  schedule();
}
function prefer(asset: Asset) {
  if (views.value && started !== null && !lib.busy) {
    emit("prefer", asset.asset_id, Math.round(performance.now() - started));
  }
}
watch([x, y, zoom], request, { immediate: true, flush: "sync" });
onUnmounted(() => { disposed = true; clearTimeout(timer); });
</script>

<style scoped>
.comparison { width: min(1420px,calc(100% - 32px)); margin: 20px auto; }
.pair { display: grid; grid-template-columns: repeat(2,minmax(0,1fr)); gap: 10px; }
.pair article { gap: 8px; }
.pair small { white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.crop { display: grid; place-items: center; position: relative; height: clamp(180px,50vh,780px); background: #080808; }
.crop img { width: 100%; height: 100%; object-fit: contain; position: absolute; }
.comparison label { display: flex; gap: 8px; align-items: center; }
.comparison input[type=range] { padding: 0; width: min(150px,40vw); }
@media (max-width: 540px) { .crop { height: 42vw; } }
</style>
