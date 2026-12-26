import { beforeEach, describe, expect, mock, test } from "bun:test";
import { createPinia, setActivePinia } from "pinia";

class TestChannel<T = unknown> {
  onmessage: (message: T) => void = () => {};
}

interface PendingCall {
  command: string;
  args: Record<string, any>;
  resolve: (value: any) => void;
  reject: (error: unknown) => void;
}

let calls: PendingCall[] = [];
mock.module("@tauri-apps/api/core", () => ({
  Channel: TestChannel,
  convertFileSrc: (path: string, protocol = "asset") => `${protocol}://${path}`,
  invoke: (command: string, args: Record<string, any> = {}) => {
    if (command === "cancel_scan") return Promise.resolve();
    return new Promise((resolve, reject) => calls.push({ command, args, reject, resolve: (value) => {
      if (command === "scan_directory" && Array.isArray(value)) {
        // Match the native bounded Channel contract, including the empty final batch.
        for (let offset = 0; offset < Math.max(value.length, 1); offset += 256) {
          args.onFiles.onmessage({ files: value.slice(offset, offset + 256), total: value.length, done: offset + 256 >= value.length });
        }
        resolve(undefined);
      } else resolve(value);
    } }));
  },
}));

const { useProjectStore } = await import("../src/stores/project");

function media(index: number, directory = "/photos") {
  return {
    id: String(index), source_path: `${directory}/${index}.jpg`, media_type: "img",
    capture_time: "2026-09-29T12:00:00", file_size: 1024,
    live_type: null, video_path: null, duration: null, exif_info: {},
  };
}

function lastCall(command: string) {
  const call = calls.filter((candidate) => candidate.command === command).at(-1);
  expect(call).toBeDefined();
  return call!;
}

async function openReady(store: ReturnType<typeof useProjectStore>) {
  const opened = store.openDirectory("/photos");
  lastCall("scan_directory").resolve([media(1), media(2)]);
  expect(await opened).toBe(true);
  lastCall("preload_thumbnails").args.onProgress.onmessage({ done: 2, total: 2 });
  expect(store.phase).toBe("ready");
}

beforeEach(() => {
  calls = [];
  setActivePinia(createPinia());
});

describe("asynchronous directory scanning", () => {
  test("reports scan progress and proceeds through thumbnail preload", async () => {
    const store = useProjectStore();
    const opened = store.openDirectory("/photos");
    const scan = lastCall("scan_directory");
    expect(store.phase).toBe("scanning");
    scan.args.onProgress.onmessage({ stage: "metadata", current: 1, total: 2 });
    expect(store.scanProgress).toEqual({ stage: "metadata", current: 1, total: 2 });
    scan.resolve([media(1), media(2)]);
    expect(await opened).toBe(true);
    expect(store.files).toHaveLength(2);
    expect(store.phase).toBe("preloading");
    lastCall("preload_thumbnails").args.onProgress.onmessage({ done: 2, total: 2 });
    expect(store.phase).toBe("ready");
    expect(store.isScanning).toBe(false);
  });

  test("empty directory becomes ready without starting thumbnail work", async () => {
    const store = useProjectStore();
    const opened = store.openDirectory("/empty");
    lastCall("scan_directory").resolve([]);
    expect(await opened).toBe(true);
    expect(store.phase).toBe("ready");
    expect(store.files).toHaveLength(0);
    expect(calls.some((call) => call.command === "preload_thumbnails")).toBe(false);
  });

  test("cancelled scan cannot update a replacement scan with late progress or results", async () => {
    const store = useProjectStore();
    const first = store.openDirectory("/first");
    const oldScan = lastCall("scan_directory");
    store.reset();
    const second = store.openDirectory("/second");
    const newScan = lastCall("scan_directory");
    newScan.args.onProgress.onmessage({ stage: "metadata", current: 1, total: 10 });
    oldScan.args.onProgress.onmessage({ stage: "pairing", current: 50, total: 50 });
    oldScan.resolve([media(1, "/first")]);
    expect(await first).toBe(false);
    expect(store.sourceDir).toBe("/second");
    expect(store.scanProgress).toEqual({ stage: "metadata", current: 1, total: 10 });
    expect(store.files).toHaveLength(0);
    newScan.resolve([]);
    expect(await second).toBe(true);
  });

  test("old thumbnail progress and errors cannot complete a new directory preload", async () => {
    const store = useProjectStore();
    const first = store.openDirectory("/first");
    lastCall("scan_directory").resolve([media(1, "/first")]);
    await first;
    const oldPreload = lastCall("preload_thumbnails");
    store.reset();
    const second = store.openDirectory("/second");
    lastCall("scan_directory").resolve([media(2, "/second"), media(3, "/second")]);
    await second;
    oldPreload.args.onProgress.onmessage({ done: 1, total: 1 });
    oldPreload.reject(new Error("old preload failed"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(store.phase).toBe("preloading");
    expect(store.preload).toEqual({ done: 0, total: 2 });
    lastCall("preload_thumbnails").args.onProgress.onmessage({ done: 2, total: 2 });
    expect(store.phase).toBe("ready");
  });

  test("refresh preserves edits made while the scan is running", async () => {
    const store = useProjectStore();
    await openReady(store);
    const refreshed = store.refreshDirectory();
    store.toggleMark(0);
    store.removeFile(1);
    lastCall("scan_directory").resolve([media(1), media(2), media(3)]);
    expect(await refreshed).toBe(true);
    expect(store.files.map((file) => file.status)).toEqual(["marked", "removed", "normal"]);
    expect(store.isRefreshing).toBe(false);
  });

  test("cancelled refresh retains existing files and ignores late responses", async () => {
    const store = useProjectStore();
    await openReady(store);
    store.toggleMark(0);
    const refreshed = store.refreshDirectory();
    const scan = lastCall("scan_directory");
    store.cancelRefresh();
    scan.args.onProgress.onmessage({ stage: "metadata", current: 99, total: 100 });
    scan.resolve([media(3)]);
    expect(await refreshed).toBe(false);
    expect(store.files.map((file) => file.id)).toEqual(["1", "2"]);
    expect(store.files[0].status).toBe("marked");
    expect(store.isScanning).toBe(false);
    expect(store.scanProgress.current).not.toBe(99);
  });

  test("large result mapping yields to cancellation before publishing files", async () => {
    const store = useProjectStore();
    const opened = store.openDirectory("/photos");
    lastCall("scan_directory").resolve(Array.from({ length: 5000 }, (_, index) => media(index)));
    const cancellation = new Promise<void>((resolve) => setTimeout(() => {
      expect(store.isScanning).toBe(true);
      store.reset();
      resolve();
    }, 0));
    expect(await opened).toBe(false);
    await cancellation;
    expect(store.phase).toBe("idle");
    expect(store.files).toHaveLength(0);
    expect(calls.some((call) => call.command === "preload_thumbnails")).toBe(false);
  });

  test("large library preloads only 48 items and receives bounded batches", async () => {
    const store = useProjectStore();
    const opened = store.openDirectory("/photos");
    lastCall("scan_directory").resolve(Array.from({ length: 20000 }, (_, index) => media(index)));
    expect(await opened).toBe(true);
    expect(store.files).toHaveLength(20000);
    expect(lastCall("preload_thumbnails").args.paths).toHaveLength(48);
    expect(store.preload.total).toBe(48);
    expect(store.scanProgress).toEqual({ stage: "loading", current: 20000, total: 20000 });
  });

  test("command completion waits for the final result batch", async () => {
    const store = useProjectStore();
    const opened = store.openDirectory("/photos");
    const scan = lastCall("scan_directory");
    scan.resolve(undefined);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(store.isScanning).toBe(true);
    scan.args.onFiles.onmessage({ files: [media(1)], total: 1, done: true });
    expect(await opened).toBe(true);
    expect(store.files).toHaveLength(1);
  });

  test("small queued batches keep scan order and cannot publish a truncated refresh", async () => {
    const store = useProjectStore();
    await openReady(store);
    store.toggleMark(1);
    const refresh = store.refreshDirectory();
    const scan = lastCall("scan_directory");
    for (let i = 1; i <= 33; i++) {
      scan.args.onFiles.onmessage({ files: [media(i)], total: 33, done: i === 33 });
    }
    scan.resolve(undefined);
    expect(await refresh).toBe(true);
    expect(store.files.map(f => f.order)).toEqual(Array.from({ length: 33 }, (_, i) => i));
    expect(store.markedFiles[0].id).toBe("2");
    const truncated = store.refreshDirectory();
    const next = lastCall("scan_directory");
    next.args.onFiles.onmessage({ files: [media(1)], total: 3, done: false });
    next.args.onFiles.onmessage({ files: [media(2)], total: 3, done: true });
    next.resolve(90);
    await expect(truncated).rejects.toThrow("扫描结果不完整");
    expect(calls.some(c => c.command === "commit_scan")).toBe(false);
    expect(store.files).toHaveLength(33);
    expect(store.markedFiles[0].id).toBe("2");
  });

  test("failed partial transfer ignores already queued and late batches", async () => {
    const store = useProjectStore();
    const opened = store.openDirectory("/photos");
    const scan = lastCall("scan_directory");
    scan.args.onFiles.onmessage({ files: [media(1)], total: 2, done: false });
    scan.reject("transfer failed");
    await expect(opened).rejects.toBe("transfer failed");
    const progress = { ...store.scanProgress };
    scan.args.onFiles.onmessage({ files: [media(2)], total: 2, done: true });
    await new Promise((resolve) => setTimeout(resolve, 5));
    expect(store.files).toHaveLength(0);
    expect(store.scanProgress).toEqual(progress);
    expect(store.phase).toBe("idle");
  });

  test("scan failure is visible and reset clears the error", async () => {
    const store = useProjectStore();
    const opened = store.openDirectory("/missing");
    lastCall("scan_directory").reject(new Error("directory unavailable"));
    await opened.catch(() => {});
    expect(store.phase).toBe("idle");
    expect(String(store.scanError)).toContain("directory unavailable");
    expect(store.isScanning).toBe(false);
    store.reset();
    expect(store.scanError).toBeFalsy();
  });

  test("failed opening can be retried successfully", async () => {
    const store = useProjectStore();
    const failed = store.openDirectory("/offline");
    lastCall("scan_directory").reject("directory unavailable");
    await expect(failed).rejects.toBe("directory unavailable");
    expect(store.scanError).toBeTruthy();
    const retry = store.openDirectory("/photos");
    expect(store.scanError).toBeFalsy();
    expect(store.isScanning).toBe(true);
    lastCall("scan_directory").resolve([]);
    expect(await retry).toBe(true);
    expect(store.phase).toBe("ready");
  });

  test("failed refresh preserves workspace and allows a successful retry", async () => {
    const store = useProjectStore();
    await openReady(store);
    store.toggleMark(0);
    const failed = store.refreshDirectory();
    lastCall("scan_directory").reject("drive disconnected");
    await expect(failed).rejects.toBe("drive disconnected");
    expect(store.scanError).toBe("drive disconnected");
    expect(store.phase).toBe("ready");
    expect(store.isScanning).toBe(false);
    expect(store.isRefreshing).toBe(false);
    expect(store.files).toHaveLength(2);
    expect(store.files[0].status).toBe("marked");
    const retry = store.refreshDirectory();
    expect(store.scanError).toBeFalsy();
    lastCall("scan_directory").resolve([media(1), media(2), media(3)]);
    expect(await retry).toBe(true);
    expect(store.files).toHaveLength(3);
    expect(store.files[0].status).toBe("marked");
  });
});


describe("native manifest commits", () => {
  const deliver = (generation: number) => {
    const scan = lastCall("scan_directory");
    scan.args.onFiles.onmessage({ files: [media(generation)], total: 1, done: true });
    scan.resolve(generation);
  };

  test("publish only after commit, ignore late cancel, retain old state if commit rejects", async () => {
    const store = useProjectStore();
    await openReady(store);
    const refreshing = store.refreshDirectory();
    deliver(71);
    await expect.poll(() => store.isCommitting).toBe(true);
    const first = lastCall("commit_scan");
    expect(first.args).toEqual({ generation: 71 });
    expect(store.files.length).toBe(2);
    store.cancelRefresh();
    expect(store.isRefreshing).toBe(true);
    first.resolve(undefined);
    expect(await refreshing).toBe(true);
    expect(store.files[0].id).toBe("71");
    expect(store.isCommitting).toBe(false);

    const retry = store.refreshDirectory();
    deliver(72);
    await expect.poll(() => store.isCommitting).toBe(true);
    lastCall("commit_scan").reject(new Error("expired"));
    await expect(retry).rejects.toThrow("expired");
    expect(store.files[0].id).toBe("71");
    expect(store.isCommitting).toBe(false);
  });

  test("cancel before delivery completes never commits even a successful native scan", async () => {
    const store = useProjectStore();
    await openReady(store);
    const refreshing = store.refreshDirectory();
    deliver(82);
    store.cancelRefresh();
    expect(await refreshing).toBe(false);
    expect(calls.some((call) => call.command === "commit_scan")).toBe(false);
    expect(store.files.length).toBe(2);
  });
});

describe("edits across split and reassembled Live Photos", () => {
  const photo = { ...media(1), file_size: 100, revision: "100:123:ab" };
  const clip = { ...media(2), source_path: "/photos/1.mov", media_type: "vdo", file_size: 100, revision: "100:456:cd" };
  const pair = { ...photo, media_type: "lpo", live_type: "apple", video_path: clip.source_path,
    file_size: 200, revision: photo.revision + "+" + clip.revision };
  const other = { ...media(3), revision: "1024:777:ef" };
  type Store = ReturnType<typeof useProjectStore>;

  async function present(store: Store, files: object[], warnings: string[] = []) {
    const operation = store.phase === "idle" ? store.openDirectory("/photos") : store.refreshDirectory();
    const scan = lastCall("scan_directory");
    scan.args.onFiles.onmessage({ files, total: files.length, done: true, warnings });
    scan.resolve(undefined);
    expect(await operation).toBe(true);
    if (store.phase === "preloading") store.skipPreload();
  }

  test("migration freezes individual physical edits and unavailable partners", async () => {
    const store = useProjectStore();
    expect(() => store.snapshotWorkset()).toThrow("扫描完成");
    await present(store, [photo, clip, other]);
    store.toggleMark(0);
    store.removeFile(1);
    await present(store, [pair, other]);
    const snapshot = store.snapshotWorkset();
    expect(snapshot.members.slice(0, 2)).toEqual([
      { path: photo.source_path, group: photo.source_path, revision: photo.revision, status: "marked", pending: false },
      { path: clip.source_path, group: photo.source_path, revision: clip.revision, status: "removed", pending: false },
    ]);
    await present(store, [photo, other], ["missing"]);
    expect(store.snapshotWorkset().members.at(-1)).toMatchObject({
      path: clip.source_path, revision: clip.revision, status: "removed", pending: true,
    });
    store.undoLast();
    expect(snapshot.members[1].status).toBe("removed");
    expect(snapshot.members[2].status).toBe("normal");
  });

  for (const remaining of [photo, clip]) {
    test("locked partner cannot re-export removed member " + remaining.source_path, async () => {
      const store = useProjectStore();
      await present(store, [pair, other]);
      store.toggleMark(0);
      store.removeFile(0);
      await present(store, [remaining, other], ["partner unavailable"]);
      expect(store.pendingEdits).toBe(1);
      expect(store.stats.removed).toBe(1);
      expect(store.exportableFiles.map(f => f.sourcePath)).toEqual([other.source_path]);
      await present(store, [pair, other]);
      expect(store.pendingEdits).toBe(0);
      expect(store.exportableFiles.map(f => f.sourcePath)).toEqual([other.source_path]);
      store.undoLast();
      expect(store.markedFiles.map(f => f.sourcePath)).toEqual([photo.source_path]);
      store.undoLast();
      expect(store.stats.marked).toBe(0);
    });
  }

  test("an excluded MOV blocks the combined export and survives another split", async () => {
    const store = useProjectStore();
    await present(store, [photo, clip, other]);
    store.toggleMark(0);
    store.removeFile(1);
    await present(store, [pair, other]);
    expect(store.exportableFiles.map(f => f.sourcePath)).toEqual([other.source_path]);
    await present(store, [photo, clip, other]);
    expect(store.files.map(f => f.status)).toEqual(["marked", "removed", "normal"]);
    store.undoLast();
    expect(store.files.map(f => f.status)).toEqual(["marked", "normal", "normal"]);
    await present(store, [pair, other]);
    expect(store.markedFiles).toHaveLength(0);
    expect(store.partialMarks).toBe(1);
    store.toggleMark(0);
    expect(store.stats.marked).toBe(1);
    expect(store.partialMarks).toBe(0);
    store.undoLast();
    expect(store.partialMarks).toBe(1);
    await present(store, [photo, clip, other]);
    expect(store.files.map(f => f.status)).toEqual(["marked", "normal", "normal"]);
  });

  test("date parsing changes preserve edits, same-name replacements do not", async () => {
    const store = useProjectStore();
    await present(store, [photo, other]);
    store.toggleMark(0);
    store.removeFile(1);
    await present(store, [{ ...photo, capture_time: "2026-01-01" }, { ...other, capture_time: "unknown" }]);
    expect(store.files.map(f => f.status)).toEqual(["marked", "removed"]);
    await present(store, [{ ...photo, revision: "100:123:new" }, { ...other, revision: "1024:777:new" }]);
    expect(store.files.map(f => f.status)).toEqual(["normal", "normal"]);
    store.undoLast();
    expect(store.files.map(f => f.status)).toEqual(["normal", "normal"]);
  });

  test("a changed companion never inherits the old video mark or undo entry", async () => {
    const store = useProjectStore();
    await present(store, [pair, other]);
    store.toggleMark(0);
    const replacement = { ...clip, revision: "100:456:changed" };
    await present(store, [{ ...pair, revision: photo.revision + "+" + replacement.revision }, other]);
    expect(store.markedFiles).toHaveLength(0);
    expect(store.partialMarks).toBe(1);
    await present(store, [photo, replacement, other]);
    expect(store.files.map(f => f.status)).toEqual(["marked", "normal", "normal"]);
    store.undoLast();
    expect(store.files.map(f => f.status)).toEqual(["normal", "normal", "normal"]);
  });

  test("G06: rejected pair refresh retains selection, undo during regroup belongs to the original members", async () => {
    const store = useProjectStore();
    await present(store, [pair, other]);
    store.toggleMark(0);
    const locked = store.refreshDirectory();
    lastCall("scan_directory").reject("实况照片配对成员不可读，已保留上次清单");
    await expect(locked).rejects.toBe("实况照片配对成员不可读，已保留上次清单");
    expect(store.markedFiles.map(file => file.videoPath)).toEqual([clip.source_path]);
    expect(store.partialMarks).toBe(0);
    expect(calls.some(call => call.command === "commit_scan")).toBe(false);

    // The next scan can finish after the user's undo and in a different order.
    const regroup = store.refreshDirectory();
    store.undoLast();
    lastCall("scan_directory").resolve([other, clip, photo]);
    expect(await regroup).toBe(true);
    expect(store.markedFiles).toHaveLength(0);
    store.toggleMark(2);
    await present(store, [other, pair]);
    expect(store.markedFiles).toHaveLength(0);
    expect(store.partialMarks).toBe(1);
    store.toggleMark(1);
    expect(store.markedFiles.map(file => file.sourcePath)).toEqual([photo.source_path]);
    expect(store.markedFiles[0].videoPath).toBe(clip.source_path);
    store.undoLast();
    expect(store.markedFiles).toHaveLength(0);
    expect(store.partialMarks).toBe(1);
  });

  for (const [hidden, visible] of [[clip, photo], [photo, clip]]) {
    test("undo cannot cross a more recent removal of locked " + hidden.source_path, async () => {
      const store = useProjectStore();
      await present(store, [pair, other]);
      store.toggleMark(0);
      await present(store, [visible, hidden, other]);
      store.removeFile(1);
      await present(store, [visible, other], ["partner locked"]);
      expect(store.pendingEdits).toBe(1);
      store.undoLast();
      store.undoLast();
      expect(store.pendingEdits).toBe(1);
      expect(store.stats.marked).toBe(1);
      expect(store.toast).toContain("刷新后再撤销");
      await present(store, [pair, other]);
      expect(store.exportableFiles.map(f => f.sourcePath)).toEqual([other.source_path]);
      await present(store, [visible, hidden, other]);
      expect(store.files.map(f => f.status)).toEqual(["marked", "removed", "normal"]);
      store.undoLast();
      expect(store.files.map(f => f.status)).toEqual(["marked", "marked", "normal"]);
      store.undoLast();
      expect(store.files.map(f => f.status)).toEqual(["normal", "normal", "normal"]);
    });
  }

  test("independent undo is still available while another file is locked", async () => {
    const store = useProjectStore();
    await present(store, [photo, clip, other]);
    store.toggleMark(2);
    store.removeFile(1);
    await present(store, [photo, other], ["clip locked"]);
    store.undoLast();
    expect(store.stats.marked).toBe(0);
    expect(store.pendingEdits).toBe(1);
    await present(store, [pair, other]);
    expect(store.exportableFiles.map(f => f.sourcePath)).toEqual([other.source_path]);
    store.undoLast();
    expect(store.files.map(f => f.status)).toEqual(["normal", "normal"]);
  });

  test("undo while locked applies to the missing member on recovery", async () => {
    const store = useProjectStore();
    await present(store, [pair, other]);
    store.removeFile(0);
    await present(store, [clip, other], ["photo in use"]);
    store.undoLast();
    expect(store.stats.removed).toBe(0);
    expect(store.pendingEdits).toBe(0);
    await present(store, [pair, other]);
    expect(store.stats.removed).toBe(0);
    expect(store.stats.normal).toBe(2);
  });
});

describe("workset consistency", () => {
  test("warning refresh retains missing edits and undo without exporting absent files", async () => {
    const store = useProjectStore();
    const rows = [1, 2, 3, 4].map((n) => ({ ...media(n), revision: "original" }));
    const opened = store.openDirectory("/photos");
    lastCall("scan_directory").resolve(rows);
    await opened;
    store.skipPreload();
    store.toggleMark(0);
    store.removeFile(1);
    for (let i = 0; i < 2; i++) {
      const refresh = store.refreshDirectory();
      const scan = lastCall("scan_directory");
      scan.args.onFiles.onmessage({ files: rows.slice(2), total: 2, done: true, warnings: ["unreadable"] });
      scan.resolve(undefined);
      await refresh;
      expect(store.pendingEdits).toBe(2);
      expect(store.exportableFiles.map((f) => f.id)).toEqual(["3", "4"]);
      expect(store.scanWarnings).toEqual(["unreadable"]);
      store.undoLast(); // Deferred edits do not absorb an unrelated undo.
    }
    const recovered = store.refreshDirectory();
    lastCall("scan_directory").resolve(rows);
    await recovered;
    expect(store.pendingEdits).toBe(0);
    expect(store.scanWarnings).toHaveLength(0);
    expect(store.files.map((f) => f.status)).toEqual(["marked", "removed", "normal", "normal"]);
    expect(store.exportableFiles.map((f) => f.id)).toEqual(["1", "3", "4"]);
    store.undoLast();
    expect(store.stats.removed).toBe(0);
    store.undoLast();
    expect(store.stats.marked).toBe(0);
  });

  test("clean refresh forgets missing edits and changed revisions cannot inherit them", async () => {
    const store = useProjectStore();
    await openReady(store);
    store.toggleMark(0);
    store.removeFile(1);
    const partial = store.refreshDirectory();
    const scan = lastCall("scan_directory");
    scan.args.onFiles.onmessage({ files: [], total: 0, done: true, warnings: ["unavailable"] });
    scan.resolve(undefined);
    await partial;
    expect(store.pendingEdits).toBe(2);
    expect(store.canExport).toBe(false);
    const clean = store.refreshDirectory();
    lastCall("scan_directory").resolve([{ ...media(1), revision: "replacement" }]);
    await clean;
    expect(store.pendingEdits).toBe(0);
    expect(store.stats.marked).toBe(0);
    const later = store.refreshDirectory();
    lastCall("scan_directory").resolve([media(1), media(2)]);
    await later;
    expect(store.stats.removed).toBe(0);
  });
  test("last item leaving a filtered viewer cannot strand the keyboard", async () => {
    const store = useProjectStore();
    await openReady(store);
    store.toggleMark(0);
    store.toggleMark(1);
    store.setFilter("marked");
    store.openViewer(1);
    store.toggleMark(1);
    expect(store.focusedFile?.id).toBe("1");
    store.toggleMark(0);
    expect(store.viewerOpen).toBe(false);
    expect(store.canExport).toBe(false);
    store.undoLast();
    expect(store.focusedFile?.id).toBe("1");
    expect(store.canExport).toBe(true);
    store.removeFile(0);
    store.setFilter("removed");
    store.openViewer(0);
    store.removeFile(0);
    store.restoreFile(0);
    expect(store.viewerOpen).toBe(false);
    expect(store.files[0].status).toBe("marked");
    store.undoLast();
    store.undoLast();
    expect(store.files[0].status).toBe("marked");
  });

  test("refresh keeps changes and focus by identity, discards stale revisions and undo records", async () => {
    const store = useProjectStore();
    await openReady(store);
    store.setFocus(1);
    const refreshing = store.refreshDirectory();
    store.openExport();
    expect(store.exportOpen).toBe(false);
    store.toggleMark(1);
    store.toggleMark(0);
    lastCall("scan_directory").resolve([media(2), { ...media(1), revision: "replaced" }]);
    await refreshing;
    expect(store.focusedFile?.id).toBe("2");
    expect(store.files.map((f) => f.status)).toEqual(["marked", "normal"]);
    store.undoLast();
    expect(store.files.map((f) => f.status)).toEqual(["normal", "normal"]);
    store.undoLast();
    expect(store.files.map((f) => f.status)).toEqual(["normal", "normal"]);
    expect(store.focusedFile?.id).toBe("2");
  });

  test("late viewer opened during refresh closes if the media disappears", async () => {
    const store = useProjectStore();
    await openReady(store);
    const refreshing = store.refreshDirectory();
    store.openViewer(0);
    lastCall("scan_directory").resolve([]);
    await refreshing;
    expect(store.modalOpen).toBe(false);
  });

  test("missing final batch cannot hang a cancelled command or replace a workset", async () => {
    const store = useProjectStore();
    await openReady(store);
    const refreshing = store.refreshDirectory();
    lastCall("scan_directory").resolve(undefined);
    store.cancelRefresh();
    expect(await refreshing).toBe(false);
    const partial = store.refreshDirectory();
    const scan = lastCall("scan_directory");
    scan.args.onFiles.onmessage({ files: [media(3)], total: 3, done: true });
    scan.resolve(undefined);
    await expect(partial).rejects.toThrow("不完整");
    expect(store.files.map(f => f.id)).toEqual(["1", "2"]);
  });

  test("warnings and video playback go through the correct native protocols", async () => {
    const store = useProjectStore();
    const open = store.openDirectory("/photos");
    const scan = lastCall("scan_directory");
    scan.args.onFiles.onmessage({ files: [
      { ...media(1), live_type: "android", media_type: "lpo", video_path: "/photos/1.jpg" },
      { ...media(2), live_type: "apple", media_type: "lpo", video_path: "/photos/2.mov" },
      { ...media(3), media_type: "vdo", source_path: "/photos/3.mp4" },
    ], total: 3, done: true, warnings: ["不可读文件"] });
    scan.resolve(undefined);
    await open;
    expect(store.scanWarnings).toEqual(["不可读文件"]);
    expect(store.files.map(f => f.videoUrl)).toEqual([
      "mtidy-mphoto:///photos/1.jpg", "mtidy-video:///photos/2.mov", "mtidy-video:///photos/3.mp4",
    ]);
    store.reset();
    expect(store.scanWarnings).toEqual([]);
  });
});

describe("phone import workspace", () => {
  test("imported directory enters the existing scan/preload pipeline", async () => {
    const store = useProjectStore();
    store.openImport();
    expect(store.importOpen).toBe(true);
    const opened = store.openImportedDirectory("/cache/phone-session");
    expect(store.importOpen).toBe(false);
    expect(store.importTempDir).toBe("/cache/phone-session");
    expect(lastCall("scan_directory").args.path).toBe("/cache/phone-session");
    lastCall("scan_directory").resolve([media(1, "/cache/phone-session")]);
    expect(await opened).toBe(true);
    expect(store.phase).toBe("preloading");
    expect(store.files[0].sourcePath).toBe("/cache/phone-session/1.jpg");
    store.reset();
    expect(store.importTempDir).toBeNull();
    expect(calls.some(call => call.command === "pd_cleanup")).toBe(false);
  });

  test("failed imported scan exposes the scan error and preserves the cache location", async () => {
    const store = useProjectStore();
    const opened = store.openImportedDirectory("/cache/phone-session");
    lastCall("scan_directory").reject("read failed");
    await expect(opened).rejects.toBe("read failed");
    expect(store.importOpen).toBe(false);
    expect(store.importTempDir).toBe("/cache/phone-session");
    expect(store.scanError).toBe("read failed");
  });

  test("cancelled import scan never reopens the dialog or overwrites a new directory", async () => {
    const store = useProjectStore();
    const opened = store.openImportedDirectory("/cache/phone-session");
    const oldScan = lastCall("scan_directory");
    store.reset();
    const newer = store.openDirectory("/new");
    oldScan.reject("cancelled");
    expect(await opened).toBe(false);
    expect(store.importOpen).toBe(false);
    expect(store.sourceDir).toBe("/new");
    expect(store.importTempDir).toBeNull();
    lastCall("scan_directory").resolve([]);
    expect(await newer).toBe(true);
  });

  test("rejects empty paths and does not interrupt an existing scan", async () => {
    const store = useProjectStore();
    await expect(store.openImportedDirectory(" ")).rejects.toThrow("有效");
    expect(calls).toHaveLength(0);
    const opened = store.openDirectory("/photos");
    store.openImport();
    expect(store.importOpen).toBe(false);
    await expect(store.openImportedDirectory("/cache/session")).rejects.toThrow("扫描");
    expect(store.sourceDir).toBe("/photos");
    lastCall("scan_directory").resolve([]);
    await opened;
  });
});
