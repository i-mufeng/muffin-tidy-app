import { captureCatalog } from "./catalog-capture.mjs";
import assert from "node:assert/strict";
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 1024, height: 740 } });
const errors = [];
page.on("pageerror", e => errors.push(e.message));
page.setDefaultTimeout(8000);
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420", { timeout: 45000 });
  await page.evaluate(async () => {
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    mockConvertFileSrc("linux");
    const session = "session";
    let seq = 0, nonce = 0, batch, stop;
    window.requests = [];
    window.available = false;
    window.mode = "partial";
    mockIPC(async (cmd, args) => {
      if (cmd === "catalog_cancel") {
        if (args.session !== session || args.operationId !== window.active) throw new Error("Wrong cancellation");
        stop(); return;
      }
      if (cmd !== "catalog_call") throw new Error("Unexpected command " + cmd);
      const r = args.request;
      window.requests.push(structuredClone(r));
      if (r.action === "pick") return { token: "t" + ++nonce, path: "/pick/" + nonce };
      if (r.action === "open") return { session, library_id: "lib", epoch: "ep", root: "/root", media: "/media", change_seq: 0 };
      if (r.session !== session) throw new Error("Wrong session");
      if (r.action === "view") return null;
      if (r.action === "focus") return;
      if (r.action === "stats") return { assets: 0, files: batch?.copied || 0, unassembled: 0, pending_decisions: 0, change_seq: seq };
      if (r.action === "page") return { seq, items: [], total: 0, selected: 0, review: 0, offset: 0, focus_id: null };
      if (r.action === "batches") return batch ? [structuredClone(batch)] : [];
      if (r.action === "items") return [];
      if (!r.operation_id) throw new Error("No operation ID");
      if (r.action === "portable_history") {
        if (!r.batch_id) return { supported: window.available, batches: batch ? [
          { ...batch, device: "Camera", received: batch.copied, total: 2, created_at: "2026-01-01" },
        ] : [] };
        return ["IMG", "VID"].map((name, i) => {
          const received = i < batch.copied;
          return {
            path: "DCIM/" + name + ".jpg", actual: received ? "Originals/" + name + ".jpg" : null, bytes: 256,
            sha256: received ? "digest" : null, outcome: received ? "copied" : "error",
            callback: received ? "received" : "error", error: received ? null : "设备已断线",
          };
        });
      }
      if (r.action === "portable_browse") {
        if (!r.parent) { seq++; return [{ token: "d" + seq, name: "Camera", folder: true, path: "Camera" }]; }
        if (r.parent === "d" + seq) return [{ token: "dcim" + seq, name: "DCIM", folder: true, path: "Camera/DCIM" }];
        throw new Error("Expired device tree");
      }
      if (r.action === "portable_receive") {
        if (!r.authorized || r.selection.length !== 1 || r.selection[0] !== "dcim" + seq) throw new Error("Stale selection");
        if (window.mode === "cancel") {
          window.active = r.operation_id;
          await new Promise(resolve => { stop = resolve; });
        }
        const done = window.mode === "done";
        batch = { origin: "portable", state: done ? "succeeded" : window.mode === "cancel" ? "cancelled" : "partial",
          batch_id: "session-batch", copied: done ? 2 : 1, pending: 0, errors: done ? 0 : 1,
          enumeration_complete: true, excluded: 0, reused: 0 };
        return structuredClone(batch);
      }
      throw new Error("Unexpected action " + r.action);
    }, { shouldMockEvents: true });
  });
  const button = name => page.getByRole("button", { name, exact: true });
  const click = name => button(name).click();
  const idle = () => page.locator('.catalog[aria-busy="false"]').waitFor();
  const requests = action => page.evaluate(a => window.requests.filter(r => r.action === a), action);
  const select = async (resume = false) => {
    await click("重新枚举设备"); await click("打开 Camera");
    await page.getByLabel("DCIM", { exact: true }).check();
    if (resume) await page.getByLabel("设备接收方式").selectOption("session-batch");
    assert(await button("确认设备接收").isDisabled());
    await page.getByLabel(/已核对本次设备/).check();
    await click("确认设备接收");
  };
  await page.locator(".library").click();
  await click("选择图库目录"); await click("选择原片目录"); await click("打开图库"); await idle();
  await click("接收原件"); await idle();
  assert.equal((await requests("portable_history")).length, 0);
  await click("打开设备接收"); await idle();
  assert.equal((await requests("portable_browse")).length, 0);
  await page.getByText(/此系统不支持 USB/).waitFor();
  await page.evaluate(() => { window.available = true; });
  await click("刷新设备记录"); await idle();
  await select(); await idle();
  await page.getByText("设备已断线").waitFor();
  await page.getByText("Originals/IMG.jpg").waitFor();
  await captureCatalog(page, "portable");
  assert.equal(await button("继续接收本批").count(), 0);
  assert(await button("确认设备接收").isDisabled());
  await page.evaluate(() => { window.mode = "cancel"; });
  await select(true);
  await page.waitForFunction(() => window.active);
  await click("取消设备接收"); await idle();
  await page.getByText(/已取消 · 已登记/).waitFor();
  await page.evaluate(() => { window.mode = "done"; });
  await select(true); await idle();
  await page.getByText(/已完成 · 已登记 2/).waitFor();
  const jobs = await requests("portable_receive");
  assert.deepEqual(jobs.map(j => j.selection), [["dcim1"], ["dcim2"], ["dcim3"]]);
  assert.deepEqual(jobs.map(j => j.resume), [undefined, "session-batch", "session-batch"]);
  assert.equal((await requests("import")).length, 0);
  assert.deepEqual(errors, []);
  console.log("Portable stream UI passed with simulated device callbacks");
} finally {
  await browser.close();
}
