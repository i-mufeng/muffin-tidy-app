<template>
  <div class="workspace" @click="focusAfterPointerAction">
    <ScanProgress v-if="store.isRefreshing" :progress="store.scanProgress" compact />
    <div v-if="store.scanError" class="scan-error" role="alert">刷新失败：{{ store.scanError }}</div>
    <details v-if="store.scanWarnings.length" class="scan-error">
      <summary>扫描有 {{ store.scanWarnings.length }} 项提示<span v-if="store.pendingEdits">，{{ store.pendingEdits }} 项整理记录等待重新读取</span></summary>
      <div v-if="store.pendingEdits">暂时无法读取的媒体不会导出。请恢复访问后刷新目录，确认文件未变化后可恢复原有标记和移除记录。</div>
      <div v-for="(warning, i) in store.scanWarnings" :key="i">{{ warning }}</div>
    </details>
    <div v-if="store.partialMarks" class="scan-error" role="status">
      {{ store.partialMarks }} 组实况照片只有部分成员已标记，未计入“仅已标记”。请核对后重新标记整组。
    </div>
    <!-- 主区域 -->
    <div ref="mainRef" class="main-area" :class="{ dragging }">
      <ThumbnailGrid
        ref="gridRef"
        class="grid-area"
        @preview="store.openViewer($event)"
      />

      <!-- 可拖拽分隔条：调节右侧预览框宽度（双击复位） -->
      <div
        class="splitter"
        :class="{ dragging }"
        title="拖动调节宽度，双击复位"
        @pointerdown="startDrag"
        @pointermove="onDrag"
        @pointerup="endDrag"
        @pointercancel="endDrag"
        @dblclick="resetWidth"
      />

      <PreviewPanel class="preview-area" :style="{ width: previewWidth + 'px' }" />
    </div>

    <StatusBar />

    <!-- 大图浏览器（双击缩略图触发） -->
    <Lightbox />

    <!-- 导出对话框 -->
    <ExportDialog />

    <Transition name="toast">
      <div v-if="store.toast" class="toast" role="status">{{ store.toast }}</div>
    </Transition>
  </div>
</template>

<script setup lang="ts">
import { ref, watch } from "vue";
import { useElementSize, useLocalStorage } from "@vueuse/core";
import { useProjectStore } from "../stores/project";
import { useKeyboard } from "../composables/useKeyboard";
import ThumbnailGrid from "../components/ThumbnailGrid.vue";
import PreviewPanel from "../components/PreviewPanel.vue";
import ScanProgress from "../components/ScanProgress.vue";
import StatusBar from "../components/StatusBar.vue";
import Lightbox from "../components/Lightbox.vue";
import ExportDialog from "../components/ExportDialog.vue";

const store = useProjectStore();
const gridRef = ref<InstanceType<typeof ThumbnailGrid> | null>(null);

function focusGrid() {
  gridRef.value?.focusGrid();
}

function focusAfterPointerAction(event: MouseEvent) {
  // Tab retains button focus. After a pointer action, Space belongs to the next photo.
  if (event.detail && !store.modalOpen && event.target instanceof Element &&
    event.target.closest(".actions button, .filter-tab, .empty-btn")) focusGrid();
}

useKeyboard(() => gridRef.value?.getCols() ?? 5, focusGrid);

// —— 右侧预览框可拖拽调宽 ——
const DEFAULT_W = 240;
const MIN_W = 200;
const mainRef = ref<HTMLElement | null>(null);
const { width: mainW } = useElementSize(mainRef);
const previewWidth = useLocalStorage("mtidy.previewWidth", DEFAULT_W);

// 上限随窗口自适应：网格至少保留 320px（mainW 未测量时用兜底值，避免初始误夹紧）
function maxW() {
  return Math.max(MIN_W, Math.min(600, (mainW.value || 1280) - 320));
}
function clampW(v: number) {
  return Math.min(maxW(), Math.max(MIN_W, Math.round(Number.isFinite(v) ? v : DEFAULT_W)));
}
previewWidth.value = clampW(previewWidth.value);

const dragging = ref(false);
let startX = 0;
let startW = 0;

function startDrag(e: PointerEvent) {
  dragging.value = true;
  startX = e.clientX;
  startW = previewWidth.value;
  (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  e.preventDefault();
}
function onDrag(e: PointerEvent) {
  if (!dragging.value) return;
  // 向左拖 = 加宽
  previewWidth.value = clampW(startW - (e.clientX - startX));
}
function endDrag(e: PointerEvent) {
  if (!dragging.value) return;
  dragging.value = false;
  (e.currentTarget as HTMLElement).releasePointerCapture?.(e.pointerId);
}
function resetWidth() {
  previewWidth.value = clampW(DEFAULT_W);
}

// 窗口缩小时回收超界宽度
watch(mainW, () => {
  previewWidth.value = clampW(previewWidth.value);
});
</script>

<style scoped>
.scan-error { max-height: 25%; overflow: auto; overflow-wrap: anywhere; padding: 8px 12px; color: var(--text-primary); background: var(--bg-panel); font-size: 12px; }

.scan-error summary { color: var(--accent); cursor: pointer; }
.workspace {
  display: flex;
  flex-direction: column;
  height: 100%;
  overflow: hidden;
}

.main-area {
  display: flex;
  flex: 1;
  min-height: 0;
  overflow: hidden;
}
.main-area.dragging { cursor: col-resize; }
.main-area.dragging .grid-area,
.main-area.dragging .preview-area { pointer-events: none; }

.grid-area {
  flex: 1;
  min-width: 0;
  overflow: hidden;
}

/* 分隔条：1px 实线 + 7px 透明命中区 */
.splitter {
  position: relative;
  flex: 0 0 1px;
  width: 1px;
  background: var(--border);
  cursor: col-resize;
  touch-action: none;
  transition: background 0.15s;
}
.splitter::after {
  content: "";
  position: absolute;
  top: 0;
  bottom: 0;
  left: -3px;
  right: -3px;
  z-index: 5;
}
.splitter:hover,
.splitter.dragging { background: var(--accent); }

.preview-area {
  flex-shrink: 0;
}

@media (max-width: 560px) { .preview-area, .splitter { display: none; } }
.toast {
  position: fixed;
  left: 50%;
  bottom: 46px;
  transform: translateX(-50%);
  z-index: 1200;
  padding: 8px 14px;
  border: 1px solid #4b3b1b;
  border-radius: 6px;
  background: rgba(31, 25, 14, 0.94);
  color: #f8d38a;
  font-size: 12px;
  box-shadow: 0 8px 24px rgba(0,0,0,.35);
  pointer-events: none;
}
.toast-enter-active, .toast-leave-active { transition: opacity .18s, transform .18s; }
.toast-enter-from, .toast-leave-to { opacity: 0; transform: translate(-50%, 6px); }
</style>
