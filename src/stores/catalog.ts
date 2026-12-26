import { computed, ref, shallowRef } from "vue";
import { defineStore } from "pinia";
import {
  cancelCatalog, catalogCall, filters, keyOf, sameVersion,
  type Action, type Asset, type AssetKey, type Change, type Filter, type Page,
  type Progress, type Query, type Receipt, type Session, type Upgrade, type Stats, type View, type Workset,
} from "../lib/catalog";

export const PAGE_SIZE = 48;
const initialView = (): View => ({ filter: "all", sort: "newest", offset: 0, focus_id: null });
type Panel = "browse" | "intake" | "export" | "backup" | "merge" | "lightbox" | "analysis" | "review" | "trials" | "personal" | "publish" | "protection" | "inbox";
type Write = { operation_id: string; changes: Change[] } | { operation_id: string; original_id: string };
interface Checked extends AssetKey { name: string; members: Asset["members"]; state: string }

export const useCatalogStore = defineStore("catalog", () => {
  const active = ref(false);
  const session = shallowRef<Session | null>(null);
  const workset = shallowRef<Workset | null>(null);
  const worksetBatches = ref(new Set<string>());
  const panel = ref<Panel>("browse");
  const task = ref("");
  const progress = ref<number | null>(null);
  const cancellable = ref<string | null>(null);
  const stopping = ref(false);
  const error = ref("");
  const notice = ref("");
  const stats = shallowRef<Stats | null>(null);
  const page = shallowRef<Page | null>(null);
  const view = ref<View>(initialView());
  const focused = computed(() => page.value?.items.find(a => a.asset_id === view.value.focus_id));
  const blindDraft = ref<{ event: number; members: Checked[] }[]>([]);
  const checked = ref(new Map<string, Checked>());
  const current = computed(() => checked.value.size ? [...checked.value.values()] :
    focused.value ? [keyOf(focused.value)] : []);
  const history = ref<string[]>([]);
  const pending = shallowRef<Write[]>([]);
  const processing = ref(false);
  const saving = computed(() => pending.value.length > 0);
  const loading = ref(false);
  const busy = computed(() => !!task.value || saving.value || processing.value || loading.value);
  const conflicts = ref<string[]>([]);
  let pageRequest = 0;
  let statsRequest = 0;
  let focusTimer: ReturnType<typeof setTimeout> | undefined;
  let lastSave = Promise.resolve();

  function enter(snapshot: Workset | null = null) {
    if (active.value) return;
    active.value = true;
    workset.value = snapshot;
    error.value = "";
    notice.value = "";
    panel.value = "browse";
  }
  function call<T>(action: string, args: Record<string, unknown> = {}) {
    const id = session.value?.session;
    if (!id) throw new Error("请重新打开图库");
    return catalogCall<T>(action, args, id);
  }
  function reportProgress(event: Progress) {
    if (cancellable.value && event.session === session.value?.session && event.operation_id === cancellable.value) {
      progress.value = event.current;
    }
  }
  async function stop() {
    const id = cancellable.value;
    if (!session.value || stopping.value || !id) return;
    stopping.value = true;
    try { await cancelCatalog(session.value.session, id); }
    catch (reason) {
      if (id === cancellable.value) {
        error.value = String(reason);
        stopping.value = false;
      }
    }
  }
  async function intake<T>(action: "inventory" | "import" | "analyze" | "trial_report" | "receive_batch" | "portable_receive" | "portable_browse", args: Record<string, unknown>) {
    if (cancellable.value || !task.value) throw new Error("正在处理其他任务");
    cancellable.value = crypto.randomUUID();
    try { return await call<T>(action, { ...args, operation_id: cancellable.value }); }
    finally {
      cancellable.value = null;
      progress.value = null;
      stopping.value = false;
    }
  }

  // Directory grants, imports, snapshots and confirmed plans are exclusive.
  // Navigation remains available while browsing, guarded separately below.
  async function run(label: string, operation: () => Promise<void>) {
    if (busy.value) return;
    task.value = label;
    error.value = "";
    notice.value = "";
    progress.value = null;
    stopping.value = false;
    try { await operation(); }
    catch (reason) { error.value = String(reason); }
    finally { task.value = ""; progress.value = null; stopping.value = false; }
  }
  async function refreshStats() {
    const id = session.value?.session;
    const ticket = ++statsRequest;
    const next = await call<Stats>("stats");
    if (ticket === statsRequest && session.value?.session === id) stats.value = next;
  }
  function saveView() {
    clearTimeout(focusTimer);
    const id = session.value?.session;
    const snapshot = { ...view.value, undo_id: history.value[history.value.length - 1] ?? null };
    if (!id || !page.value) return lastSave;
    lastSave = lastSave.then(async () => {
      if (id !== session.value?.session) return;
      try { await call("focus", { view: snapshot }); }
      catch (reason) {
        if (id === session.value?.session) notice.value = "浏览位置未保存，决定不受影响。" + String(reason);
      }
    });
    return lastSave;
  }
  function focus(asset_id: string) {
    if (!page.value?.items.some(a => a.asset_id === asset_id)) return;
    view.value.focus_id = asset_id;
    clearTimeout(focusTimer);
    focusTimer = setTimeout(saveView, 200);
  }
  function query(): Query {
    return { ...view.value, limit: PAGE_SIZE, seq: page.value?.seq };
  }
  async function load(next: View = view.value, sameSequence = false): Promise<void> {
    const request = ++pageRequest;
    const id = session.value?.session;
    const args: Query = { ...next, limit: PAGE_SIZE };
    if (sameSequence) args.seq = page.value?.seq;
    const valid = () => request === pageRequest && session.value?.session === id;
    loading.value = true;
    error.value = "";
    try {
      let result: Page;
      try { result = await call<Page>("page", { query: args }); }
      catch (reason) {
        if (!valid() || args.seq === undefined || !String(reason).includes("视图已变化")) throw reason;
        result = await call<Page>("page", { query: { ...args, seq: undefined, focus_id: view.value.focus_id } });
        notice.value = "图库已有更新，已按上次焦点重新定位。";
      }
      if (!valid()) return;
      // The database computes the insertion point of a removed focus against
      // the old ordering key, including changes to any earlier pages.
      const focus_id = result.focus_id ?? result.items[0]?.asset_id ?? null;
      view.value = { filter: next.filter, sort: next.sort, offset: result.offset, focus_id };
      page.value = result;
      if (!focus_id && panel.value === "lightbox") panel.value = "browse";
      clearTimeout(focusTimer);
      focusTimer = setTimeout(saveView, 200);
    } catch (reason) {
      if (valid()) {
        page.value = null;
        if (panel.value === "lightbox") panel.value = "browse";
        error.value = "读取图库失败。" + String(reason);
      }
    } finally {
      if (valid()) loading.value = false;
    }
  }
  async function connect(action: "open" | "restore", args: Record<string, unknown>) {
    let upgrade: Upgrade | undefined;
    await run(action === "open" ? "打开图库" : "恢复并核验原件", async () => {
      const response = await catalogCall<Session | { upgrade: Upgrade }>(action, args);
      if ("upgrade" in response) {
        upgrade = response.upgrade;
        return;
      }
      session.value = response;
      let saved: View | null = null;
      try { saved = await call<View | null>("view"); }
      catch { notice.value = "无法读取上次位置，已从首页打开。"; }
      if (saved && Object.prototype.hasOwnProperty.call(filters, saved.filter)) {
        view.value = { filter: saved.filter, sort: saved.sort, offset: saved.offset, focus_id: saved.focus_id };
        if (saved.undo_id) history.value.push(saved.undo_id);
      }
      await load();
      await refreshStats();
    });
    if (session.value && workset.value && !error.value) panel.value = "intake";
    return upgrade;
  }
  async function leave() {
    if (busy.value) {
      notice.value = "请等待当前操作结束，或先处理尚未保存的决定。";
      return;
    }
    await run("关闭图库", async () => {
      await saveView();
      if (session.value) await call("close");
      ++pageRequest;
      session.value = null;
      page.value = null;
      stats.value = null;
      view.value = initialView();
      blindDraft.value = [];
      checked.value.clear();
      conflicts.value = [];
      history.value = [];
      workset.value = null;
      worksetBatches.value.clear();
      panel.value = "browse";
      active.value = false;
    });
  }
  async function navigate(filter: Filter, offset = 0, sort = view.value.sort) {
    if (busy.value) return;
    await load({ filter, offset: Math.max(0, offset), sort, focus_id: null },
      filter === view.value.filter && sort === view.value.sort);
  }
  function check(asset: Asset) {
    const selection = checked.value;
    if (selection.has(asset.asset_id)) selection.delete(asset.asset_id);
    else selection.set(asset.asset_id, { ...keyOf(asset), members: asset.members, state: asset.state, name: asset.members[0]?.name || asset.asset_id });
  }
  function reconcile(reply: Receipt, original?: string) {
    const failures: string[] = [];
    let applied = 0;
    for (const result of reply.results) {
      const previous = checked.value.get(result.asset_id);
      if (!result.applied) {
        const label = previous?.name || page.value?.items.find(a => a.asset_id === result.asset_id)?.members[0]?.name;
        failures.push((label || result.asset_id) + " · " + (result.reason || "版本已变化"));
      } else {
        applied++;
        if (previous) checked.value.set(result.asset_id, { ...previous, ...keyOf(result) });
      }
    }
    if (original) history.value = history.value.filter(id => id !== original);
    else if (applied) history.value.push(reply.operation_id);
    conflicts.value.push(...failures);
    notice.value = (original ? "已撤销 " : "已保存 ") + applied + " 项";
  }
  // The visible page is immutable and may still carry old revisions while
  // the next read is in flight. Only advance versions from our own receipts.
  const committedVersions = new Map<string, AssetKey>();
  async function drain() {
    if (processing.value || !saving.value) return;
    processing.value = true;
    error.value = "";
    try {
      while (pending.value.length) {
        const operation = pending.value[0];
        const undo = "original_id" in operation;
        const reply = await call<Receipt>(undo ? "undo" : "decide", operation);
        if (reply.operation_id !== operation.operation_id) throw new Error("操作回执不匹配，请重试");
        reconcile(reply, undo ? operation.original_id : undefined);
        // New key presses may have arrived while awaiting this reply. Only
        // advance revisions proven by our own successful, same-version writes.
        const rest = pending.value.slice(1);
        if (undo) {
          for (const row of reply.results) {
            if (row.applied) committedVersions.set(row.asset_id, keyOf(row));
          }
        } else {
          const prior = new Map(operation.changes.map(c => [c.asset_id, c]));
          const committed = new Map(reply.results.filter(r => r.applied).map(r => [r.asset_id, r]));
          for (const [assetId, change] of prior) {
            const result = committed.get(assetId);
            if (result && change.asset_rev === result.asset_rev) committedVersions.set(assetId, keyOf(result));
          }
          for (const queued of rest) {
            if (!("changes" in queued)) continue;
            for (const change of queued.changes) {
              const old = prior.get(change.asset_id), updated = committed.get(change.asset_id);
              if (old && updated && sameVersion(change, old) && updated.asset_rev === old.asset_rev) {
                change.decision_rev = updated.decision_rev;
              }
            }
          }
        }
        pending.value = rest;
        if (!rest.length) {
          await load();
          committedVersions.clear();
        }
      }
    } catch (reason) {
      error.value = "尚有决定未保存。" + String(reason);
    } finally {
      processing.value = false;
    }
    if (!pending.value.length) {
      const id = session.value?.session;
      await saveView();
      if (id !== session.value?.session || busy.value) return;
      try { await refreshStats(); }
      catch { if (id === session.value?.session) notice.value = "统计暂时不可用，请刷新图库。"; }
    }
  }
  function accepts(action: Action) {
    return view.value.filter !== "reject" || ["favorite", "rate", "restore"].includes(action);
  }
  function decide(action: Action, rating?: number) {
    if (!accepts(action)) return;
    if (task.value || !current.value.length || ((loading.value || saving.value) && !processing.value)) return;
    if (pending.value.some(operation => "original_id" in operation)) return;
    if (!saving.value) conflicts.value = [];
    const changes = current.value.map(item => {
      const local = committedVersions.get(item.asset_id);
      const version = local?.asset_rev === item.asset_rev ? local : item;
      return { ...keyOf(version), action, rating };
    });
    pending.value = [...pending.value, { operation_id: crypto.randomUUID(), changes }];
    void drain();
  }
  async function discardPending() {
    if (!saving.value || processing.value) return;
    pending.value = [];
    committedVersions.clear();
    checked.value.clear();
    await load();
    notice.value = "已停止重试，请核对数据库中实际保存的决定。";
  }
  function undo() {
    const original_id = history.value[history.value.length - 1];
    if (busy.value || !original_id) return;
    conflicts.value = [];
    pending.value = [{ operation_id: crypto.randomUUID(), original_id }];
    void drain();
  }
  return {
    active, session, workset, worksetBatches, panel, task, notice, error, progress, stopping, stats, busy, loading,
    page, view, focused, current, conflicts, history, pending, saving, processing, checked, blindDraft,
    enter, call, reportProgress, cancellable, stop, intake, run, refreshStats, saveView, focus, query, load, connect, leave,
    navigate, check, reconcile, drain, accepts, decide, undo, discardPending,
  };
});
