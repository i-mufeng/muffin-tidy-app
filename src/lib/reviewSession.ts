import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { catalogCall, keyOf } from "./catalog";
import { previewMatches } from "./review";
import type { ConfigAction, PreviewInput, ReviewCharge, ReviewGroup, ReviewJob,
  ReviewPilot, ReviewPlan, ReviewSource, ReviewStatus } from "./review";
import { useCatalogStore } from "../stores/catalog";

// Only this mounted page can advance a plan that it has just confirmed.
// State replies are projections, never proof that an operation may be sent.
export function useReviewSession(source: ReviewSource) {
  const lib = useCatalogStore();
  const session = lib.session!.session;
  const status = shallowRef<ReviewStatus>();
  const plan = shallowRef<ReviewPlan>();
  const pilot = ref<ReviewPilot>();
  const error = ref("");
  const task = ref("");
  const sending = ref("");
  const stopping = ref(new Set<string>());
  const busy = computed(() => !!task.value || lib.busy || !!stopping.value.size);
  const active = shallowRef<{ id: string; expires: number; requests: Set<string> }>();
  const ended = new Set<string>();
  const submitted = new Set<string>();
  let timer = 0, ticket = 0, disposed = false;
  function valid() {
    return !disposed && lib.session?.session === session;
  }
  function call<T>(name: string, fields: Record<string, unknown> = {}) {
    return catalogCall<T>(name, { ...fields, operation_id: crypto.randomUUID() }, session);
  }
  function end(id: string) {
    if (ended.has(id)) return;
    ended.add(id);
    void call("review_end", { plan_id: id }).catch(() => {
      if (valid()) error.value = "未能确认任务已结束，请重新进入复评核对。";
    });
  }
  function resetPage() {
    const id = plan.value?.plan_id ?? active.value?.id;
    ++ticket;
    if (id) end(id);
    else if (task.value === "review_preview") void call("review_reset").catch(() => {});
    task.value = "";
    sending.value = "";
    active.value = undefined;
    plan.value = undefined;
    pilot.value = undefined;
  }
  function dispose() {
    if (disposed) return;
    disposed = true;
    resetPage();
    status.value = undefined;
    window.clearInterval(timer);
  }
  onBeforeUnmount(() => {
    window.removeEventListener("pagehide", dispose);
    dispose();
  });
  watch(() => lib.session?.session, id => { if (id !== session) dispose(); }, { flush: "sync" });

  function project(next: ReviewStatus) {
    status.value = next;
    const own = active.value;
    if (own) {
      const pending = next.jobs.filter(j => own.id === j.plan_id && own.requests.has(j.request_id)
        && ["reserved", "sending"].includes(j.state));
      if (!pending.length) active.value = undefined;
      else {
        const expires = Math.min(own.expires, ...pending.map(j => j.expires_at ?? own.expires));
        active.value = { ...own, expires };
      }
    }
    void lib.refreshStats().catch(() => {});
  }
  // Send failures may be ambiguous. Drop this page's authority, then fetch
  // state without invoking a second advance or confirm.
  async function run(action: string, fn: (current: () => boolean) => Promise<void>) {
    if (busy.value || !valid()) return;
    const token = ++ticket;
    const current = () => valid() && token === ticket;
    task.value = action;
    error.value = "";
    try {
      await fn(current);
    } catch (reason) {
      if (!current()) return;
      error.value = reason instanceof Error ? reason.message : String(reason);
      // A credential or cache change can commit before its acknowledgement
      // fails. Require a fresh projection before showing labels or authorizing.
      if (!active.value && (action === "review_configure" || action === "review_exclude")) {
        status.value = undefined;
      }
      if (action === "review_confirm" || action === "review_advance") {
        resetPage();
        await refreshAfterStop();
      }
    } finally {
      if (current()) {
        task.value = "";
        sending.value = "";
      }
    }
  }
  function update(action: string, fields: Record<string, unknown> = {}) {
    return run(action, async current => {
      const next = await call<ReviewStatus>(action, fields);
      if (current()) project(next);
    });
  }
  function reload() { return update("review_status"); }
  async function refreshAfterStop() {
    const message = error.value;
    const nextTicket = ticket + 1;
    await reload();
    if (valid() && ticket === nextTicket && !error.value) error.value = message;
  }
  function reset() { return update("review_reset"); }
  function configure(updateKind: ConfigAction, args: Record<string, number> = {}) {
    return update("review_configure", { update: updateKind, ...args });
  }
  function exclude(exclude: boolean) {
    return update("review_exclude", { selected: source.selected.map(keyOf), exclude });
  }
  function reconcile(charge: ReviewCharge, amount: number) {
    return update("review_reconcile", { attempt_id: charge.attempt_id, version: charge.version,
      amount_micro: amount, reason: amount ? "billed" : "not_billed" });
  }
  function verify(amount: number) {
    return update("review_verify_pilot", { amount_micro: amount });
  }
  function preview(groups: ReviewGroup[], test?: ReviewPilot) {
    if (plan.value || active.value || !status.value) return;
    const args: PreviewInput = { query: source.query, profile: source.profile,
      seq: test ? status.value.seq : source.seq, pilot: test,
      groups: groups.map(g => ({ ...g, selected: g.selected.map(keyOf),
        frames: g.selected.flatMap(a => g.frames.filter(f => f.asset_id === a.asset_id)
          .map(({ asset_id, slot }) => ({ asset_id, slot })).sort((a, b) => a.slot - b.slot)) })) };
    return run("review_preview", async current => {
      const draft = await call<ReviewPlan>("review_preview", { ...args });
      if (!current()) return end(draft.plan_id);
      if (!previewMatches(args, draft)) {
        end(draft.plan_id);
        throw new Error("预演与勾选的封面、附帧或费用不一致，已撤销。请重新核对。");
      }
      plan.value = draft;
      pilot.value = test;
    });
  }
  function confirm() {
    const frozen = plan.value;
    if (!frozen || frozen.expires_at * 1000 <= Date.now()) return;
    return run("review_confirm", async current => {
      const next = await call<ReviewStatus>("review_confirm", { plan_id: frozen.plan_id, digest: frozen.digest });
      if (!current()) return;
      plan.value = undefined;
      pilot.value = undefined;
      active.value = {
        id: frozen.plan_id, expires: Math.floor(Date.now() / 1000) + 600,
        requests: new Set(frozen.groups.filter(g => g.mode === "send").map(g => g.request_id)),
      };
      project(next);
    });
  }
  // Cancelling B while A is in flight invalidates A's stale projection.
  // If the cancellation read preceded A's settlement, resync this same
  // plan once the foreground operation finishes. Never replay the request.
  const needsSync = ref("");
  watch([busy, needsSync], ([blocked, id]) => {
    if (blocked || !id) return;
    needsSync.value = "";
    if (valid() && active.value?.id === id) void refreshAfterStop();
  });
  function advance(job: ReviewJob) {
    const own = active.value;
    if (!own || own.id !== job.plan_id || own.expires * 1000 <= Date.now()
      || submitted.has(job.request_id) || !own.requests.has(job.request_id) || job.state !== "reserved" || !status.value?.jobs.includes(job)) return;
    return run("review_advance", async current => {
      submitted.add(job.request_id);
      sending.value = job.request_id;
      try {
        const next = await call<ReviewStatus>("review_advance", {
          plan_id: job.plan_id, request_id: job.request_id, version: job.version,
        });
        if (current()) project(next);
      } finally {
        if (!current() && valid() && active.value?.id === own.id) needsSync.value = own.id;
      }
    });
  }
  // Cancellation does not wait for the per-page busy flag or a network call.
  // Ignore replies predating a cancellation and reconcile via read-only status.
  async function cancel(requestId?: string) {
    const own = active.value;
    const key = requestId ?? "*";
    if (!valid() || !own || stopping.value.has(key) || stopping.value.has("*")) return;
    stopping.value.add(key);
    ++ticket;
    if (requestId) own.requests.delete(requestId);
    else own.requests.clear();
    try {
      await call("review_cancel", { plan_id: own.id, request_id: requestId });
    } catch {
      if (valid()) {
        end(own.id);
        own.requests.clear();
        error.value = "撤销结果待核实，请刷新记录。";
      }
    } finally {
      stopping.value.delete(key);
      if (valid() && active.value === own && !stopping.value.size) {
        if (!own.requests.size) active.value = undefined;
        sending.value = "";
        task.value = "";
        await refreshAfterStop();
      }
    }
  }
  onMounted(() => {
    window.addEventListener("pagehide", dispose);
    timer = window.setInterval(() => {
      const until = plan.value?.expires_at ?? active.value?.expires;
      if (until !== undefined && Date.now() >= until * 1000) {
        resetPage();
        error.value = "授权已过期，请重新预演。";
      }
    }, 1000);
    void reset();
  });

  return {
    status, plan, pilot, active, task, busy, error, sending, stopping, preview, confirm, advance, cancel,
    reload, reset, configure, reconcile, verify, exclude, dispose,
    abandon() {
      const needReload = task.value === "review_confirm";
      resetPage();
      if (needReload) void reload();
    },
  };
}
