import assert from "node:assert/strict";
import { tmpdir } from "node:os";
import { join } from "node:path";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 1120, height: 740 } });
const errors = [];
const capture = name => page.screenshot({ path: join(tmpdir(), "tidy-catalog-" + name + ".png"), animations: "disabled" });
page.on("pageerror", error => errors.push(error.message));
page.setDefaultTimeout(8000);
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420");
  await page.evaluate(async () => {
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    mockConvertFileSrc("linux");
    const assets = Array.from({ length: 52 }, (_, i) => ({
      asset_id: "a" + i, asset_rev: 1, decision_rev: 0, decision: "pending",
      state: i === 8 ? "needs_review" : "complete", favorite: false, rating: 0,
      capture_time: "", evidence: "来源记录",
      members: [{ name: i + ".jpg", bytes: 1234, role: "photo", ordinal: 0, owner_ext: "", file_id: "f" + i }],
    }));
    const batch = {
      batch_id: "batch", state: "ready", copied: 0, reused: 0, errors: 0, excluded: 1, pending: 52,
      enumeration_complete: true,
    };
    const snapshot = { generation_id: "generation", path: "/backup", files: 52, digest: "known", through_seq: 12 };
    const image = "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>');
    let view = null, nonce = 0, session = null, seq = 0, lostReply = true, unassembled = 0;
    const receipts = new Map();
    let batches = [], last_snapshot = null, stopScan = null;
    window.requests = [];
    window.largePreviews = 0;
    mockIPC(async (cmd, args) => {
      if (cmd === "catalog_cancel" && args.session === session) {
        stopScan(args.operationId);
        return;
      }
      if (cmd === "plugin:dialog|open") return "/photos";
      if (cmd === "scan_directory") {
        const files = [0, 1].map(i => ({ id: String(i), source_path: "/photos/" + i + ".jpg", revision: "version" + i,
          capture_time: "", file_size: 1234, media_type: "img", video_path: null, live_type: null, exif_info: {} }));
        args.onFiles.onmessage({ files, total: 2, done: true });
        return 9;
      }
      if (cmd === "preload_thumbnails" || cmd === "commit_scan") return;
      if (cmd === "get_thumbnail" || cmd === "get_preview") return image;
      if (cmd !== "catalog_call") throw new Error("Unexpected command " + cmd);
      const r = args.request;
      if (r.action !== "preview") window.requests.push(structuredClone(r));
      if (r.action === "pick") return { token: "t" + ++nonce, path: "/pick/" + nonce };
      if (r.action === "open" || r.action === "restore") {
        session = "session" + ++nonce;
        return { session, library_id: "lib", epoch: "epoch", root: "/root", media: "/media", change_seq: seq };
      }
      if (r.action === "verify") {
        if (r.digest !== snapshot.digest) throw new Error("摘要不匹配");
        return snapshot;
      }
      if (!session || session !== r.session) throw new Error("旧会话");
      if (r.action === "close") { session = null; return; }
      if (r.action === "view") return view;
      if (r.action === "focus") { view = r.view; return; }
      if (r.action === "stats") return { files: batch.copied, assets: batch.copied, change_seq: seq, source_errors: 0,
        pending_backup: batch.copied, pending_decisions: 1, incomplete: 0, device_unverified: 0, unassembled, last_snapshot };
      if (r.action === "page") {
        const { filter, limit, offset, focus_id } = r.query;
        const matches = assets.slice(0, batch.copied).filter(a => filter === "all" ? a.decision !== "reject"
          : filter === "review" ? a.state !== "complete" : a.decision === filter);
        const items = structuredClone(matches.slice(offset, offset + limit));
        return { seq, items, offset, total: matches.length, selected: matches.filter(a => a.decision === "select").length,
          review: matches.filter(a => a.state !== "complete").length, focus_id: focus_id || items[0]?.asset_id || null };
      }
      if (r.action === "preview") { if (r.large) window.largePreviews++; return image; }
      if (r.action === "batches") return structuredClone(batches);
      if (r.action === "items") return [{ item_id: "i", source_relpath: "0.jpg", kind: "photo", bytes: 1234,
        source_verify: "local", outcome: batch.copied ? "copied" : "candidate", error: null }];
      if (r.action === "inventory") {
        if (window.cancelFirstScan) {
          window.cancelFirstScan = false;
          const paused = new Promise(resolve => {
            stopScan = id => {
              if (id !== r.operation_id) throw new Error("操作 ID 错误");
              resolve();
            };
          });
          await emit("catalog-progress", { session, operation_id: r.operation_id, current: 7 });
          await emit("catalog-progress", { session: "expired", operation_id: r.operation_id, current: 9999 });
          await emit("catalog-progress", { session, operation_id: "expired", current: 9998 });
          await paused;
          throw new Error("模拟盘点已取消");
        }
        batches = [batch];
        batch.state = "ready"; batch.copied = 0; batch.pending = 52;
        return { ...batch, candidates: 52, unknown: 3, upper_bytes: 102400, largest_bytes: 1234, available_bytes: 999999, space_ok: true };
      }
      if (r.action === "import") {
        batch.state = "succeeded"; batch.pending = 0; batch.copied = 52;
        unassembled = r.source === "workspace" ? 0 : 1;
        return structuredClone(batch);
      }
      if (r.action === "assemble") { unassembled = 0; return 1; }
      if (r.action === "merge") {
        assets[8].state = "complete"; assets[8].asset_rev++;
        return structuredClone(assets[8]);
      }
      if (r.action === "migration" && !r.approved) {
        return [{ ...assets[0], names: ["0.jpg"], action: "select" },
          { ...assets[1], names: ["1.jpg"], action: "reject", reason: "版本已变化" }];
      }
      if (["decide", "migration", "undo"].includes(r.action)) {
        if (receipts.has(r.operation_id)) return receipts.get(r.operation_id);
        await new Promise(resolve => setTimeout(resolve, 40));
        const edits = r.action === "undo"
          ? receipts.get(r.original_id).results.filter(x => x.applied).map(x => ({ ...x, action: "pending" }))
          : r.changes || r.approved;
        const results = edits.map(c => {
          const a = assets.find(row => row.asset_id === c.asset_id);
          if (a.decision_rev !== c.decision_rev || (edits.length > 1 && a.asset_id === "a48")) {
            return { ...c, applied: false, reason: "测试冲突" };
          }
          if (c.action === "favorite") a.favorite = !a.favorite;
          else if (c.action === "rate") a.rating = c.rating;
          else a.decision = c.action === "toggle_select" ? "select" : c.action === "restore" ? "pending" : c.action;
          a.decision_rev++; seq++;
          return { asset_id: a.asset_id, asset_rev: a.asset_rev, decision_rev: a.decision_rev, applied: true };
        });
        const reply = { operation_id: r.operation_id, results };
        receipts.set(r.operation_id, reply);
        if (lostReply) { lostReply = false; throw new Error("模拟回执丢失"); }
        return reply;
      }
      if (r.action === "plan_export") return { plan_id: "plan", digest: "digest", assets: 2, files: 2, existing: 1,
        entries: [{ asset_id: "a0", role: "photo", name: "0.jpg", relative_target: "photos/0.jpg", existing: true },
          { asset_id: "a48", role: "photo", name: "48.jpg", relative_target: "photos/48.jpg", existing: false }] };
      if (r.action === "commit_export") return { copied: 1, existing: 1, errors: [] };
      if (r.action === "snapshot") { last_snapshot = snapshot; return snapshot; }
      throw new Error("Unexpected action " + r.action);
    }, { shouldMockEvents: true });
  });

  const btn = name => page.getByRole("button", { name, exact: true });
  const click = name => btn(name).click();
  const idle = () => page.locator('.catalog[aria-busy="false"]').waitFor();
  const log = action => page.evaluate(action => window.requests.filter(r => r.action === action), action);
  const connect = async name => {
    await click("选择图库目录"); await click("选择原片目录"); await click(name); await idle();
  };
  const choose = label => page.getByLabel(label, { exact: true });
  const tile = name => page.locator('.tile-open[aria-label="' + name + '"]');
  await page.locator(".library").click();
  await capture("start");
  await click("新建图库"); await connect("创建图库");
  assert.equal((await log("open"))[0].create, true);
  await click("接收第一批原件");
  await click("选择来源目录");
  await page.evaluate(() => { window.cancelFirstScan = true; });
  await click("盘点来源"); await page.getByText("已处理 7 项").waitFor();
  await click("取消"); await page.getByText(/模拟盘点已取消/).waitFor();
  await choose("包含未知格式").check();
  await click("盘点来源"); await page.getByText("100.0 KiB").waitFor();
  assert.equal((await log("inventory")).at(-1).include_unknown, true);
  assert.equal((await log("import")).length, 0);
  await capture("inventory");
  await click("确认接收原件"); await click("继续组装");
  const gridStart = performance.now();
  await click("浏览图库"); await tile("1.jpg").waitFor();
  console.log("Catalog mock IPC, open grid to first visible tile (ms)", Math.round(performance.now() - gridStart));
  await capture("grid");
  await tile("1.jpg").dblclick();
  await page.locator(".stage img").waitFor();
  await page.keyboard.press("k");
  await page.getByText(/模拟回执丢失/).waitFor();
  assert.ok(await page.locator(".tb-back").isDisabled());
  await click("重试保存"); await idle();
  const [attempt, retry] = await log("decide");
  assert.deepEqual(attempt, retry);
  await page.keyboard.press("f"); await page.keyboard.press("4"); await page.keyboard.press("Space");
  await idle();
  await page.getByText("精选 · 已收藏 · 4 星").waitFor();
  assert.deepEqual((await log("decide")).slice(2).map(r => r.changes[0].decision_rev), [1,2,3]);
  assert.equal(await page.evaluate(() => window.largePreviews), 1);
  await page.keyboard.press("Escape");
  await tile("2.jpg").click();
  const keyStart = performance.now();
  await page.keyboard.press("d"); await idle();
  await tile("2.jpg").waitFor({state: "hidden"});
  console.log("Catalog mock IPC, reject key to tile removal (ms)", Math.round(performance.now() - keyStart));
  await choose("筛选范围").selectOption("reject"); await idle();
  await tile("2.jpg").click();
  const priorDecisions = (await log("decide")).length;
  for (const label of ["待筛选", "保留", "切换精选"]) assert.ok(await btn(label).isDisabled());
  for (const key of ["u", "k", "Space", "d", "Delete"]) await page.keyboard.press(key);
  assert.equal((await log("decide")).length, priorDecisions);
  await click("恢复"); await idle();
  await choose("筛选范围").selectOption("all"); await idle();
  await choose("勾选 0.jpg").check();
  await click("下一页");
  await choose("勾选 48.jpg").check();
  await click("保留"); await page.getByText(/测试冲突/).waitFor(); await idle();
  await click("收起冲突"); await click("撤销"); await idle();
  await click("本地导出");
  await click("选择导出目录"); await click("预演导出");
  await page.getByText("photos/48.jpg").waitFor();
  const [plan] = await log("plan_export");
  assert.equal(plan.scope, "checked");
  assert.deepEqual(plan.checked.map(a => a.asset_id), ["a0", "a48"]);
  assert.equal(plan.checked[0].decision_rev, 2);
  await choose("导出内容").selectOption("primary");
  assert.equal(await btn("确认导出").count(), 0);
  await click("预演导出"); await click("确认导出"); await page.getByText(/导出结果/).waitFor();
  assert.equal((await log("commit_export"))[0].digest, "digest");
  await click("浏览照片"); await click("清空勾选"); await tile("50.jpg").click();
  await page.locator(".tb-back").click();
  await page.locator(".library").click(); await connect("打开图库");
  await page.locator(".focused .tile-open[aria-label='50.jpg']").waitFor();
  await choose("筛选范围").selectOption("review"); await click("核对成员");
  await choose("我已逐项核对成员和分组").check(); await click("确认分组"); await idle();
  assert.equal((await log("merge"))[0].revisions[0].asset_id, "a8");
  await click("备份与核验"); await click("选择备份目录"); await click("创建快照");
  await page.getByText(/已创建快照/).waitFor();
  await click("浏览照片"); await click("备份与核验"); await page.getByText(/最近登记的快照/).waitFor();
  await page.locator(".tb-back").click(); await page.locator(".library").click();
  await click("脱机核验"); await click("选择快照目录");
  await choose("引导摘要").fill("bad"); await click("核验快照"); await page.getByText(/摘要不匹配/).waitFor();
  await choose("引导摘要").fill("known"); await click("核验快照"); await page.getByText(/已核验 52 件/).waitFor();
  await click("从快照恢复"); await click("选择快照目录"); await choose("引导摘要").fill("known");
  await page.getByRole("checkbox", { name: /JSONL/ }).check(); await connect("核验并恢复至新目录");
  assert.equal((await log("restore"))[0].json_only, true);
  await page.locator(".tb-back").click();

  await page.locator(".btn-open").click();
  await page.locator(".migrate").waitFor();
  await page.keyboard.press("Space"); await page.keyboard.press("ArrowRight"); await page.keyboard.press("d");
  await click("迁入图库"); await connect("打开图库"); await idle();
  assert.equal(await btn("核对迁入决定").count(), 0);
  await click("盘点来源");
  const workspace = (await log("inventory")).at(-1);
  assert.equal(workspace.source, "workspace"); assert.equal(workspace.generation, 9);
  assert.deepEqual(workspace.edits.map(e => e.status), ["marked","removed"]);
  await click("确认接收原件"); await choose("迁入 0.jpg").check();
  assert.ok(await choose("迁入 1.jpg").isDisabled());
  await click("确认迁入 1 条决定"); await idle();
  assert.equal((await log("migration")).at(-1).approved.length, 1);
  await page.locator(".tb-back").click();
  await page.locator(".migrate").waitFor();
  assert.deepEqual(errors, []);
  console.log("catalog session, intake, decisions, export, offline recovery and migration passed");
} catch (error) {
  console.error((await page.locator("body").innerText()).slice(0, 1400), errors);
  throw error;
} finally {
  await browser.close();
}
