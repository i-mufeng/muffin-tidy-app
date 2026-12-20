<template>
  <div class="titlebar" data-tauri-drag-region>
    <!-- 左：上下文（首页=品牌 / 工作区=返回+目录） -->
    <div class="tb-left" data-tauri-drag-region>
      <template v-if="library.active">
        <button class="tb-back" :disabled="library.busy" @click="library.leave()">
          ‹ {{ library.workset ? "返回工作集" : "返回首页" }}
        </button>
        <span class="tb-brand">本地图库</span>
        <span v-if="library.session" class="tb-dir" :title="library.session.root">{{ library.session.root }}</span>
      </template>
      <template v-else-if="store.phase === 'ready'">
        <button class="tb-back" @click="back" title="返回首页">
          <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
            <path d="M10 3 L5 8 L10 13" fill="none" stroke="currentColor"
              stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
          返回
        </button>
        <nav class="breadcrumbs" aria-label="当前目录">
          <button v-for="crumb in breadcrumbs" :key="crumb.path" class="crumb" :disabled="crumb.current || store.isScanning" @click="navigateTo(crumb.path)" :title="crumb.path">{{ crumb.label }}</button>
        </nav>
        <span class="tb-count">{{ store.exportableFiles.length }} 个媒体</span>
        <button class="tb-refresh" :disabled="store.isCommitting" :class="{ active: store.isRefreshing }" @click="handleRefresh" :title="store.isRefreshing ? '取消刷新' : '刷新目录'" :aria-label="store.isRefreshing ? '取消刷新' : '刷新目录'">
          <svg v-if="store.isRefreshing" viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path d="m4.5 4.5 7 7m0-7-7 7" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>
          <svg v-else viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path d="M13 5.5A5.5 5.5 0 1 0 13.5 9" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><path d="M10.5 5.5H13V3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>
        </button>
        <button v-if="!library.active && store.phase === 'ready'" class="tb-back migrate"
          :disabled="store.isScanning || store.modalOpen" @click="library.enter(store.snapshotWorkset())"
          title="将全部原件迁入图库，另行核对临时筛选记录">迁入图库</button>
      </template>
      <span v-else class="tb-brand" data-tauri-drag-region>
        <span class="brand-logo">🧁</span> Muffin Tidy
      </span>
    </div>

    <!-- 中：可拖动留白 + 扫描提示 -->
    <div class="tb-center" data-tauri-drag-region>
      <span v-if="store.isRefreshing" class="tb-scan">正在后台刷新…</span>
      <span v-else-if="store.isScanning" class="tb-scan">扫描中…</span>
    </div>

    <!-- 右：窗口控件 -->
    <div class="tb-controls">
      <button class="ctl help" @click="helpOpen = true" aria-label="使用帮助" title="使用帮助">
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
          <circle cx="8" cy="8" r="5.5" fill="none" stroke="currentColor" stroke-width="1.2" />
          <path d="M6.5 6.3a1.6 1.6 0 0 1 3.1.5c0 1.5-1.6 1.6-1.6 2.7" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
          <circle cx="8" cy="11.7" r=".7" fill="currentColor" />
        </svg>
      </button>
      <button class="ctl" @click="minimize" aria-label="最小化" title="最小化">
        <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
          <line x1="2.5" y1="6" x2="9.5" y2="6" stroke="currentColor" stroke-width="1" />
        </svg>
      </button>
      <button class="ctl" @click="toggleMax" :aria-label="isMax ? '还原' : '最大化'" :title="isMax ? '还原' : '最大化'">
        <svg v-if="!isMax" viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
          <rect x="2.5" y="2.5" width="7" height="7" fill="none" stroke="currentColor" stroke-width="1" />
        </svg>
        <svg v-else viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
          <rect x="2.5" y="3.5" width="6" height="6" fill="none" stroke="currentColor" stroke-width="1" />
          <path d="M4.5 3.5 V2.5 H9.5 V7.5 H8.5" fill="none" stroke="currentColor" stroke-width="1" />
        </svg>
      </button>
      <button class="ctl close" @click="closeWin" aria-label="关闭" title="关闭">
        <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
          <path d="M3 3 L9 9 M9 3 L3 9" stroke="currentColor" stroke-width="1" stroke-linecap="round" />
        </svg>
      </button>
    </div>

    <Teleport to="body">
      <Transition name="help-dialog" @before-leave="deactivateModal">
        <div v-if="helpOpen" class="help-overlay" @click.self="helpOpen = false">
          <section ref="panel" tabindex="-1" @keydown="trapFocus" class="help-panel" role="dialog" aria-modal="true" aria-labelledby="help-title">
            <header>
              <h2 id="help-title">使用帮助</h2>
              <button class="help-close" @click="helpOpen = false" aria-label="关闭" title="关闭">×</button>
            </header>
            <div v-if="library.active" class="help-list">
              <div><kbd>双击 / Enter</kbd><span>查看大图</span></div>
              <div><kbd>方向键</kbd><span>移动焦点</span></div>
              <div><kbd>U / K / D</kbd><span>待筛选、保留、剔除</span></div>
              <div><kbd>Space</kbd><span>切换精选，不会上传</span></div>
              <div><kbd>F / 1–5</kbd><span>收藏或评分</span></div>
              <div><kbd>Ctrl / ⌘ + Z</kbd><span>撤销最近一批已保存的决定</span></div>
              <div><kbd>E</kbd><span>预演并导出本地副本</span></div>
              <div><kbd>多选</kbd><span>勾选后操作所有勾选项，包括其他页面。</span></div>
            </div>
            <div v-else class="help-list">
              <div><kbd>双击</kbd><span>打开大图预览</span></div>
              <div><kbd>Space</kbd><span>标记或取消标记</span></div>
              <div><kbd>D</kbd><span>从工程移除，不删除原文件</span></div>
              <div><kbd>↑ ↓ ← →</kbd><span>切换当前媒体</span></div>
              <div><kbd>Ctrl / ⌘ + Z</kbd><span>撤销上一步操作</span></div>
              <div><kbd>Ctrl / ⌘ + 滚轮</kbd><span>调整缩略图大小</span></div>
              <div><kbd>E</kbd><span>打开导出面板</span></div>
            </div>
          </section>
        </div>
      </Transition>
    </Teleport>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, onMounted, onUnmounted } from "vue";
import { storeToRefs } from "pinia";
import { ask, open } from "@tauri-apps/plugin-dialog";
import { useModalFocus, deactivateModal } from "../composables/useModalFocus";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useProjectStore } from "../stores/project";
import { useCatalogStore } from "../stores/catalog";

const store = useProjectStore();
const library = useCatalogStore();
const win = "__TAURI_INTERNALS__" in window ? getCurrentWindow() : null;
const isMax = ref(false);
const { helpOpen } = storeToRefs(store);
const { trapFocus } = useModalFocus(() => store.helpOpen);
const breadcrumbs = computed(() => {
  const raw = store.sourceDir;
  if (!raw) return [];
  if (store.importTempDir === raw) return [{ path: raw, label: "手机导入 · 临时副本", current: true }];
  // Keep drive letters and UNC shares absolute, including a click on the root.
  const path = raw.replace(/\\/g, "/").replace(/^\/\/\?\/UNC\//i, "//").replace(/^\/\/\?\//, "");
  const root = path.match(/^(?:[A-Za-z]:\/|\/\/[^/]+\/[^/]+\/?|\/)/)?.[0] ?? "";
  const parts = path.slice(root.length).split("/").filter(Boolean);
  const result = root ? [{ label: root, path: root, current: !parts.length }] : [];
  let acc = root;
  for (const [index, label] of parts.entries()) {
    acc += (acc && !acc.endsWith("/") ? "/" : "") + label;
    result.push({ label, path: acc, current: index === parts.length - 1 });
  }
  return result;
});
const listeners: Array<() => void> = [];
let asking = false;
async function canDiscard() {
  if (store.transferring || asking) return false;
  if (!store.stats.marked && !store.stats.removed && !store.pendingEdits && !store.partialMarks) return true;
  asking = true;
  try {
    return await ask("离开后，当前标记和移除记录将丢失。原文件和已导出的副本不受影响。", {
      title: "离开当前工作集？", kind: "warning", okLabel: "离开", cancelLabel: "继续整理",
    });
  } catch (error) {
    store.scanError = String(error);
    return false;
  } finally {
    asking = false;
  }
}
async function back() {
  if (await canDiscard()) store.reset();
}

async function refreshMax() {
  if (win) isMax.value = await win.isMaximized();
}
function minimize() {
  win?.minimize();
}
async function toggleMax() {
  if (!win) return;
  await win.toggleMaximize();
  refreshMax();
}
function closeWin() {
  win?.close();
}
function onKeydown(event: KeyboardEvent) {
  if (helpOpen.value && event.key === "Escape") {
    event.preventDefault();
    helpOpen.value = false;
  }
}
let picking = false;
async function navigateTo(path: string) {
  if (picking || store.isScanning || store.isRefreshing || store.modalOpen || path === store.sourceDir) return;
  const source = store.sourceDir;
  picking = true;
  try {
    const selected = await open({ directory: true, defaultPath: path });
    if (!selected || selected === source || source !== store.sourceDir || store.modalOpen || store.isRefreshing) return;
    if (await canDiscard()) await store.openDirectory(selected);
  } catch (error) {
    store.scanError = String(error);
  } finally {
    picking = false;
  }
}
async function handleRefresh() {
  if (store.isRefreshing) {
    store.cancelRefresh();
    return;
  }
  try {
    await store.refreshDirectory();
  } catch (error) {
    console.error("刷新目录失败", error);
  }
}

onMounted(async () => {
  window.addEventListener("keydown", onKeydown);
  if (!win) return;
  listeners.push(await win.onCloseRequested(async (event) => {
    if (library.active && library.busy) {
      event.preventDefault();
      library.notice = "请先等待当前操作完成或重试尚未保存的决定。";
      return;
    }
    if (!await canDiscard() || store.transferring) {
      event.preventDefault();
      return;
    }
    // A scheduled verification can be running without any foreground task.
    // The native session is the authority for whether it is safe to leave.
    if (library.active) await library.leave();
    if (library.active || store.transferring) event.preventDefault();
  }));
  await refreshMax();
  listeners.push(await win.onResized(refreshMax));
});
onUnmounted(() => {
  window.removeEventListener("keydown", onKeydown);
  for (const dispose of listeners) dispose();
});
</script>

<style scoped>
.titlebar {
  display: flex;
  align-items: center;
  height: 36px;
  flex-shrink: 0;
  background: var(--bg-panel);
  border-bottom: 1px solid var(--border);
  padding-left: 12px;
  user-select: none;
  -webkit-user-select: none;
}

.tb-left {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  flex: 0 1 auto;
}

.tb-brand {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  font-weight: 600;
  color: var(--text-primary);
  white-space: nowrap;
}
.brand-logo { font-size: 15px; }

.tb-back {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
  background: none;
  border: 1px solid var(--border);
  color: var(--text-secondary);
  border-radius: 5px;
  padding: 3px 9px 3px 7px;
  font-size: 12px;
  cursor: pointer;
  transition: color 0.15s, border-color 0.15s, background 0.15s;
}
.tb-back:hover {
  color: var(--text-primary);
  border-color: #555;
  background: var(--bg-card);
}
.tb-back.migrate { color: var(--accent); }
.tb-back:disabled { cursor: default; opacity: .55; }

.tb-dir {
  min-width: 0;
  font-size: 12px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.breadcrumbs { display: flex; align-items: center; min-width: 0; overflow: hidden; }
.crumb {
  max-width: 160px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  border: 0;
  background: none;
  color: var(--text-secondary);
  font-size: 12px;
  padding: 3px 4px;
  cursor: pointer;
}
.crumb + .crumb::before { content: "/"; color: #444; margin-right: 8px; }
.crumb:hover { color: var(--text-primary); }
.crumb:disabled { color: var(--text-primary); cursor: default; }
.tb-count { flex-shrink: 0; color: var(--text-secondary); font-size: 10px; white-space: nowrap; }
.tb-refresh {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  margin-left: 2px;
  border: 1px solid transparent;
  border-radius: 4px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}
.tb-refresh:hover:not(:disabled) { color: var(--accent); background: var(--bg-card); border-color: var(--border); }
.tb-refresh.active { color: var(--accent); border-color: rgba(245, 158, 11, .35); background: var(--accent-dim); }
.tb-refresh:disabled { opacity: .35; cursor: default; }

.tb-center {
  flex: 1;
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
}
.tb-scan { font-size: 12px; color: var(--accent); }

.tb-controls {
  display: flex;
  align-items: stretch;
  height: 100%;
  flex-shrink: 0;
}
.ctl {
  width: 44px;
  height: 100%;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: center;
  transition: background 0.12s, color 0.12s;
}
.ctl:hover { background: var(--bg-card-hover); color: var(--text-primary); }
.ctl.close:hover { background: #e11d48; color: #fff; }
.ctl.help { width: 36px; }

.help-overlay {
  position: fixed;
  inset: 0;
  z-index: 1300;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(8, 8, 8, .68);
  backdrop-filter: blur(4px);
}
.help-panel {
  width: 390px;
  max-height: calc(100vh - 32px);
  overflow-y: auto;
  max-width: calc(100vw - 40px);
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-panel);
  box-shadow: 0 20px 56px rgba(0,0,0,.5);
}
.help-panel header { display: flex; align-items: center; justify-content: space-between; padding: 13px 16px; border-bottom: 1px solid var(--border); }
.help-panel h2 { margin: 0; font-size: 14px; font-weight: 650; color: var(--text-primary); }
.help-close { width: 26px; height: 26px; border: 0; border-radius: 4px; background: transparent; color: var(--text-secondary); font-size: 18px; cursor: pointer; }
.help-close:hover { color: var(--text-primary); background: var(--bg-card); }
.help-list { padding: 10px 16px 14px; }
.help-list > div { display: grid; grid-template-columns: 126px 1fr; align-items: center; min-height: 34px; border-bottom: 1px solid rgba(255,255,255,.045); }
.help-list > div:last-child { border-bottom: 0; }
.help-list kbd { justify-self: start; border: 1px solid #444; border-bottom-color: #555; border-radius: 4px; background: var(--bg-card); color: var(--text-primary); padding: 2px 7px; font: 11px ui-monospace, monospace; }
.help-list span { color: var(--text-secondary); font-size: 12px; }
.help-dialog-enter-active, .help-dialog-leave-active { transition: opacity .16s; }
.help-dialog-enter-from, .help-dialog-leave-to { opacity: 0; }
.help-dialog-enter-active .help-panel, .help-dialog-leave-active .help-panel { transition: transform .18s var(--ease-out); }
.help-dialog-enter-from .help-panel, .help-dialog-leave-to .help-panel { transform: translateY(6px) scale(.98); }
</style>
