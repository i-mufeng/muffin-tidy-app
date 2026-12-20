import { computed, ref, shallowRef, type ShallowRef } from "vue";
import type { FileStatus, ProjectFile } from "./project";

interface Edit {
  path: string;
  version: string;
  file?: ProjectFile;
  status: FileStatus;
  beforeRemoval?: "normal" | "marked";
}

type Snapshot = Pick<Edit, "status" | "beforeRemoval"> & { edit: Edit };

function hasCompanion(file: ProjectFile): boolean {
  return !!file.videoPath && file.videoPath !== file.sourcePath;
}

// A paired revision is composed by scanner.rs from the two source revisions.
// Android Motion Photos have one physical member. Never identify a replacement
// solely by name or a derived field such as its capture date.
function version(file: ProjectFile, clip = false): string {
  if (file.revision) {
    const split = file.revision.indexOf("+");
    if (!hasCompanion(file)) return file.revision;
    if (split > 0) return clip ? file.revision.slice(split + 1) : file.revision.slice(0, split);
  }
  // Conservative compatibility with scans predating the revision field.
  return JSON.stringify([file.revision, file.sourcePath, file.videoPath, file.captureTime,
    file.fileSize, file.mediaType, file.liveType]);
}

export function sameItem(a: ProjectFile, b: ProjectFile) {
  return a.sourcePath === b.sourcePath && a.videoPath === b.videoPath &&
    version(a) === version(b) && (!hasCompanion(a) || version(a, true) === version(b, true));
}

// Each array holds the same shallow-reactive rows, in scan order. Update only
// the affected subsets; a mark no longer invalidates the entire unfiltered grid.
function changeSubset(subset: ShallowRef<ProjectFile[]>, file: ProjectFile, add: boolean) {
  const rows = subset.value.slice();
  let left = 0, right = rows.length;
  while (left < right) {
    const mid = (left + right) >>> 1;
    if (rows[mid].order < file.order) left = mid + 1;
    else right = mid;
  }
  if (add) rows.splice(left, 0, file);
  else rows.splice(left, 1);
  subset.value = rows;
}

export function createWorkset() {
  const files = shallowRef<ProjectFile[]>([]);
  const exportableFiles = shallowRef<ProjectFile[]>([]);
  const removedFiles = shallowRef<ProjectFile[]>([]);
  const markedFiles = shallowRef<ProjectFile[]>([]);
  const stats = computed(() => ({
    total: files.value.length,
    marked: markedFiles.value.length,
    removed: removedFiles.value.length,
    normal: exportableFiles.value.length - markedFiles.value.length,
  }));

  // Edits belong to physical originals, independent of how this scan groups them.
  // The history references those same entries, including temporarily unreadable ones.
  const edits = new Map<string, Edit>();
  let history: Snapshot[][] = [];
  const pendingEdits = ref(0);
  const partialMarks = ref(0);

  function member(file: ProjectFile, clip: boolean) {
    const path = clip ? file.videoPath! : file.sourcePath;
    let edit = edits.get(path);
    if (!edit) {
      edit = { path, version: version(file, clip), file, status: "normal" };
      edits.set(path, edit);
    }
    return edit;
  }

  function bind(file: ProjectFile, clip: boolean) {
    const path = clip ? file.videoPath! : file.sourcePath;
    const edit = edits.get(path);
    if (!edit) return;
    if (edit.version !== version(file, clip)) edits.delete(path);
    else edit.file = file;
  }

  function projectStatus(file: ProjectFile) {
    const main = edits.get(file.sourcePath)?.status ?? "normal";
    const clip = hasCompanion(file) ? edits.get(file.videoPath!)?.status ?? "normal" : main;
    // Never include an excluded component, or silently mark an unrelated new partner.
    file.status = main === "removed" || clip === "removed" ? "removed" :
      main === "marked" && clip === "marked" ? "marked" : "normal";
    file.partiallyMarked = file.status === "normal" && main !== clip;
  }

  function publish(rows: ProjectFile[], incomplete = false) {
    const kept: ProjectFile[] = [], marked: ProjectFile[] = [], removed: ProjectFile[] = [];
    for (const edit of edits.values()) edit.file = undefined;
    let partial = 0, pending = 0;
    if (edits.size) {
      for (const file of rows) {
        bind(file, false);
        if (hasCompanion(file)) bind(file, true);
        projectStatus(file);
        if (file.partiallyMarked) partial++;
        if (file.status === "marked") marked.push(file);
        (file.status === "removed" ? removed : kept).push(file);
      }
      for (const [path, edit] of edits) {
        if (edit.file) continue;
        if (!incomplete) edits.delete(path);
        else if (edit.status !== "normal") pending++;
      }
      history = history.map(action => action.filter(({ edit }) => edits.get(edit.path) === edit))
        .filter(action => action.length > 0);
    }
    files.value = rows;
    exportableFiles.value = removed.length ? kept : rows;
    markedFiles.value = marked;
    removedFiles.value = removed;
    pendingEdits.value = pending;
    partialMarks.value = partial;
  }

  function clear() {
    edits.clear();
    history = [];
    publish([]);
  }

  // Capture physical decisions, not the projected status of a card. One
  // removed movie can hide an otherwise untouched still in the grid.
  function snapshotMembers() {
    const rows: Array<{
      path: string; revision: string; group: string; status: FileStatus; pending: boolean;
    }> = [];
    for (const file of files.value) {
      for (const clip of hasCompanion(file) ? [false, true] : [false]) {
        const path = clip ? file.videoPath! : file.sourcePath;
        rows.push({
          path, group: file.sourcePath, revision: file.revision ? version(file, clip) : "",
          status: edits.get(path)?.status ?? "normal", pending: false,
        });
      }
    }
    for (const edit of edits.values()) {
      if (!edit.file && edit.status !== "normal") {
        rows.push({ path: edit.path, revision: edit.version, group: edit.path, status: edit.status, pending: true });
      }
    }
    return rows;
  }

  function update(file: ProjectFile) {
    const previous = file.status;
    const partial = file.partiallyMarked;
    projectStatus(file);
    if (partial !== file.partiallyMarked) partialMarks.value += file.partiallyMarked ? 1 : -1;
    if (previous === file.status) return;
    if (previous === "removed" || file.status === "removed") {
      changeSubset(removedFiles, file, file.status === "removed");
      changeSubset(exportableFiles, file, file.status !== "removed");
    }
    if (previous === "marked" || file.status === "marked") {
      changeSubset(markedFiles, file, file.status === "marked");
    }
  }

  function change(file: ProjectFile, status: FileStatus | "restore") {
    const members = [member(file, false)];
    if (hasCompanion(file)) members.push(member(file, true));
    const action: Snapshot[] = [];
    for (const edit of members) {
      if (status === "restore" && edit.status !== "removed") continue;
      if (edit.status === status) continue;
      action.push({ edit, status: edit.status, beforeRemoval: edit.beforeRemoval });
      const next = status === "restore" ? edit.beforeRemoval ?? "normal" : status;
      edit.beforeRemoval = next === "removed" && edit.status !== "removed" ? edit.status : undefined;
      edit.status = next;
    }
    if (!action.length) return;
    history.push(action);
    update(file);
  }

  function undo() {
    if (!history.length) return;
    // Skip edits on unavailable files only when the visible action is independent.
    // An earlier pair snapshot must never overwrite a newer edit on its locked member.
    const deferred = new Set<Edit>();
    let index = history.length - 1;
    while (index >= 0 && !history[index].some(({ edit }) => edit.file)) {
      for (const { edit } of history[index]) deferred.add(edit);
      index--;
    }
    if (index < 0 || history[index].some(({ edit }) => deferred.has(edit))) {
      return "unavailable";
    }
    const [action] = history.splice(index, 1);
    const affected = new Set<ProjectFile>();
    for (const { edit, status, beforeRemoval } of action) {
      if (edit.file) affected.add(edit.file);
      else pendingEdits.value += Number(status !== "normal") - Number(edit.status !== "normal");
      edit.status = status;
      edit.beforeRemoval = beforeRemoval;
    }
    const first = affected.values().next().value!;
    const previous = first.status;
    for (const file of affected) update(file);
    return { file: first, previous };
  }

  return { files, exportableFiles, markedFiles, removedFiles, stats, pendingEdits, partialMarks,
    clear, publish, change, undo, snapshotMembers };
}
