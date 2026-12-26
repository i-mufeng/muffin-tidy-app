import { onUnmounted, ref, shallowRef } from "vue";
import { cancelCatalog, onProgress } from "./catalog";
import { useCatalogStore } from "../stores/catalog";

// Inference must not acquire the catalog's exclusive UI task for the whole job.
// Each mounted consumer owns one cancel token and drops late IPC replies.
export function useVisionJob<T>() {
  const lib = useCatalogStore();
  const result = shallowRef<T>();
  const error = ref("");
  const running = ref(false);
  const completed = ref(0);
  let disposed = false;
  let current: { session: string; id: string } | undefined;
  function clear() {
    const old = current;
    current = undefined;
    if (old) void cancelCatalog(old.session, old.id).catch(() => {});
    result.value = undefined;
    running.value = false;
    completed.value = 0;
    error.value = "";
  }
  async function start(action: "vision_analyze" | "trial_comparison" | "preference_fit" | "preference_test",
    args: Record<string, unknown> | (() => Promise<Record<string, unknown>>)) {
    if (disposed || !lib.session || running.value || lib.busy) return;
    clear();
    const token = { session: lib.session.session, id: crypto.randomUUID() };
    current = token;
    running.value = true;
    let unlisten: (() => void) | undefined;
    const valid = () => !disposed && current === token && lib.session?.session === token.session;
    try {
      const request = typeof args === "function" ? await args() : args;
      if (!valid()) return;
      unlisten = await onProgress(p => {
        if (valid() && token.session === p.session && token.id === p.operation_id) {
          completed.value = Math.max(completed.value, p.current);
        }
      });
      if (!valid()) return;
      const reply = await lib.call<T>(action, { ...request, operation_id: token.id });
      if (!valid()) return;
      result.value = reply;
      await lib.refreshStats();
    } catch (e) {
      if (valid()) error.value = String(e);
    } finally {
      unlisten?.();
      if (valid()) {
        current = undefined;
        running.value = false;
      }
    }
  }
  onUnmounted(() => { disposed = true; clear(); });
  return { result, running, completed, error, start, clear };
}
