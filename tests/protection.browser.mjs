import { captureCatalog } from "./catalog-capture.mjs";
import assert from "node:assert/strict";
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 1060, height: 740 } });
const errors = [];
page.on("pageerror", e => errors.push(e.message));
page.setDefaultTimeout(15000);
page.setDefaultNavigationTimeout(45000);
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420", { timeout: 45000 });
  await page.evaluate(async () => {
    const { mockIPC } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const targets = [], requests = [];
    let counter = 0, fail = true;
    window.protectionLog = requests;
    mockIPC(async (command, args) => {
      if (command !== "catalog_call") return;
      const r = args.request;
      requests.push(structuredClone(r));
      switch (r.action) {
        case "pick": return { token: "t" + ++counter, path: "/scratch/" + counter };
        case "open": return { library_id: "lib", session: "session", epoch: "test" };
        case "view": case "focus": case "close": return;
        case "stats": return { files: 1, assets: 0 };
        case "page": return { items: [], total: 0, selected: 0, review: 0 };
        case "protect_status": return structuredClone(targets);
        case "protect_bind": {
          const item = { target_id: "new", repo_id: "123456789abc", tool_version: "0.20.0",
            destination: { Disk: "/same" }, state: "ready", failure: null, last_attempt: null, last_verified: null,
            settings: { interval_hours: 0, upload_kib: 0, download_kib: 0 },
            pending_files: 1, pending_decisions: 2, independent: false, attempts: 0, history: [], latest: null };
          targets.push(item); return structuredClone(item);
        }
        case "protect_configure":
          targets[0].settings = { interval_hours: r.interval_hours, upload_kib: r.upload_kib, download_kib: r.download_kib };
          return structuredClone(targets[0]);
        case "protect_missing": return [{ file_id: "asset-gap", sha256: "x", bytes: 20, asset_ids: [] }];
        case "protect_run": {
          if (fail) {
            fail = false;
            Object.assign(targets[0], { state: "offline", failure: "unavailable", next_due: 120, attempts: 1 });
          } else {
            const card = { generation_id: "gen1", snapshot_id: "full1", index_id: "index1", files: 1 };
            Object.assign(targets[0], { state: "verified", failure: null, last_verified: 12345, latest: card,
              history: [{ ...card, card, through_seq: 42, phase: "verified" }] });
          }
          return structuredClone(targets[0]);
        }
        case "protect_rebind": return structuredClone(targets[0]);
        case "protect_verify":
          if (targets[0].history[0].detached_at) {
            Object.assign(targets[0], { state: "retry", failure: "readback", latest: null });
            targets[0].history[0].phase = "degraded";
            targets[0].history.push({ ...targets[0].history[0], generation_id: "older", phase: "review" });
          }
          return structuredClone(targets[0]);
        case "protect_index": targets[0].history[0].detached_at = 20000; return "a".repeat(64);
        case "protect_extract":
          if (r.digest !== "a".repeat(64)) throw new Error("独立摘要核对失败");
          return { files: 1, generation_id: "gen1", digest: "b".repeat(64), path: "/restored" };
        default: throw new Error("Unexpected operation " + r.action);
      }
    }, { shouldMockEvents: true });
  });
  const btn = name => page.getByRole("button", { name, exact: true });
  const click = name => btn(name).click();
  const shows = label => page.getByText(label).first().waitFor();
  const log = action => page.evaluate(action => window.protectionLog.filter(r => r.action === action), action);
  await page.locator(".library").click();
  await click("选择图库目录"); await click("选择原片目录"); await click("打开图库"); await click("自动保护");
  await click("选择仓库目录");
  const init = page.getByLabel("在指定空目录初始化新仓库");
  await init.check(); await click("选择仓库目录"); assert.equal(await init.isChecked(), false);
  await click("HTTPS 仓库");
  await page.getByLabel("Restic REST 地址").fill("https://example.invalid/trial");
  await init.check(); await page.getByLabel("Restic REST 地址").fill("https://example.invalid/new");
  assert.equal(await init.isChecked(), false);
  await click("本地磁盘"); await click("核对并绑定"); await shows(/同盘/);
  await captureCatalog(page, "protection");
  const [bound] = await log("protect_bind");
  assert.equal(bound.disk, "t4"); assert.equal(bound.interval_hours, 0); assert.equal(bound.initialize, false);
  await click("查看未保护文件"); await shows("asset-gap");
  await page.getByText("调度与限速").click();
  await page.getByLabel("间隔（小时）").fill("-1");
  assert.ok(await btn("保存计划").isDisabled());
  await page.getByLabel("间隔（小时）").fill("24");
  await page.getByLabel("上传 KiB/s").fill("200");
  await click("保存计划"); await shows(/每 24 小时/);
  assert.equal((await log("protect_configure"))[0].upload_kib, 200);
  await click("暂停计划"); await shows(/自动调度已暂停/);
  await click("立即备份"); await shows(/连续失败 1 次/); await shows(/尚无完整核验/);
  await page.getByText("重新绑定凭据", { exact: true }).click();
  await click("用系统窗口重新核对"); await shows(/已重新绑定凭据/);
  const [rebound] = await log("protect_rebind");
  assert.equal(rebound.target_id, "new"); assert.equal(rebound.authenticate, false);
  assert.equal(Object.hasOwn(rebound, "password"), false);
  await click("立即重试"); await shows(/最新可用代次/);
  await shows(/引导尚未独立导出/);
  await click("重新读回核验"); await click("选择独立引导空目录"); await click("导出加密索引");
  assert.equal(await page.getByLabel("请独立保存此引导摘要").inputValue(), "a".repeat(64));
  assert.equal((await log("protect_index"))[0].generation_id, "gen1");
  await click("刷新保护状态"); await shows(/已导出独立引导/);
  await click("重新读回核验"); await shows(/原件回读失败/);
  assert.equal(await page.getByLabel("请独立保存此引导摘要").count(), 0);
  await shows(/部分代次可能共用异常数据/);
  await page.locator(".tb-back").click(); await page.locator(".library").click();
  await click("从仓库提取"); await click("HTTPS 仓库");
  await page.getByLabel("Restic REST 地址").fill("https://name@example.invalid");
  await click("选择独立引导目录"); await click("选择提取空目录");
  await page.getByLabel("独立引导摘要").fill("c".repeat(64));
  assert.ok(await btn("提取并核验").isDisabled());
  await page.getByLabel("Restic REST 地址").fill("https://example.invalid/backup");
  await click("提取并核验"); await shows(/独立摘要核对失败/);
  await page.getByLabel("独立引导摘要").fill("a".repeat(64));
  await click("提取并核验"); await shows(/已核验 1 件/);
  assert.equal(await page.getByLabel("快照引导摘要").inputValue(), "b".repeat(64));
  await page.getByLabel("独立引导摘要").fill("");
  assert.equal(await page.getByLabel("快照引导摘要").count(), 0);
  assert.deepEqual(errors, []);
  console.log("Protection IPC mocks passed for scheduling, missing files, offline retry and independent extraction.");
} finally { await browser.close(); }
