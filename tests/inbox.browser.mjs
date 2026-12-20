import { captureCatalog } from "./catalog-capture.mjs";
import assert from "node:assert/strict";
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 1024, height: 760 } });
const errors = [];
page.on("pageerror", e => errors.push(e.message));
page.setDefaultTimeout(8000);
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420", { timeout: 45000 });
  await page.evaluate(async () => {
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    mockConvertFileSrc("linux");
    let nonce = 0, seq = 0, attempts = 0, stop, receipt = null;
    const submission = { device_id: "camera", batch_id: "monday", manifest_digest: "a".repeat(64) };
    const waiting = { submission: { ...submission, batch_id: "tuesday", manifest_digest: "" },
      files: 0, bytes: 0, remaining_bytes: 0, state: "waiting", reason: "尚无完成清单", receipt: null };
    const blocked = { ...waiting, submission: { ...waiting.submission, batch_id: "other" },
      state: "blocked", reason: "接收文件大小异常" };
    window.requests = [];
    mockIPC(async (cmd, args) => {
      if (cmd === "catalog_cancel" && args.session === "inbox-session") return stop(args.operationId);
      if (cmd !== "catalog_call") throw new Error("Unexpected command " + cmd);
      const r = args.request;
      window.requests.push(structuredClone(r));
      if (r.action === "pick") return { token: "dir" + ++nonce, path: "/folder/" + nonce };
      if (r.action === "open") return { session: "inbox-session", library_id: "lib", epoch: "epoch", root: "/root", media: "/media", change_seq: seq };
      if (r.session !== "inbox-session") throw new Error("旧会话");
      if (r.action === "view" || r.action === "focus") return null;
      if (r.action === "stats") return { files: 0, assets: 0, unassembled: 0, change_seq: seq };
      if (r.action === "page") return { seq, items: [], total: 0, offset: 0, review: 0, selected: 0, focus_id: null };
      if (r.source !== "dir" + nonce) throw new Error("目录授权不一致");
      if (r.action === "inbox_list") return {
        inbox_free: 1024, media_free: 2048, index_free: 2048, capacity_warning: true, pending_bytes: receipt ? 0 : 12,
        skipped: 1, rows: [waiting, blocked, { submission, files: 2, bytes: 12, remaining_bytes: receipt ? 0 : 12, reason: null,
          state: receipt ? "received" : attempts ? "paused" : "ready", receipt }],
      };
      if (r.action !== "receive_batch") throw new Error("Unexpected action " + r.action);
      if (r.submission.batch_id !== "monday" || r.submission.manifest_digest !== submission.manifest_digest ||
        r.submission.device_id !== submission.device_id || !r.operation_id) throw new Error("批次与清单不匹配");
      if (++attempts === 1) {
        await new Promise(resolve => {
          stop = id => {
            if (id !== r.operation_id) throw new Error("暂停 ID 不匹配");
            resolve();
          };
        });
        seq++;
        throw new Error("已暂停收件");
      }
      if (!receipt) {
        seq++;
        receipt = { receipt_id: "durable", library_id: "lib", import_id: "batch", accepted_at: 1234, submission, files: 2, bytes: 12 };
        throw new Error("模拟回执丢失");
      }
      return receipt;
    }, { shouldMockEvents: true });
  });
  const btn = name => page.getByRole("button", { name, exact: true });
  const idle = () => page.locator('.catalog[aria-busy="false"]').waitFor();
  const run = async name => { await btn(name).click(); await idle(); };
  const log = action => page.evaluate(action => window.requests.filter(r => r.action === action), action);
  await page.locator(".library").click({ timeout: 45000 });
  await run("选择图库目录"); await run("选择原片目录"); await run("打开图库");
  await run("无线收件箱");
  assert.ok(await btn("读取批次清单").isDisabled());
  await run("选择收件箱目录");
  assert.equal((await log("inbox_list")).length, 0);
  await run("读取批次清单");
  await page.getByText(/预留容量偏低/).waitFor();
  await page.getByText("尚无完成清单").waitFor();
  await page.getByText("接收文件大小异常").waitFor();
  await captureCatalog(page, "inbox");
  assert.equal(await btn("核对批次…").count(), 1);
  assert.equal((await log("receive_batch")).length, 0);
  await run("核对批次…"); await run("选择收件箱目录");
  assert.equal(await btn("确认接收此批次").count(), 0);
  await run("读取批次清单"); await run("核对批次…");
  await btn("确认接收此批次").click(); await run("暂停收件");
  await page.getByText(/已暂停收件/).waitFor();
  await run("继续收件…"); await run("确认接收此批次");
  await page.getByText(/模拟回执丢失/).waitFor();
  assert.equal(await btn("确认接收此批次").count(), 0);
  await run("重新核验本地回执");
  await page.getByText(/已重新核验本地原件/).waitFor();
  await page.getByText("查看当时的本地回执").click();
  assert.match(await page.locator("#catalog-inbox pre").innerText(), /durable/);
  const received = await log("receive_batch");
  assert.deepEqual(received.map(r => r.source), ["dir4", "dir4", "dir4"]);
  assert.equal(new Set(received.map(r => r.operation_id)).size, 3);
  await run("停止使用此目录");
  assert.ok(await btn("读取批次清单").isDisabled());
  assert.equal(await page.locator("#catalog-inbox article").count(), 0);
  assert.deepEqual(errors, []);
  console.log("Catalog opt-in inbox, capacity warning, pause and receipt recovery passed");
} finally {
  await browser.close();
}
