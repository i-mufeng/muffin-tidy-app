import { captureCatalog } from "./catalog-capture.mjs";
import assert from "node:assert/strict";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 1100, height: 750 } });
const errors = [];
page.on("pageerror", error => errors.push(error.message));
page.setDefaultTimeout(8000);
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420", { timeout: 45000 });
  await page.evaluate(async () => {
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    mockConvertFileSrc("linux");
    const assets = Array.from({ length: 50 }, (_, n) => ({
      asset_id: "a" + n, asset_rev: 1, decision_rev: 3, decision: n >= 48 ? "select" : "keep", rating: 0,
      favorite: false, state: "complete", capture_time: "", evidence: "", members: [
        { name: n + ".jpg", bytes: 123, role: "photo", ordinal: 0, file_id: "f" + n, ext: "jpg", owner_ext: "" },
      ],
    }));
    const account_id = "account", api_base = "https://photos.example.org/immich/api";
    const albums = ["public", "other", "mine"].map(id => ({
      id, name: "旅行", private: id !== "public", owner_id: id === "other" ? "someone" : account_id,
    }));
    let n = 0, seq = 0, binding, report, plan, stop;
    window.requests = [];
    window.mode = "retry";
    mockIPC(async (cmd, args) => {
      if (cmd === "catalog_cancel") {
        window.interrupt = args;
        stop();
        return;
      }
      if (cmd !== "catalog_call") throw new Error("Unexpected command " + cmd);
      const r = args.request;
      if (r.action !== "preview") window.requests.push(structuredClone(r));
      if (r.action === "pick") return { token: "t" + ++n, path: "/pick/" + n };
      if (r.action === "open") return { session: "session", library_id: "lib", epoch: "ep", root: "/root", media: "/media", change_seq: 0 };
      if (r.session !== "session") throw new Error("Wrong session");
      if (r.action === "view") return null;
      if (r.action === "focus") return;
      if (r.action === "preview") return "";
      if (r.action === "stats") return { change_seq: seq, assets: 50, files: 50, unassembled: 0, pending_backup: 0, pending_decisions: 0 };
      if (r.action === "plan_export") return { plan_id: "out", digest: "new", assets: 1, files: 1, entries: [], existing: 0 };
      if (r.action === "page") {
        const { offset, limit } = r.query;
        const items = assets.slice(offset, offset + limit);
        return { seq, items, total: 50, selected: 2, review: 0, offset, focus_id: items[0].asset_id };
      }
      if (r.action === "publications") return report ? [structuredClone(report)] : [];
      if (r.action === "publish_targets") return binding ? [structuredClone(binding)] : [];
      window.seq = ++seq;
      if (r.action === "publish_bind") {
        const ok = r.destination_id === "dest";
        binding = {
          endpoint: { api_base, destination_id: "dest", credential_rev: "opaque" },
          binding_rev: ok ? "tested" : "unverified",
          probe: {
            instance_id: "instance", version: "synthetic", account_id, albums, partners_clear: true, permissions_ok: true,
            compatibility: { contract: ok ? "tested" : "", isolated: ok, server_restore_verified: false, supported: ok ? ["photo"] : [] },
          },
        };
        return structuredClone(binding);
      }
      if (r.action === "publish_plan") {
        plan = {
          plan_id: "plan" + ++n, digest: "digest" + n, binding_rev: binding.binding_rev, destination_id: "dest",
          library_id: "lib", epoch: "ep", api_base, account_id, album: albums.find(a => a.id === r.album_id),
          expires_at: Math.floor(Date.now() / 1000) + 900,
          items: r.selected.map((a, i) => ({
            ...a, item_id: "item" + i, kind: "photo", blocked: a.asset_id === "a0" ? "未精选" : null,
            parts: a.asset_id === "a0" ? [] : [
              { file_id: a.asset_id.replace("a", "f"), role: "photo", ext: "jpg", bytes: 123, sha1: "wire", sha256: "local",
                modified_ms: 10, source_identity: "node" },
            ],
          })),
        };
        window.plan = plan;
        return structuredClone(plan);
      }
      if (r.action === "publish_commit") {
        if (r.digest !== plan.digest || r.plan_id !== plan.plan_id) throw new Error("Wrong plan");
        report = {
          plan, confirmed: true, items: plan.items.map(({ item_id, asset_id }) => ({
            item_id, asset_id, state: "queued", revoked: false, reason: null, remote_id: null, checked_at: null, next_run: 0,
          })),
        };
        if (window.mode === "lost") throw new Error("确认回执丢失");
        return structuredClone(report);
      }
      if (r.action === "publish_advance") {
        const item = report.items.find(i => !i.revoked && i.state !== "verified");
        if (window.mode === "retry") {
          item.next_run = Math.floor(Date.now() / 1000) + 60;
          item.reason = "稍后重试";
          window.due = () => { item.next_run = 0; };
        } else if (window.mode === "complete") {
          if (item.state === "queued") item.state = "reconciling";
          else Object.assign(item, { state: "verified", reason: null, remote_id: "receipt", checked_at: 100 });
        } else if (window.mode === "wait") {
          await new Promise(resolve => { stop = resolve; window.started = r.operation_id; });
        } else if (window.mode === "paused") {
          for (const i of report.items) i.next_run = Math.floor(Date.now() / 1000) + 60;
          window.due = () => { for (const i of report.items) i.next_run = 0; };
        }
        return structuredClone(report);
      }
      if (r.action === "publish_cancel") {
        for (const i of report.items) {
          if ((!r.item_id || r.item_id === i.item_id) && i.state !== "verified") {
            Object.assign(i, { state: "cancelled", revoked: true, reason: "已撤销授权" });
          }
        }
        return structuredClone(report);
      }
      throw new Error("Unexpected action " + r.action);
    }, { shouldMockEvents: true });
  });
  const button = name => page.getByRole("button", { name, exact: true });
  const click = name => button(name).click();
  const field = name => page.getByLabel(name, { exact: true });
  const idle = () => page.locator('.catalog[aria-busy="false"]').waitFor();
  const log = action => page.evaluate(action => window.requests.filter(r => r.action === action), action);
  const confirm = async () => {
    assert(await button("确认并发布").isDisabled());
    await page.getByLabel(/已逐项核对/).check();
    await click("确认并发布");
    await idle();
  };
  await page.locator(".library").click();
  await click("选择图库目录"); await click("选择原片目录"); await click("打开图库"); await idle();
  await field("勾选 0.jpg").check();
  await click("下一页");
  await field("勾选 48.jpg").check();
  await click("发布到 Immich"); await idle();
  assert.equal((await log("publish_bind")).length, 0);
  assert.equal(await page.locator('input[type="password"]').count(), 0);
  const bind = "打开系统凭据窗口并只读核对";
  await field("Immich 地址").fill("http://photos.example.org");
  assert(await button(bind).isDisabled());
  await field("Immich 地址").fill("https://photos.example.org/immich/api");
  await click(bind); await idle();
  await page.getByText(/仅限只读核对/).waitFor();
  assert(await button("预演发布").isDisabled());
  await click("重新核对或更换凭据…"); await click(bind); await idle();
  assert.equal((await log("publish_bind")).at(-1).destination_id, "dest");
  assert(await field("目标相册").locator('option[value="public"]').evaluate(e => e.disabled));
  assert(await field("目标相册").locator('option[value="other"]').evaluate(e => e.disabled));
  await field("目标相册").selectOption("mine");
  await click("预演发布"); await idle();
  const first = (await log("publish_plan"))[0];
  assert.equal(first.album_id, "mine");
  assert.equal(first.binding_rev, "tested");
  assert.deepEqual(first.selected.map(a => a.asset_id), ["a0", "a48"]);
  await page.getByText("未精选", { exact: true }).waitFor();
  assert.equal(await button("确认并发布").count(), 0);
  await click("仅用可发布项重新预演"); await idle();
  await captureCatalog(page, "publish");
  assert.deepEqual((await log("publish_plan"))[1].selected, [{ asset_id: "a48", asset_rev: 1, decision_rev: 3 }]);
  assert.equal((await log("publish_advance")).length, 0);
  await confirm();
  const frozen = await page.evaluate(() => window.plan);
  assert.equal((await log("publish_commit"))[0].digest, frozen.digest);
  assert.equal((await log("publish_advance")).length, 1);
  await page.getByText("稍后重试").waitFor();
  assert(await button("继续发布与对账").isDisabled());
  await page.evaluate(() => { window.mode = "complete"; window.due(); });
  await click("浏览照片"); await click("发布到 Immich"); await idle();
  assert.equal((await log("publish_advance")).length, 1);
  await click("继续发布与对账"); await idle();
  await page.getByText("receipt").waitFor();
  assert.equal((await log("publish_advance")).length, 3);
  await field("目标相册").selectOption("mine");
  await field("发布范围").selectOption("page");
  await click("预演发布"); await idle();
  assert.deepEqual((await log("publish_plan")).at(-1).selected.map(a => a.asset_id), ["a48", "a49"]);
  await page.evaluate(() => { window.mode = "wait"; });
  await page.getByLabel(/已逐项核对/).check();
  await click("确认并发布");
  await page.waitForFunction(() => window.started);
  await button("撤销此项").first().click(); await idle();
  assert(await page.evaluate(() => window.interrupt.operationId === window.started && window.interrupt.itemId === "item0"));
  assert.equal((await log("publish_cancel")).at(-1).item_id, "item0");
  await page.evaluate(() => { window.started = null; window.interrupt = null; });
  await click("刷新本地记录"); await idle();
  await click("继续发布与对账");
  await page.waitForFunction(() => window.started);
  await click("整批撤销"); await idle();
  assert(await page.evaluate(() => window.interrupt.operationId === window.started && window.interrupt.session === "session"));
  assert.equal((await log("publish_cancel")).at(-1).item_id, undefined);
  assert.equal(await page.getByText("已撤销授权", { exact: true }).count(), 2);
  assert(await button("继续发布与对账").isDisabled());
  const calls = (await log("publish_advance")).length;
  await page.evaluate(() => { window.mode = "lost"; });
  await click("预演发布"); await idle();
  await confirm();
  await page.getByText(/确认回执丢失/).waitFor();
  assert.equal((await log("publish_advance")).length, calls);
  assert(await button("继续发布与对账").isEnabled());
  await click("整批撤销"); await idle();
  await click("本地导出"); await click("选择导出目录"); await click("预演导出"); await idle();
  assert.equal((await log("plan_export"))[0].query.seq, await page.evaluate(() => window.seq));
  assert.deepEqual(errors, []);
  console.log("Immich publication UI passed with isolated IPC fixtures");
} finally {
  await browser.close();
}
