<template>
  <Teleport to="body">
    <Transition name="dlg" @before-leave="deactivateModal">
      <div v-if="store.exportOpen" class="overlay" @click.self="tryClose">
        <div ref="panel" class="panel" role="dialog" aria-modal="true" aria-labelledby="export-title" tabindex="-1" @keydown="trapFocus">
          <!-- 头部 -->
          <div class="dlg-head">
            <span class="dlg-title" id="export-title">导出整理结果</span>
            <button aria-label="关闭导出" class="x" :disabled="view === 'running'" @click="tryClose" title="关闭 (Esc)">✕</button>
          </div>

          <!-- ① 配置 -->
          <div v-if="view === 'config'" class="dlg-body">
            <!-- 目标目录 -->
            <div class="field">
              <label class="flabel">目标目录</label>
              <div class="target-row">
                <div class="target-box" :class="{ placeholder: !targetDir }" :title="targetDir ?? ''">
                  {{ targetDir ?? '尚未选择…' }}
                </div>
                <button class="btn" @click="pickTarget" :disabled="picking">选择…</button>
              </div>
              <div v-if="targetError" class="warn">⚠ {{ targetError }}</div>
            </div>

            <!-- 范围 -->
            <div class="field">
              <label class="flabel">导出范围</label>
              <div class="seg">
                <button class="seg-btn" :aria-pressed="scope === 'all'" :class="{ on: scope === 'all' }" @click="scope = 'all'">
                  全部保留 <b>{{ store.exportableFiles.length }}</b>
                </button>
                <button class="seg-btn" :aria-pressed="scope === 'marked'" :class="{ on: scope === 'marked' }" @click="scope = 'marked'">
                  仅已标记 <b>{{ markedCount }}</b>
                </button>
              </div>
            </div>

            <div v-if="store.pendingEdits" class="warn" role="status">
              {{ store.pendingEdits }} 项暂时无法读取的媒体已排除，原有标记和移除记录待刷新确认。
            </div>

            <div v-if="store.partialMarks" class="warn" role="status">
              {{ store.partialMarks }} 组实况照片只有部分成员已标记，未计入“仅已标记”。请核对后重新标记整组。
            </div>

            <!-- 选项 -->
            <div class="field">
              <label class="flabel">选项</label>
              <label class="opt">
                <input type="checkbox" v-model="organizeByDate" />
                <span>
                  <b>按日期归档并重命名</b>
                  <i>目标/年/月/{{ '类型-时间戳-序号' }}.ext；关闭则平铺保留原文件名</i>
                </span>
              </label>
              <label class="opt">
                <input type="checkbox" v-model="dedup" />
                <span>
                  <b>智能去重</b>
                  <i>按内容跳过批内重复及目标同名、同系列编号的相同文件。实况按整组比较。</i>
                </span>
              </label>
              <label class="opt">
                <input type="checkbox" v-model="dryRun" />
                <span>
                  <b>预演（不写文件）</b>
                  <i>只统计将要导出的文件，验证计划无误后再正式执行</i>
                </span>
              </label>
            </div>

            <!-- 安全说明 -->
            <div class="safety">
              只复制原件，保留 EXIF。导出日志包含原始路径，分享目标文件夹前请检查。
            </div>
          </div>

          <!-- ② 进行中 -->
          <div v-else-if="view === 'running'" class="dlg-body running">
            <div class="run-logo">{{ dryRun ? '🧮' : '📤' }}</div>
            <div class="run-text">{{ dryRun ? '正在统计…' : '正在导出…' }}</div>
            <div class="progress-track" role="progressbar" :aria-valuenow="percent" aria-label="导出进度">
              <div class="progress-fill" :style="{ width: percent + '%' }" />
            </div>
            <div class="run-counter">
              {{ progress.done }} / {{ progress.total }} <span class="pct">({{ percent }}%)</span>
            </div>
            <div class="run-current">{{ progress.current }}</div>
          </div>

          <!-- ③ 完成 -->
          <div v-else class="dlg-body">
            <div class="done-head" role="status">
              <span class="done-logo">{{ hasIssues ? '⚠️' : '✅' }}</span>
              <span class="done-title">{{ resultTitle }}</span>
            </div>
            <div v-if="summary" class="result">
              <div class="rrow rrow-main">
                <span>{{ dryRunDone ? '计划导出' : '成功导出' }}</span>
                <b>{{ totalExported }} 项</b>
              </div>
              <div class="rrow">
                <span>{{ dryRunDone ? '预计新增文件' : '已写入文件' }}</span>
                <b>{{ summary.copied_files }} 个</b>
              </div>
              <div class="rsub">
                <span>🖼 图片 {{ summary.exported_img }}</span>
                <span>🎬 视频 {{ summary.exported_vdo }}</span>
                <span>✨ 实况 {{ summary.exported_lpo }}</span>
              </div>
              <div class="rdiv" />
              <div class="rrow"><span>♻ 内容重复跳过</span><b>{{ summary.skipped_dedup }}</b></div>
              <div class="rrow"><span>⚠ 目标已存在跳过</span><b>{{ summary.skipped_conflict }}</b></div>
              <div class="rrow" :class="{ err: summary.skipped_error > 0 }">
                <span>✗ 失败</span><b>{{ summary.skipped_error }}</b>
              </div>
              <div v-if="summary.skipped_error && summary.copied_files && !dryRunDone && hasPairs" class="warn">
                已写入的文件可能包含未完整导出的实况照片，请检查错误详情并保留原件。
              </div>
              <details v-if="summary.errors.length" open class="errbox">
                <summary>错误详情（{{ summary.errors.length }}）</summary>
                <div v-for="(e, i) in summary.errors" :key="i" class="erritem">{{ e }}</div>
              </details>

              <details v-if="summary.warnings?.length" class="errbox">
                <summary>注意事项（{{ summary.warnings.length }}）</summary>
                <div v-for="(w, i) in summary.warnings" :key="i" class="erritem">{{ w }}</div>
              </details>
              <button v-if="summary.log_path" class="logrow" @click="openLog" :title="summary.log_path">
                📄 已保存导出日志，点击查看
              </button>
            </div>
          </div>

          <div v-if="error" role="alert" class="warn action-error">{{ error }}</div>

          <!-- 底部操作 -->
          <div class="dlg-foot">
            <template v-if="view === 'config'">
              <button class="btn ghost" @click="tryClose">取消</button>
              <button class="btn primary" :disabled="!canStart" @click="start">
                {{ dryRun ? '开始预演' : '开始导出' }}
              </button>
            </template>
            <template v-else-if="view === 'running'">
              <span class="foot-hint">导出进行中，请稍候…</span>
            </template>
            <template v-else>
              <button v-if="!dryRunDone && targetDir" class="btn ghost" @click="reveal">打开目标目录</button>
              <button v-if="dryRunDone || hasIssues" class="btn ghost" @click="backToConfig">返回设置</button>
              <button class="btn primary" @click="store.closeExport()">完成</button>
            </template>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<script setup lang="ts">
import { ref, computed, watch, nextTick } from "vue";
import { invoke, Channel } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { useEventListener } from "@vueuse/core";
import { useModalFocus, deactivateModal } from "../composables/useModalFocus";
import { useProjectStore } from "../stores/project";

interface ExportProgress {
  done: number;
  total: number;
  current: string;
}
// 字段为 serde 默认 snake_case（与 Rust ExportSummary 对齐）
interface ExportSummary {
  exported_img: number;
  exported_vdo: number;
  exported_lpo: number;
  copied_files: number;
  skipped_dedup: number;
  skipped_conflict: number;
  skipped_error: number;
  errors: string[];
  warnings?: string[];
  log_path: string | null;
}

const store = useProjectStore();
const { panel, trapFocus } = useModalFocus(() => store.exportOpen);
const error = ref("");
const picking = ref(false);
let requestId = 0;

const view = ref<"config" | "running" | "done">("config");
const targetDir = ref<string | null>(null);
const scope = ref<"all" | "marked">("all");
const organizeByDate = ref(true);
const dedup = ref(true);
const dryRun = ref(false);

const progress = ref<ExportProgress>({ done: 0, total: 0, current: "" });
const summary = ref<ExportSummary | null>(null);
const dryRunDone = ref(false);

const hasIssues = computed(() => !!summary.value && (
  summary.value.skipped_error > 0 || summary.value.errors.length > 0 || !!summary.value.warnings?.length
));
const resultTitle = computed(() => {
  const label = dryRunDone.value ? "预演" : "导出";
  if (summary.value?.skipped_error) return label + "有失败项";
  return label + (hasIssues.value ? "完成，有提示" : "完成");
});

watch(view, async () => {
  await nextTick();
  if (store.exportOpen) panel.value?.focus();
});

// 每次打开对话框复位到配置态
watch(
  () => store.exportOpen,
  (openNow) => {
    requestId++;
    picking.value = false;
    error.value = "";
    if (openNow) {
      scope.value = store.viewFilter === "marked" ? "marked" : "all";
      dryRun.value = false;
      view.value = "config";
      summary.value = null;
      progress.value = { done: 0, total: 0, current: "" };
    }
  }
);

const markedCount = computed(() => store.stats.marked);
const items = computed(() => scope.value === "marked" ? store.markedFiles : store.exportableFiles);

const hasPairs = computed(() => items.value.some((file) =>
  file.videoPath && file.videoPath !== file.sourcePath));

const percent = computed(() => {
  const { done, total } = progress.value;
  return total === 0 ? 0 : Math.round((done / total) * 100);
});

const totalExported = computed(() =>
  summary.value
    ? summary.value.exported_img + summary.value.exported_vdo + summary.value.exported_lpo
    : 0
);

// 前端预校验目标路径（后端为权威，这里仅即时提示）
function normPath(p: string): string {
  const dir = p.replace(/\\/g, "/").replace(/\/+$/, "");
  return /^(?:[A-Za-z]:|\/\/)/.test(dir) ? dir.toLowerCase() : dir;
}
const targetError = computed(() => {
  if (!targetDir.value || !store.sourceDir) return null;
  const t = normPath(targetDir.value);
  const s = normPath(store.sourceDir);
  if (t === s) return "目标目录不能与源目录相同";
  if (t.startsWith(s + "/")) return "目标目录不能位于源目录内部";
  if (s.startsWith(t + "/")) return "源目录不能位于目标目录内部";
  return null;
});

const canStart = computed(
  () => store.exportOpen && store.canExport && !store.transferring && view.value === "config" && !picking.value && !!targetDir.value && !targetError.value && items.value.length > 0
);

async function pickTarget() {
  if (!store.exportOpen || view.value !== "config" || picking.value) return;
  const request = ++requestId;
  picking.value = true;
  error.value = "";
  try {
    const picked = await open({ directory: true, multiple: false });
    if (request === requestId && typeof picked === "string") targetDir.value = picked;
  } catch (e) {
    if (request === requestId) error.value = "选择目录失败：" + String(e);
  } finally {
    if (request === requestId) picking.value = false;
  }
}

async function start() {
  if (!store.exportOpen || !canStart.value || !targetDir.value || !store.sourceDir) return;
  const request = ++requestId;
  store.transferring = true;
  error.value = "";
  view.value = "running";
  dryRunDone.value = dryRun.value;
  progress.value = { done: 0, total: items.value.length, current: "" };

  const channel = new Channel<ExportProgress>();
  channel.onmessage = (m) => {
    if (request === requestId && view.value === "running") progress.value = m;
  };

  const payload = items.value.map((f) => ({
    sourcePath: f.sourcePath,
    revision: f.revision,
    mediaType: f.mediaType,
    captureTime: f.captureTime,
    videoPath: f.videoPath,
  }));

  try {
    summary.value = await invoke<ExportSummary>("export_files", {
      items: payload,
      options: {
        target: targetDir.value,
        sourceDir: store.sourceDir,
        organizeByDate: organizeByDate.value,
        dedup: dedup.value,
        dryRun: dryRun.value,
      },
      onProgress: channel,
    });
    view.value = "done";
  } catch (e) {
    // 后端安全校验失败等：退回配置态并提示
    view.value = "config";
    error.value = "导出失败：" + String(e);
  } finally {
    store.transferring = false;
  }
}

function backToConfig() {
  error.value = "";
  view.value = "config";
  summary.value = null;
}

async function reveal() {
  if (store.exportOpen && targetDir.value) {
    try {
      // 走 Rust 端 explorer：opener 的 path 作用域为空集，前端 openPath 会被 ForbiddenPath 拒绝
      await invoke("reveal_path", { path: targetDir.value });
    } catch (e) {
      error.value = "打开目录失败：" + String(e);
    }
  }
}

async function openLog() {
  if (!store.exportOpen || !summary.value?.log_path) return;
  try {
    // 走 Rust 端默认程序打开：opener 的 path 作用域为空集，前端 openPath 会被 ForbiddenPath 拒绝
    await invoke("open_path_default", { path: summary.value.log_path });
  } catch (e) {
    error.value = "打开日志失败：" + String(e);
  }
}

function tryClose() {
  if (view.value === "running") return; // 运行中不允许关闭
  store.closeExport();
}

useEventListener(window, "keydown", (e: KeyboardEvent) => {
  if (!store.exportOpen || e.defaultPrevented) return;
  if (e.key === "Escape") {
    e.preventDefault();
    tryClose();
  }
});
</script>

<style scoped>
.overlay {
  position: fixed;
  inset: 0;
  z-index: 1100;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(8, 8, 8, 0.66);
  backdrop-filter: blur(4px);
}

.panel {
  width: 480px;
  max-width: calc(100vw - 48px);
  max-height: calc(100vh - 80px);
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 12px;
  overflow: hidden;
  box-shadow: 0 24px 60px rgba(0, 0, 0, 0.5);
}

.dlg-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 14px 16px;
  border-bottom: 1px solid var(--border);
}
.dlg-title {
  font-size: 14px;
  font-weight: 700;
  color: var(--text-primary);
}
.x {
  background: none;
  border: none;
  color: var(--text-secondary);
  font-size: 14px;
  cursor: pointer;
  padding: 2px 6px;
  border-radius: 4px;
}
.x:hover:not(:disabled) { background: var(--bg-card); color: var(--text-primary); }
.x:disabled { opacity: 0.3; cursor: default; }

.dlg-body {
  padding: 16px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.field { display: flex; flex-direction: column; gap: 7px; }
.flabel { font-size: 12px; color: var(--text-secondary); font-weight: 600; }

.target-row { display: flex; gap: 8px; }
.target-box {
  flex: 1;
  min-width: 0;
  padding: 8px 10px;
  background: var(--bg-base);
  border: 1px solid var(--border);
  border-radius: 6px;
  font-size: 12px;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  direction: rtl;
  text-align: left;
}
.target-box.placeholder { color: var(--text-secondary); direction: ltr; }

.warn { font-size: 12px; color: #f59e0b; }

.action-error { padding: 0 16px 12px; overflow-wrap: anywhere; max-height: 120px; overflow-y: auto; }
.seg { display: flex; gap: 8px; }
.seg-btn {
  flex: 1;
  padding: 9px;
  background: var(--bg-card);
  border: 1px solid var(--border);
  border-radius: 6px;
  color: var(--text-secondary);
  font-size: 12px;
  cursor: pointer;
  transition: all 0.15s;
}
.seg-btn b { color: var(--text-primary); margin-left: 4px; }
.seg-btn:hover { background: var(--bg-card-hover); }
.seg-btn.on {
  border-color: var(--accent);
  color: var(--accent);
  background: var(--accent-dim);
}
.seg-btn.on b { color: var(--accent); }

.opt {
  display: flex;
  gap: 9px;
  align-items: flex-start;
  cursor: pointer;
  padding: 2px 0;
}
.opt input { margin-top: 2px; accent-color: var(--accent); cursor: pointer; }
.opt span { display: flex; flex-direction: column; gap: 1px; }
.opt b { font-size: 13px; color: var(--text-primary); font-weight: 500; }
.opt i { font-size: 11px; color: var(--text-secondary); font-style: normal; }

.safety {
  font-size: 11px;
  color: var(--text-secondary);
  background: var(--bg-base);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 8px 10px;
  line-height: 1.5;
}

/* 进行中 */
.running { align-items: center; text-align: center; padding: 28px 16px; }
.run-logo { font-size: 40px; }
.run-text { font-size: 15px; font-weight: 600; color: var(--text-primary); }
.progress-track {
  width: 100%;
  height: 8px;
  background: var(--bg-card);
  border-radius: 4px;
  overflow: hidden;
}
.progress-fill {
  height: 100%;
  background: var(--accent);
  border-radius: 4px;
  transition: width 0.2s ease;
}
.run-counter { font-size: 13px; color: var(--text-primary); font-variant-numeric: tabular-nums; }
.pct { color: var(--text-secondary); }
.run-current {
  font-size: 11px;
  color: var(--text-secondary);
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  min-height: 14px;
}

/* 完成 */
.done-head { display: flex; align-items: center; gap: 8px; }
.done-logo { font-size: 20px; }
.done-title { font-size: 15px; font-weight: 700; color: var(--text-primary); }
.result { display: flex; flex-direction: column; gap: 7px; }
.rrow {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 13px;
  color: var(--text-secondary);
}
.rrow b { color: var(--text-primary); font-variant-numeric: tabular-nums; }
.rrow-main { font-size: 14px; }
.rrow-main span { color: var(--text-primary); font-weight: 600; }
.rrow-main b { color: var(--accent); }
.rrow.err b { color: #ef4444; }
.rsub {
  display: flex;
  gap: 14px;
  font-size: 12px;
  color: var(--text-secondary);
  padding-left: 2px;
}
.rdiv { height: 1px; background: var(--border); margin: 3px 0; }
.errbox {
  margin-top: 4px;
  font-size: 11px;
  color: var(--text-secondary);
}
.errbox summary { cursor: pointer; color: #ef4444; }
.erritem {
  padding: 3px 0;
  border-bottom: 1px solid var(--border);
  word-break: break-all;
}

.logrow {
  margin-top: 6px;
  width: 100%;
  text-align: left;
  background: var(--bg-base);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 7px 10px;
  font-size: 12px;
  color: var(--text-secondary);
  cursor: pointer;
  transition: color 0.15s, border-color 0.15s;
}
.logrow:hover { color: var(--text-primary); border-color: #555; }

/* 底部 */
.dlg-foot {
  display: flex;
  justify-content: flex-end;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  padding: 12px 16px;
  border-top: 1px solid var(--border);
}
.foot-hint { font-size: 12px; color: var(--text-secondary); }

.btn {
  padding: 8px 16px;
  border-radius: 6px;
  font-size: 13px;
  cursor: pointer;
  border: 1px solid var(--border);
  background: var(--bg-card);
  color: var(--text-primary);
  transition: all 0.15s;
}
.btn:hover { background: var(--bg-card-hover); }
.btn.ghost { background: none; color: var(--text-secondary); }
.btn.ghost:hover { color: var(--text-primary); }
.btn.primary {
  background: var(--accent);
  color: #000;
  border-color: var(--accent);
  font-weight: 600;
}
.btn.primary:hover { filter: brightness(1.1); background: var(--accent); }
.btn.primary:disabled { opacity: 0.4; cursor: default; filter: none; }

/* 过渡 */
.dlg-enter-active, .dlg-leave-active { transition: opacity 0.18s ease; }
.dlg-enter-from, .dlg-leave-to { opacity: 0; }
.dlg-enter-active .panel, .dlg-leave-active .panel { transition: transform 0.2s var(--ease-out); }
.dlg-enter-from .panel, .dlg-leave-to .panel { transform: scale(0.96) translateY(8px); }
</style>
