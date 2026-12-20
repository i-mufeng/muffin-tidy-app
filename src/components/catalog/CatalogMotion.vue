<template>
  <div class="motion">
    <video v-if="src" :class="{ loading: !playing }" ref="player" :src="src" :aria-label="label" playsinline controls muted
      @playing="started" @ended="stop" @error="fail" />
    <div class="controls lib-row">
      <button v-if="!pending" type="button" :disabled="!!lib.task || lib.loading" @click="play">播放{{ label }}</button>
      <button v-else type="button" @click="stop">{{ playing ? "返回封面" : "取消载入" }}</button>
      <span v-if="error" role="status">{{ error }}</span>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref } from "vue";
import { convertFileSrc } from "@tauri-apps/api/core";
import { useCatalogStore } from "../../stores/catalog";
import { catalogCall, type AssetKey } from "../../lib/catalog";

const props = defineProps<{ asset: AssetKey; standalone: boolean }>();
const lib = useCatalogStore();
const label = computed(() => props.standalone ? "视频" : "动态照片");
const player = ref<HTMLVideoElement>();
const src = ref("");
const error = ref("");
const pending = ref(false);
const playing = ref(false);
let generation = 0;
let release: (() => void) | undefined;

// An asset, revision or session change remounts this component. Invalidate
// the pending native reply as well as stopping any in-flight media request.
function stop() {
  generation++;
  pending.value = playing.value = false;
  src.value = "";
  if (player.value) {
    player.value.pause();
    player.value.removeAttribute("src");
    player.value.load();
  }
  release?.();
  release = undefined;
}
onBeforeUnmount(stop);
function started() {
  if (!pending.value || playing.value) return;
  playing.value = true;
  player.value?.focus({ preventScroll: true });
}
function fail() {
  if (!pending.value) return;
  error.value = src.value ? "无法播放，请检查视频格式或系统解码器。" : "暂时无法读取视频，请检查原件和格式后刷新图库。";
  stop();
}
async function play() {
  const session = lib.session?.session;
  if (!session || pending.value) return;
  const request = ++generation;
  pending.value = true;
  error.value = "";
  const { asset_id, asset_rev } = props.asset;
  try {
    const token = await catalogCall<string>("motion", { asset_id, asset_rev }, session);
    // Release the original session's file handle even if this component has
    // gone away while the native layer checked the file.
    const discard = () => { void catalogCall("motion_release", { token }, session).catch(() => {}); };
    if (request !== generation) {
      if (token) discard();
      return;
    }
    if (!token) return fail();
    release = discard;
    src.value = convertFileSrc(token, "mtidy-catalog");
    await nextTick();
    if (request === generation) await player.value!.play();
  } catch {
    if (request === generation) fail();
  }
}
</script>

<style scoped>
.motion { position: absolute; inset: 0; pointer-events: none; }
video { background: #080808; width: 100%; height: 100%; object-fit: contain; pointer-events: auto; }
video.loading { opacity: 0; pointer-events: none; }
.controls { position: absolute; top: 12px; left: 12px; right: 12px; }
button, [role="status"] { pointer-events: auto; background: #121212ed; }
[role="status"] { padding: 5px 8px; border-radius: 4px; }
</style>
