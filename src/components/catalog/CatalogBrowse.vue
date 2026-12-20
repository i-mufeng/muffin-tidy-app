<template>
  <div class="browser" ref="container" tabindex="-1" @click="refocus">
    <div class="lib-row tools">
      <button v-if="large" @click="lib.panel = 'browse'">‹ 返回网格</button>
      <template v-else>
        <select aria-label="筛选范围" :value="lib.view.filter" :disabled="lib.busy" @change="filter">
          <option v-for="(label,id) in filters" :key="id" :value="id">{{ label }}</option>
        </select>
        <select aria-label="时间排序" :value="lib.view.sort" :disabled="lib.busy" @change="sort">
          <option value="newest">较新优先</option><option value="oldest">较早优先</option>
        </select>
        <button :disabled="lib.busy" @click="reload">刷新</button>
      </template>
      <span class="lib-muted" v-if="page">共 {{ page.total }} 组 · 精选 {{ page.selected }} · 待核对 {{ page.review }}</span>
      <template v-if="lib.checked.size">
        <strong class="lib-warning lib-tail">跨页勾选 {{ lib.checked.size }} 组</strong>
        <button :disabled="lib.busy" @click="lib.checked.clear()">清空勾选</button>
      </template>
    </div>
    <div v-if="page && page.total" class="workspace">
      <div v-if="large && asset" class="stage">
        <CatalogPhoto :asset="asset" large @dblclick="lib.panel = 'browse'" />
        <CatalogMotion v-if="playback(asset)" :key="JSON.stringify([lib.session?.session, asset.asset_id, asset.asset_rev])"
          :asset="asset" :standalone="playback(asset) === '视频'" />
        <button aria-label="上一张" :disabled="lib.busy || !position" @click="move(-1)">‹</button>
        <button aria-label="下一张" :disabled="lib.busy || position + 1 >= page.total" @click="move(1)">›</button>
      </div>
      <div v-else ref="grid" class="tiles">
        <article v-for="a in page.items" :key="a.asset_id" class="tile" :class="{ focused: asset?.asset_id === a.asset_id }">
          <button class="tile-open" :aria-label="nameOf(a)" :title="nameOf(a)" :disabled="!!lib.task || lib.loading"
            :tabindex="a.asset_id === asset?.asset_id ? 0 : -1" @click="activate(a, $event)" @dblclick="enlarge(a)">
            <CatalogPhoto :asset="a" />
            <span class="caption"><span>{{ nameOf(a) }}</span></span>
            <span class="badges">
              <b v-if="a.state !== 'complete'" class="lib-warning">{{ stateNames[a.state] }}</b>
              <b v-if="playback(a)">{{ playback(a) }}</b>
              <b v-if="a.favorite || a.rating" class="lib-warning">{{ a.favorite ? "♥" : "" }} {{ a.rating ? a.rating + "★" : "" }}</b>
              <b v-if="a.members.length > 1">{{ a.members.length }} 件</b>
              <b v-if="a.decision !== 'pending'" :class="a.decision">{{ filters[a.decision] }}</b>
            </span>
          </button>
          <input type="checkbox" :aria-label="'勾选 ' + nameOf(a)" :checked="lib.checked.has(a.asset_id)"
            :disabled="lib.busy" @change="lib.check(a)">
        </article>
      </div>
      <aside v-if="asset" class="lib-stack" aria-label="当前照片">
        <div class="lib-row">
          <span class="lib-muted">{{ position + 1 }} / {{ page.total }}</span>
          <button class="lib-tail" @click="lib.panel = large ? 'browse' : 'lightbox'">{{ large ? "网格" : "查看大图" }}</button>
        </div>
        <div class="lib-text">
          <h2>{{ nameOf(asset) }}</h2>
          <p class="lib-muted">{{ asset.capture_time || "时间未知" }}</p>
          <p>{{ filters[asset.decision] }} · {{ asset.favorite ? "已收藏" : "未收藏" }} · {{ asset.rating ? asset.rating + " 星" : "未评分" }}</p>
        </div>
        <div class="lib-text">
          <p :class="{ 'lib-warning': asset.state !== 'complete' }">{{ stateNames[asset.state] }} · 第 {{ asset.asset_rev }} 版</p>
          <p class="lib-muted">{{ asset.evidence }}</p>
          <div class="member" v-for="m in asset.members" :key="m.role + ':' + m.ordinal">
            <p>{{ m.name }}</p>
            <small class="lib-muted">{{ roleNames[m.role] || m.role }} · {{ sizeText(m.bytes) }}</small>
          </div>
        </div>
        <button v-if="lib.checked.size > 1 || (asset.state === 'needs_review' && !lib.checked.size)"
          :disabled="lib.busy" @click="lib.panel = 'merge'">{{ lib.checked.size ? "核对并合并勾选项" : "核对成员" }}</button>
        <p v-else-if="asset.state === 'incomplete'" class="lib-warning">请在接收记录中查看未完成的成员并补齐原件。</p>
      </aside>
    </div>
    <div v-else class="empty lib-stack">
      <h2>{{ !page ? "暂时无法读取图库" : !lib.stats?.files ? "图库里还没有照片" : "当前筛选范围内没有照片" }}</h2>
      <button v-if="!page" :disabled="lib.busy" @click="reload">重试读取</button>
      <button v-else-if="lib.view.filter !== 'all'" :disabled="lib.busy" @click="lib.navigate('all')">查看全部未剔除项</button>
      <button v-else class="lib-primary" :disabled="lib.busy" @click="lib.panel = 'intake'">{{ lib.workset ? "迁入工作集" : "接收第一批原件" }}</button>
    </div>
    <div class="lib-row actions">
      <span v-if="lib.view.filter === 'reject'" class="lib-warning">先恢复再筛选</span>
      <span :class="{ 'lib-warning': lib.checked.size }">{{ lib.checked.size ? "应用到勾选的 " + lib.checked.size + " 组" : "当前照片" }}</span>
      <button v-for="item of actions" :key="item.key" :disabled="!canAct || !lib.accepts(item.key)"
        :title="item.tip" @click="lib.decide(item.key)">{{ item.label }}</button>
      <select aria-label="评分" :disabled="!canAct" value="" @change="rate">
        <option value="" disabled>评分</option><option v-for="n in 5" :key="n" :value="n">{{ n }} 星</option>
        <option value="0">清除评分</option>
      </select>
      <button :disabled="!lib.history.length || lib.busy" @click="lib.undo()" title="Ctrl + Z">撤销</button>
      <div v-if="page && page.total > PAGE_SIZE && !large" class="lib-row lib-tail">
        <button :disabled="lib.busy || !page.offset" @click="turn(-1)">上一页</button>
        <span>{{ Math.floor(page.offset / PAGE_SIZE) + 1 }} / {{ Math.ceil(page.total / PAGE_SIZE) }}</span>
        <button :disabled="lib.busy || page.offset + page.items.length >= page.total" @click="turn(1)">下一页</button>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { storeToRefs } from "pinia";
import { useEventListener } from "@vueuse/core";
import { filters, roleNames, sizeText, stateNames, type Action, type Asset, type Filter, type Sort } from "../../lib/catalog";
import { PAGE_SIZE, useCatalogStore } from "../../stores/catalog";
import { useProjectStore } from "../../stores/project";
import CatalogMotion from "./CatalogMotion.vue";
import CatalogPhoto from "./CatalogPhoto.vue";
const lib = useCatalogStore();
const project = useProjectStore();
const { page, focused: asset } = storeToRefs(lib);
const container = ref<HTMLElement>();
const grid = ref<HTMLElement>();
const large = computed(() => lib.panel === "lightbox");
const canAct = computed(() => !!lib.current.length && !lib.task && ((!lib.loading && !lib.saving) || lib.processing));
const position = computed(() => (page.value?.offset ?? 0) + (page.value?.items.findIndex(a => a === asset.value) ?? -1));
const actions = computed(() => [
  { key: "pending", label: "待筛选", tip: "U" },
  { key: "keep", label: "保留", tip: "K" },
  { key: "toggle_select", label: "切换精选", tip: "空格 · 取消精选时恢复之前的决定" },
  { key: lib.view.filter === "reject" ? "restore" : "reject",
    label: lib.view.filter === "reject" ? "恢复" : "剔除", tip: lib.view.filter === "reject" ? "恢复剔除前的决定" : "D · 不会删除原片" },
  { key: "favorite", label: "切换收藏", tip: "F" },
] as const);
const nameOf = (a: Asset) => a.members[0]?.name || a.asset_id;
function playback(a: Asset) {
  if (a.state !== "complete") return;
  const raw = a.members.filter(m => m.role === "raw").length;
  if (raw > 1) return;
  const parts = a.members.filter(m => m.role !== "sidecar" && m.role !== "raw").map(m => m.role);
  if (!raw && parts.length === 1 && parts[0] === "video") return "视频";
  if (parts.length === 1 && parts[0] === "embedded") return "内嵌动态";
  if (parts.length === 2 && parts.includes("still") && parts.includes("motion")) return "动态照片";
}
const control = (event: Event) => event.target as HTMLSelectElement;
function filter(event: Event) { void lib.navigate(control(event).value as Filter); }
function sort(event: Event) { void lib.navigate(lib.view.filter, 0, control(event).value as Sort); }
function rate(event: Event) {
  lib.decide("rate", Number(control(event).value));
  control(event).value = "";
}
function refocus(event: MouseEvent) {
  if (event.detail && event.target instanceof Element && event.target.closest("button, input[type=checkbox]")) {
    container.value?.focus({ preventScroll: true });
  }
}
function reload() {
  void lib.run("刷新图库", async () => { await lib.load(); await lib.refreshStats(); });
}
function turn(direction: number) {
  return lib.navigate(lib.view.filter, lib.view.offset + direction * PAGE_SIZE);
}
function activate(item: Asset, event: MouseEvent) {
  lib.focus(item.asset_id);
  if (event.ctrlKey || event.metaKey) {
    if (!lib.busy) lib.check(item);
  } else if (event.detail === 0) enlarge(item);
}
function enlarge(item: Asset) {
  lib.focus(item.asset_id);
  lib.panel = "lightbox";
}
async function move(steps: number) {
  const current = page.value;
  if (!current || lib.task || lib.loading) return;
  const target = position.value + steps;
  if (target < 0 || target >= current.total) return;
  if (target < current.offset || target >= current.offset + current.items.length) {
    if (lib.busy) return;
    await turn(Math.sign(steps));
  }
  const item = page.value?.items[target - (page.value?.offset ?? 0)];
  if (item) lib.focus(item.asset_id);
}
watch([() => asset.value?.asset_id, large], async () => {
  await nextTick();
  grid.value?.querySelector(".focused")?.scrollIntoView({ block: "nearest" });
}, { immediate: true });

useEventListener(window, "keydown", event => {
  if (project.modalOpen || event.defaultPrevented || event.isComposing || event.altKey || event.shiftKey) return;
  const target = event.target;
  if (target instanceof Element && target.closest("input, select, textarea, [contenteditable]")) return;
  if (target instanceof HTMLVideoElement && event.key !== "Escape") return;
  const key = event.key.toLowerCase();
  if (event.ctrlKey || event.metaKey) {
    if (key === "z" && !event.repeat) { event.preventDefault(); lib.undo(); }
    return;
  }
  if (key === "escape" && large.value) { event.preventDefault(); lib.panel = "browse"; return; }
  if ([" ", "enter"].includes(key) && target instanceof HTMLButtonElement && !target.matches(".tile-open")) return;
  if (key.startsWith("arrow")) {
    event.preventDefault();
    const columns = grid.value ? getComputedStyle(grid.value).gridTemplateColumns.split(" ").length : 1;
    const delta = { arrowleft: -1, arrowright: 1, arrowup: -columns, arrowdown: columns }[key];
    if (delta) { container.value?.focus({ preventScroll: true }); void move(delta); }
    return;
  }
  const commands: Record<string, Action> = {
    u: "pending", k: "keep", " ": "toggle_select", f: "favorite",
    d: "reject", delete: "reject",
  };
  const action = commands[key];
  if (!action && !/^[0-5]$/.test(key) && key !== "enter" && key !== "e") return;
  event.preventDefault();
  if (event.repeat) return;
  if (action) lib.decide(action);
  else if (key === "enter" && asset.value) lib.panel = large.value ? "browse" : "lightbox";
  else if (key === "e") { if (!lib.busy) lib.panel = "export"; }
  else if (/^[0-5]$/.test(key)) lib.decide("rate", Number(key));
});
</script>

<style scoped>
.browser { flex: 1; display: flex; flex-direction: column; min-height: 0; outline: none; }
.tools, .actions { padding: 10px 18px; border-bottom: var(--line); }
.actions { background: var(--bg-panel); border-top: var(--line); max-height: 30%; overflow: auto; }
.empty { flex: 1; align-items: center; justify-content: center; }
.workspace { min-height: 0; flex: 1; display: flex; }
.tiles, .stage { flex: 1; min-width: 0; }
.tiles { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(134px,100%),1fr)); gap: 8px; overflow: auto; padding: 14px; align-content: start; }
.tile { position: relative; aspect-ratio: 1; min-width: 0; }
.catalog .tile-open { position: absolute; inset: 0; width: 100%; border: var(--line); padding: 0; overflow: hidden; }
.focused .tile-open { outline: 2px solid var(--accent); outline-offset: 1px; }
.tile input { cursor: pointer; position: absolute; left: 7px; top: 7px; width: 17px; height: 17px; }
.caption { position: absolute; bottom: 0; left: 0; right: 0; background: linear-gradient(transparent, #000d); padding: 24px 8px 6px; font-size: 12px; text-align: start; }
.caption span { display: block; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.badges { position: absolute; top: 6px; right: 6px; left: 28px; display: flex; flex-wrap: wrap; gap: 3px; justify-content: end; }
.badges b { background: #121212df; border-radius: 4px; padding: 1px 4px; font-size: 11px; }
.badges .select { background: #205bbd; }
.badges .reject { background: #873630; }
aside { width: clamp(190px, 23%, 300px); border-left: var(--line); background: var(--bg-panel); padding: 16px; overflow: auto; }
.member { margin-top: 8px; padding-top: 8px; border-top: var(--line); }
.stage { position: relative; }
.stage button { position: absolute; top: 50%; transform: translateY(-50%); background: #1119; font-size: 24px; }
.stage button:first-of-type { left: 10px; }
.stage button:last-of-type { right: 10px; }
@media (max-width: 680px) {
  .workspace { flex-direction: column; }
  aside { width: 100%; max-height: 35%; border-top: var(--line); padding: 10px; }
  .tools,.actions { padding: 6px; }
}
</style>
