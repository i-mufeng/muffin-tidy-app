import { defineStore } from "pinia";
import { ref, computed, shallowReactive } from "vue";
import { createWorkset, sameItem } from "./workset";
import { convertFileSrc, invoke, Channel } from "@tauri-apps/api/core";

export type FileStatus = "normal" | "marked" | "removed";
export type LiveType = "apple" | "android" | "huawei" | null;

// Extensions that need Rust-side conversion (WIC) — can't use convertFileSrc directly
export const WIC_EXTS = new Set(["heic","heif","cr2","cr3","nef","nrw","arw","srf","sr2",
  "dng","orf","rw2","raf","pef","rwl","srw"]);

export function needsRustConvert(path: string): boolean {
  const ext = path.split(".").pop()?.toLowerCase() ?? "";
  return WIC_EXTS.has(ext);
}

export interface ProjectFile {
  id: string;
  sourcePath: string;
  revision?: string;
  mediaType: "img" | "vdo" | "lpo";
  status: FileStatus;
  order: number;
  partiallyMarked: boolean;
  captureTime: string;
  fileSize: number;
  liveType: LiveType;
  videoPath: string | null;
  videoUrl: string | null;
  duration: number | null;
  exifInfo: Record<string, string>;
}

interface ScanResult {
  id: string;
  source_path: string;
  revision?: string;
  media_type: "img" | "vdo" | "lpo";
  capture_time: string;
  file_size: number;
  live_type: LiveType;
  video_path: string | null;
  duration: number | null;
  exif_info: Record<string, string>;
}

const PRELOAD_LIMIT = 48;
const MAPPING_SLICE_MS = 8;

interface ScanBatch { files: ScanResult[]; total: number; done: boolean; warnings?: string[] }

export interface ScanProgress {
  stage: "discovering" | "metadata" | "pairing" | "loading";
  current: number;
  total: number;
}

export const useProjectStore = defineStore("project", () => {
  const sourceDir = ref<string | null>(null);
  const workset = createWorkset();
  const { files, exportableFiles, markedFiles, removedFiles, stats, pendingEdits, partialMarks } = workset;
  const focusedIndex = ref(0);
  const isScanning = ref(false);
  const isRefreshing = ref(false);
  const scanProgress = ref<ScanProgress>({ stage: "discovering", current: 0, total: 0 });
  const scanError = ref<string | null>(null);
  const scanWarnings = ref<string[]>([]);
  const isCommitting = ref(false);

  // 加载阶段状态机：idle → scanning → preloading → ready
  const phase = ref<"idle" | "scanning" | "preloading" | "ready">("idle");
  const preload = ref({ done: 0, total: 0 });

  // 大图浏览器开关（打开时由 Lightbox 接管键盘）
  const viewerOpen = ref(false);

  // 导出对话框开关（打开时挂起网格键盘）
  const exportOpen = ref(false);
  const importOpen = ref(false);
  const helpOpen = ref(false);
  const transferring = ref(false);
  const modalOpen = computed(() => importOpen.value || exportOpen.value || viewerOpen.value || helpOpen.value);
  const canExport = computed(() => phase.value === "ready" && !isScanning.value &&
    viewFilter.value !== "removed" && visibleFiles.value.length > 0);
  // 成功复制的文件保留在本地，重置工作集不删除尚未导出的照片。
  const importTempDir = ref<string | null>(null);
  const viewFilter = ref<"all" | "marked" | "removed">("all");
  const toast = ref<string | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | null = null;
  let scanRequestId = 0;
  let committedGeneration: number | null = null;
  let interruptScan: (() => void) | undefined;

  const visibleFiles = computed(() => viewFilter.value === "removed" ? removedFiles.value :
    viewFilter.value === "marked" ? markedFiles.value : exportableFiles.value);

  const focusedFile = computed(() => visibleFiles.value[focusedIndex.value] ?? null);

  async function appendScanResults(results: ScanResult[], requestId: number, mapped: ProjectFile[], total: number,
    slice: { until: number }) {
    for (let offset = 0; offset < results.length; offset += 500) {
      // Yield before the first batch and between short time slices. A scan
      // can deliver hundreds of small batches faster than WebView timers.
      if (performance.now() >= slice.until) {
        await new Promise<void>((resolve) => setTimeout(resolve, 0));
        slice.until = performance.now() + MAPPING_SLICE_MS;
      }
      if (requestId !== scanRequestId) return null;
      mapped.push(...results.slice(offset, offset + 500).map((r, index) => shallowReactive<ProjectFile>({
        order: mapped.length + index,
        partiallyMarked: false,
        id: r.id,
        sourcePath: r.source_path,
        revision: r.revision,
        mediaType: r.media_type,
        status: "normal",
        captureTime: r.capture_time,
        fileSize: r.file_size,
        liveType: r.live_type,
        videoPath: r.video_path,
        videoUrl: r.video_path
          ? r.live_type === "android"
            ? convertFileSrc(r.source_path, "mtidy-mphoto")
            : convertFileSrc(r.video_path, "mtidy-video")
          : r.media_type === "vdo"
            ? convertFileSrc(r.source_path, "mtidy-video")
            : null,
        duration: r.duration,
        exifInfo: r.exif_info,
      })));
      scanProgress.value = { stage: "loading", current: mapped.length, total };
    }
    return mapped;
  }

  function scanChannel(requestId: number) {
    const channel = new Channel<ScanProgress>();
    channel.onmessage = (progress) => {
      if (requestId === scanRequestId && isScanning.value && scanProgress.value.stage !== "loading") {
        scanProgress.value = progress;
      }
    };
    return channel;
  }

  async function scanFiles(path: string, requestId: number): Promise<ProjectFile[] | null> {
    const mapped: ProjectFile[] = [];
    const slice = { until: 0 };
    let processing = Promise.resolve();
    let finish!: () => void;
    let fail!: (error: unknown) => void;
    const delivered = new Promise<void>((resolve, reject) => { finish = resolve; fail = reject; });
    const onFiles = new Channel<ScanBatch>();
    let total: number | undefined;
    let complete = false;
    let warnings: string[] = [];
    onFiles.onmessage = (batch) => {
      if (requestId !== scanRequestId || complete) return;
      total ??= batch.total;
      complete = batch.done;
      processing = processing.then(async () => {
        if (requestId !== scanRequestId) return;
        if (batch.total !== total || mapped.length + batch.files.length > total ||
          (batch.done && mapped.length + batch.files.length !== total)) {
          throw new Error("扫描结果不完整，请重新扫描");
        }
        scanProgress.value = { stage: "loading", current: mapped.length, total };
        await appendScanResults(batch.files, requestId, mapped, total, slice);
        if (batch.warnings) warnings = warnings.concat(batch.warnings);
      });
      processing.catch(fail);
      if (batch.done) processing.then(finish, fail);
    };
    // A cancelled native command may never deliver its last Channel message.
    const cancelled = new Promise<void>((resolve) => { interruptScan = resolve; });
    try {
      const result = await Promise.race([
        Promise.all([
          invoke<number>("scan_directory", { path, onProgress: scanChannel(requestId), onFiles }),
          delivered,
        ]),
        cancelled,
      ]);
      if (!result || requestId !== scanRequestId) return null;
      const [generation] = result;
      if (generation !== undefined) {
        if (!Number.isSafeInteger(generation)) throw new Error("扫描版本无效，请重新扫描");
        isCommitting.value = true;
        await invoke("commit_scan", { generation });
        if (requestId !== scanRequestId) return null;
      }
      scanWarnings.value = warnings;
      committedGeneration = generation ?? null;
      return mapped;
    } finally {
      if (requestId === scanRequestId) {
        isCommitting.value = false;
        interruptScan = undefined;
      }
    }
  }

  async function openDirectory(path: string) {
    if (isScanning.value || modalOpen.value) return false;
    const requestId = ++scanRequestId;
    sourceDir.value = path;
    if (path !== importTempDir.value) importTempDir.value = null;
    phase.value = "scanning";
    isScanning.value = true;
    isRefreshing.value = false;
    scanProgress.value = { stage: "discovering", current: 0, total: 0 };
    scanError.value = null;
    scanWarnings.value = [];
    workset.clear();
    isCommitting.value = false;
    focusedIndex.value = 0;
    viewFilter.value = "all";
    preload.value = { done: 0, total: 0 };

    let mapped: ProjectFile[] | null;
    try {
      mapped = await scanFiles(path, requestId);
    } catch (e) {
      if (requestId !== scanRequestId) return false;
      ++scanRequestId; // Discard any already queued batches from a failed transfer.
      scanError.value = String(e);
      // 扫描失败 → 退回首页并把错误抛给调用方
      phase.value = "idle";
      sourceDir.value = null;
      isScanning.value = false;
      throw e;
    }
    if (!mapped || requestId !== scanRequestId) return false;
    workset.publish(mapped);
    isScanning.value = false;

    // 空目录直接就绪；否则进入受控预热阶段（带进度条）
    if (files.value.length === 0) {
      phase.value = "ready";
      return true;
    }
    phase.value = "preloading";
    preload.value = { done: 0, total: Math.min(PRELOAD_LIMIT, files.value.length) };
    startPreload(requestId);
    return true;
  }

  async function refreshDirectory() {
    if (!sourceDir.value || isScanning.value || phase.value !== "ready" || modalOpen.value) return false;
    const path = sourceDir.value;
    const requestId = ++scanRequestId;
    isScanning.value = true;
    isRefreshing.value = true;
    scanProgress.value = { stage: "discovering", current: 0, total: 0 };
    scanError.value = null;

    let mapped: ProjectFile[] | null;
    try {
      mapped = await scanFiles(path, requestId);
    } catch (e) {
      if (requestId !== scanRequestId) return false;
      ++scanRequestId; // Discard any already queued batches from a failed transfer.
      isScanning.value = false;
      isRefreshing.value = false;
      scanError.value = String(e);
      throw e;
    }
    if (!mapped || requestId !== scanRequestId) return false;
    // Use edits as of commit time, including changes made during this refresh.
    const focused = focusedFile.value;
    workset.publish(mapped, scanWarnings.value.length > 0);
    const next = visibleFiles.value.findIndex((item) => item.sourcePath === focused?.sourcePath);
    if (viewerOpen.value && (!focused || next < 0 || !sameItem(visibleFiles.value[next], focused))) closeViewer();
    setFocus(next < 0 ? focusedIndex.value : next);
    isScanning.value = false;
    isRefreshing.value = false;
    toast.value = `已刷新，共 ${files.value.length} 个媒体`;
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast.value = null), 1800);
    return true;
  }

  function cancelRefresh() {
    if (!isRefreshing.value || isCommitting.value) return;
    ++scanRequestId;
    interruptScan?.();
    interruptScan = undefined;
    invoke("cancel_scan").catch(() => {});
    isScanning.value = false;
    isRefreshing.value = false;
    toast.value = "已取消刷新";
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast.value = null), 1800);
  }

  function setFilter(filter: "all" | "marked" | "removed") {
    if (filter === viewFilter.value || modalOpen.value) return;
    const current = focusedFile.value;
    viewFilter.value = filter;
    setFocus(current ? visibleFiles.value.indexOf(current) : 0);
  }

  // 受控预热：Rust 端 2 线程生成缩略图缓存，Channel 回传进度
  function startPreload(requestId: number) {
    const channel = new Channel<{ done: number; total: number }>();
    channel.onmessage = (msg) => {
      if (requestId !== scanRequestId) return;
      preload.value = msg;
      if (msg.done >= msg.total && phase.value === "preloading") {
        phase.value = "ready";
      }
    };
    const paths = files.value.slice(0, PRELOAD_LIMIT).map((f) => f.sourcePath);
    invoke("preload_thumbnails", { paths, onProgress: channel }).catch(() => {}).then(() => {
      // 预热失败也允许进入，缩略图会按需懒加载
      if (requestId === scanRequestId && phase.value === "preloading") phase.value = "ready";
    });
  }

  // 用户跳过预热，直接进入网格（后台预热仍在继续）
  function skipPreload() {
    phase.value = "ready";
  }

  function reconcileFocus(preferred?: ProjectFile) {
    const next = preferred ? visibleFiles.value.indexOf(preferred) : -1;
    setFocus(next < 0 ? focusedIndex.value : next);
    if (!visibleFiles.value.length) closeViewer();
  }

  function setStatus(file: ProjectFile, status: FileStatus | "restore") {
    if (file.status === status) return;
    workset.change(file, status);
    reconcileFocus();
  }

  function toggleMark(index: number) {
    const file = visibleFiles.value[index];
    if (!file || file.status === "removed") return;
    setStatus(file, file.status === "marked" ? "normal" : "marked");
  }

  function removeFile(index: number) {
    const file = visibleFiles.value[index];
    if (file) setStatus(file, "removed");
  }

  function restoreFile(index: number) {
    const file = visibleFiles.value[index];
    if (file?.status === "removed") setStatus(file, "restore");
  }

  function undoLast() {
    const result = workset.undo();
    if (!result) return;
    if (result === "unavailable") {
      toast.value = "相关文件暂时无法读取，请刷新后再撤销";
    } else {
      const { file, previous } = result;
      reconcileFocus(file);
      toast.value = previous === "removed" ? "已撤销移除" : previous === "marked" ? "已撤销标记" : "已撤销操作";
    }
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast.value = null), 1800);
  }

  function moveFocus(delta: number) {
    const len = visibleFiles.value.length;
    if (len === 0) return;
    focusedIndex.value = Math.max(0, Math.min(len - 1, focusedIndex.value + delta));
  }

  function setFocus(index: number) {
    focusedIndex.value = Math.max(0, Math.min(visibleFiles.value.length - 1, index));
  }

  function openViewer(index: number) {
    if (!visibleFiles.value[index] || modalOpen.value) return;
    setFocus(index);
    viewerOpen.value = true;
  }
  function closeViewer() {
    viewerOpen.value = false;
  }

  function openExport() {
    if (canExport.value && !modalOpen.value) exportOpen.value = true;
  }
  function closeExport() {
    exportOpen.value = false;
  }

  function openImport() {
    if (phase.value !== "idle" || modalOpen.value) return;
    importOpen.value = true;
  }

  function closeImport() {
    importOpen.value = false;
  }

  async function openImportedDirectory(path: string): Promise<boolean> {
    if (!path.trim()) throw new Error("手机导入未返回有效的本地目录");
    if (isScanning.value) throw new Error("请等待当前扫描完成后再导入");
    importTempDir.value = path;
    // 转入现有扫描页面，失败由首页 scanError 展示，避免重开弹窗覆盖错误。
    importOpen.value = false;
    return await openDirectory(path);
  }

  function reset() {
    committedGeneration = null;
    const shouldCancelScan = sourceDir.value !== null;
    ++scanRequestId;
    interruptScan?.();
    interruptScan = undefined;
    if (toastTimer) clearTimeout(toastTimer);
    scanWarnings.value = [];
    workset.clear();
    isCommitting.value = false;
    if (shouldCancelScan) invoke("cancel_scan", { reset: true }).catch(() => {});
    sourceDir.value = null;
    scanError.value = null;
    scanProgress.value = { stage: "discovering", current: 0, total: 0 };
    focusedIndex.value = 0;
    phase.value = "idle";
    preload.value = { done: 0, total: 0 };
    viewerOpen.value = false;
    exportOpen.value = false;
    importOpen.value = false;
    importTempDir.value = null;
    viewFilter.value = "all";
    toast.value = null;
    isScanning.value = false;
    isRefreshing.value = false;
  }

  function snapshotWorkset() {
    if (phase.value !== "ready" || isScanning.value || !sourceDir.value) {
      throw new Error("请在目录扫描完成后再迁入图库");
    }
    return {
      path: sourceDir.value, device: sourceDir.value === importTempDir.value,
      generation: committedGeneration, members: workset.snapshotMembers(),
    };
  }

  return {
    snapshotWorkset, sourceDir, files, focusedIndex, isScanning, isRefreshing, scanProgress, scanError, phase, preload, viewerOpen, exportOpen, importOpen, importTempDir,
    viewFilter, toast, visibleFiles, exportableFiles, stats, focusedFile,
    scanWarnings, pendingEdits, partialMarks, markedFiles, isCommitting, canExport, helpOpen, modalOpen, transferring,
    openDirectory, refreshDirectory, cancelRefresh, setFilter, skipPreload, toggleMark, removeFile, restoreFile, undoLast, moveFocus, setFocus,
    openViewer, closeViewer, openExport, closeExport, openImport, closeImport, openImportedDirectory, reset,
  };
});
