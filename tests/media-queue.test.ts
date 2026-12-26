import { describe, expect, test } from "bun:test";
import { createMediaQueue } from "../src/composables/mediaQueue";

function harness(concurrency = 2, maxPending = 4) {
  const started: string[] = [];
  const tasks = new Map<string, { resolve: (value: string) => void; reject: (error: Error) => void }>();
  const queue = createMediaQueue((path) => {
    started.push(path);
    return new Promise<string>((resolve, reject) => tasks.set(path, { resolve, reject }));
  }, concurrency, maxPending);
  return { queue, started, tasks };
}
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("bounded media request queue", () => {
  test("replaced files at the same path do not reuse an older in-flight thumbnail", async () => {
    let count = 0;
    const q = createMediaQueue(async (path) => path + ++count);
    expect(await Promise.all([q("a", undefined, "v1"), q("a", undefined, "v2")]))
      .toEqual(["a1", "a2"]);
  });

  test("rejects invalid limits and preserves even untyped failures", async () => {
    expect(() => createMediaQueue(async () => "", 0)).toThrow();
    const q = createMediaQueue(async () => Promise.reject(undefined));
    expect(await q("a").then(() => "success", () => "failed")).toBe("failed");
  });

  test("limits active decodes and drains waiting requests", async () => {
    const { queue, started, tasks } = harness();
    const a = queue("a"), b = queue("b"), c = queue("c");
    expect(started).toEqual(["a", "b"]);
    tasks.get("a")!.resolve("image-a");
    expect(await a).toBe("image-a");
    expect(started).toEqual(["a", "b", "c"]);
    tasks.get("b")!.resolve("image-b");
    tasks.get("c")!.resolve("image-c");
    expect(await Promise.all([b, c])).toEqual(["image-b", "image-c"]);
  });

  test("deduplicates paths without cancelling another subscriber", async () => {
    const { queue, started, tasks } = harness();
    const controller = new AbortController();
    const cancelled = queue("same", controller.signal).catch((error) => error.name);
    const retained = queue("same");
    controller.abort();
    expect(await cancelled).toBe("AbortError");
    expect(started).toEqual(["same"]);
    tasks.get("same")!.resolve("shared-image");
    expect(await retained).toBe("shared-image");
  });

  test("a new focused revision runs ahead of older grid work without sharing stale pixels", async () => {
    const { queue, started, tasks } = harness(1);
    const active = queue("active");
    const stale = queue("photo", undefined, "v1");
    const focused = queue("photo", undefined, "v2", "focus");
    tasks.get("active")!.resolve("active");
    await active;
    tasks.get("photo")!.resolve("new");
    expect(await focused).toBe("new");
    expect(started).toEqual(["active", "photo", "photo"]);
    tasks.get("photo")!.resolve("old");
    expect(await stale).toBe("old");
  });

  test("focus promotes a queued grid decode while any focused subscriber remains", async () => {
    const { queue, started, tasks } = harness(1, 2);
    const active = queue("active");
    const older = queue("older");
    const card = queue("photo", undefined, "v1");
    const controller = new AbortController();
    const panel = queue("photo", controller.signal, "v1", "focus").catch(error => error.name);
    const lightbox = queue("photo", undefined, "v1", "focus");
    controller.abort();
    expect(await panel).toBe("AbortError");
    expect(started).toEqual(["active"]);
    tasks.get("active")!.resolve("active");
    await active;
    expect(started).toEqual(["active", "photo"]);
    tasks.get("photo")!.resolve("shared");
    expect(await Promise.all([card, lightbox])).toEqual(["shared", "shared"]);
    expect(started).toEqual(["active", "photo", "older"]);
    tasks.get("older")!.resolve("older");
    await older;
  });

  test("cancelling the last focused subscriber restores the grid job's FIFO position", async () => {
    const { queue, started, tasks } = harness(1);
    const active = queue("active");
    const older = queue("older");
    const card = queue("photo");
    const newer = queue("newer");
    const controller = new AbortController();
    const panel = queue("photo", controller.signal, undefined, "focus").catch(error => error.name);
    controller.abort();
    expect(await panel).toBe("AbortError");
    for (const [path, result] of [["active", active], ["older", older], ["photo", card], ["newer", newer]] as const) {
      expect(started[started.length - 1]).toBe(path);
      tasks.get(path)!.resolve(path);
      expect(await result).toBe(path);
    }
  });

  test("grid pressure evicts only normal work and cannot displace focus at capacity", async () => {
    const { queue, started, tasks } = harness(1, 2);
    const active = queue("active");
    const panel = queue("panel", undefined, undefined, "focus");
    const stale = queue("stale").catch(error => error.name);
    const grid = queue("grid").catch(error => error.name);
    expect(await stale).toBe("AbortError");
    const next = queue("next", undefined, undefined, "focus");
    expect(await grid).toBe("AbortError");
    expect(await queue("new-grid").catch(error => error.name)).toBe("AbortError");
    tasks.get("active")!.resolve("active");
    await active;
    tasks.get("panel")!.resolve("panel");
    await panel;
    tasks.get("next")!.resolve("next");
    await next;
    expect(started).toEqual(["active", "panel", "next"]);
  });

  test("unmounted queued consumers never start native work", async () => {
    const { queue, started, tasks } = harness(1);
    const first = queue("first");
    const controller = new AbortController();
    const stale = queue("offscreen", controller.signal).catch((error) => error.name);
    const visible = queue("visible");
    controller.abort();
    expect(await stale).toBe("AbortError");
    tasks.get("first")!.resolve("first");
    await first;
    expect(started).toEqual(["first", "visible"]);
    tasks.get("visible")!.resolve("visible");
    await visible;
  });

  test("bounds pending backlog by dropping the oldest unstarted work", async () => {
    const { queue, started, tasks } = harness(1, 2);
    const first = queue("active");
    const old = queue("old").catch((error) => error.name);
    const next = queue("next");
    const newest = queue("newest");
    expect(await old).toBe("AbortError");
    tasks.get("active")!.resolve("active");
    await first;
    expect(started).toEqual(["active", "next"]);
    tasks.get("next")!.resolve("next");
    await next;
    tasks.get("newest")!.resolve("newest");
    await newest;
    expect(started).toEqual(["active", "next", "newest"]);
  });

  test("a failed decode releases its slot and can be retried", async () => {
    const { queue, started, tasks } = harness(1);
    const first = queue("bad").catch((error) => error.message);
    const second = queue("good");
    tasks.get("bad")!.reject(new Error("decode failed"));
    expect(await first).toBe("decode failed");
    expect(started).toEqual(["bad", "good"]);
    tasks.get("good")!.resolve("good");
    await second;
    const retry = queue("bad");
    tasks.get("bad")!.resolve("recovered");
    expect(await retry).toBe("recovered");
  });

  test("already aborted requests do no work and running cancellations stay bounded", async () => {
    const { queue, started, tasks } = harness(1);
    const aborted = new AbortController();
    aborted.abort();
    expect(await queue("never", aborted.signal).catch((error) => error.name)).toBe("AbortError");
    expect(started).toEqual([]);
    const controller = new AbortController();
    const first = queue("running", controller.signal).catch((error) => error.name);
    controller.abort();
    expect(await first).toBe("AbortError");
    const next = queue("next");
    expect(started).toEqual(["running"]);
    tasks.get("running")!.resolve("discarded");
    await tick();
    expect(started).toEqual(["running", "next"]);
    tasks.get("next")!.resolve("next");
    await next;
  });
});
