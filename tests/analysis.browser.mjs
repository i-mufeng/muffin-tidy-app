import { captureCatalog } from "./catalog-capture.mjs";
import assert from "node:assert/strict";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 1120, height: 740 } });
const errors = [];
const outbound = [];
page.on("request", req => {
  const u = new URL(req.url());
  if (["http:", "https:"].includes(u.protocol) && !["localhost","127.0.0.1"].includes(u.hostname)) outbound.push(u.origin);
});
page.on("pageerror", error => errors.push(error.message));
page.setDefaultTimeout(8000);
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420", { timeout: 45000 });
  await page.evaluate(async () => {
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    mockConvertFileSrc("linux");
    const assets = Array.from({ length: 14 }, (_, i) => ({
      asset_id: "a" + i, asset_rev: 1, decision_rev: 2, decision: "keep", state: "complete",
      favorite: false, rating: 4, capture_time: "", evidence: "来源记录",
      members: [{ name: i + ".jpg", bytes: 1234, role: i === 2 ? "video" : "photo", ordinal: 0, owner_ext: "", file_id: "f" + i }],
    }));
    const image = "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"/>');
    const burst = Array.from({ length: 5 }, (_, i) => ({ ...assets[13], asset_id: "a" + (13+i),
      members: [{ ...assets[13].members[0], name: (13+i)+".jpg", file_id: "f"+(13+i) }] }));
    let seq = 7, nonce = 0, stop, paused = false, first = true, analyzed = false;
    const stats = { preferences: 0, elapsed_ms: 0, false_matches: 0, missed_matches: 0,
      training_events: 3, held_out_events: 2, comparisons: 2, baseline_hits: 1, model_hits: 2,
      eligible: false, active: false, candidate_id: null, has_models: true };
    const suggestions = r => {
      const card = (asset, i) => ({ asset, cached: analyzed, score: analyzed ? 89 + i : null, reason: analyzed ? "曝光正常" : "尚未分析" });
      const all = assets.slice(1).map((asset,i) => ({
        group_id: "g" + i, manual: false, representative: asset.asset_id,
        members: i ? [card(asset, i)] : [card(assets[0], 0), card(asset, 1)],
      }));
      all[12].members = burst.map((asset, i) => card(asset, i));
      for (const g of all) {
        g.snapshot_id = g.group_id + "-" + seq;
        g.candidates = analyzed ? g.members.slice(0,4).map(m => m.asset.asset_id) : [];
        g.pinned_id = g.group_id === "g12" ? "a14" : null;
        g.unscored = analyzed ? 0 : g.members.length;
        g.members.forEach(m => {
          m.selection = g.candidates.includes(m.asset.asset_id) ? "技术首选" : null;
          m.excluded = analyzed ? null : "请先分析";
        });
      }
      if (r.query.filter !== "all" || r.query.focus_id || r.query.seq !== undefined) throw new Error("筛选范围错误");
      return { seq, total: all.length, analyzed: analyzed ? 14 : 0, unavailable: analyzed ? 0 : 14, paused,
        groups: all.slice(r.query.offset, r.query.offset + r.query.limit), evaluation: { ...stats },
        model_id: "cpu-v1", backend: r.profile === "gpu" ? "cpu_fallback" : "cpu" };
    };
    const selectedGroups = r => {
      const ids = new Set(r.selected.map(a => a.asset_id));
      return suggestions({ ...r, query: { ...r.query, offset: 0, limit: 13 } }).groups
        .map(g => ({ ...g, members:g.members.filter(m => ids.has(m.asset.asset_id)), candidates:g.candidates.filter(id => ids.has(id)) }))
        .filter(g => g.members.length);
    };
    const prefer = (group, selected) => {
      if (!group || !selected.length || selected.length > 4) throw new Error("候选范围错误");
      const ids = selected.map(a => a.asset_id);
      group.candidates = [...new Set([...ids, ...group.candidates])].slice(0,4);
      for (const m of group.members) m.selection = ids.includes(m.asset.asset_id) ? "人工选择" :
        group.candidates.includes(m.asset.asset_id) ? "技术首选" : null;
      return group;
    };
    window.requests = [];
    mockIPC(async (cmd, args) => {
      if (cmd === "catalog_cancel" && args.session === "session") {
        if (window.visionPending === args.operationId) {
          window.visionPending = null;
          window.finishLate();
          return;
        }
        return stop(args.operationId);
      }
      if (cmd !== "catalog_call") throw new Error("Unexpected command " + cmd);
      const r = args.request;
      if (r.action !== "preview") window.requests.push(structuredClone(r));
      if (r.action === "pick") return { token: "t" + ++nonce, path: "/pick/" + nonce };
      if (r.action === "open") return { session: "session", library_id: "lib", epoch: "epoch", root: "/root", media: "/media", change_seq: seq };
      if (r.session !== "session") throw new Error("旧会话");
      if (r.action === "view" || r.action === "focus") return null;
      if (r.action === "stats") return { files: 14, assets: 14, unassembled: 0, change_seq: seq };
      if (r.action === "page") return { seq, items: assets, total: 14, offset: 0, review: 0, selected: 0, focus_id: "a1" };
      if (r.action === "preview") return image;
      if (r.action === "suggestions") return suggestions(r);
      if (r.action === "vision_status") return { installed: !!window.hasPack, revision: "config" };
      if (r.action === "vision_configure") {
        if (r.package !== "t3" || !r.operation_id || !r.cuda) throw new Error("模型授权错误");
        window.hasPack = true;
        return { installed:true, revision:"config", cuda:true, cuda_available:true, ort:"1.23.2" };
      }
      if (r.action === "vision_disconnect") {
        window.hasPack = false;
        return { installed:false };
      }
      if (r.action === "vision_analyze") {
        if (r.revision !== "config" || r.seq !== seq || !r.operation_id) throw new Error("旧配置");
        if (window.holdVision) {
          window.visionPending = r.operation_id;
          await new Promise(resolve => { window.finishLate = resolve; });
        }
        if (r.selected) {
          if (r.snapshots || r.preferred) throw new Error("勾选和整组不能混用");
          return { seq, computed:0, hits:0, retries:0, groups:selectedGroups(r).map(group =>
            ({ group, backend:"rules", note:"无需压缩或已手动指定" })) };
        }
        const groups = suggestions(r).groups.map(g => {
          const preferred = r.preferred[g.snapshot_id];
          const view = preferred ? prefer(g, preferred) : g;
          // A technical slot precedes the model's first choice in the
          // shortlist, even though the model ranks this one higher.
          if (view.members.length > 2) {
            view.members = [view.members[2], view.members[0], view.members[1], ...view.members.slice(3)];
            view.members[0].selection = "个人首选";
            view.members[2].selection = "手动固定";
          }
          return view;
        });
        return { seq, computed:5, hits:0, retries:2, groups:groups.map(group =>
          ({ group, backend:"cpu", note:"测试后端回退" })) };
      }
      if (r.action === "vision_selection") return selectedGroups(r);
      if (r.action === "vision_swap") {
        const group = suggestions(r).groups.find(g => g.snapshot_id === r.snapshot_id);
        return prefer(group, r.selected);
      }
      if (r.action === "analyze") {
        if (first) {
          first = false;
          await new Promise(resolve => {
            stop = id => {
              if (id !== r.operation_id) throw new Error("暂停了其他任务");
              paused = true;
              resolve();
            };
          });
        } else {
          if (paused) throw new Error("尚未恢复");
          analyzed = true;
        }
        return suggestions(r);
      }
      if (r.action === "analysis_crop") {
        if (window.failCrop && r.asset_id === "a1") throw new Error("模拟缺失解码器");
        return image;
      }
      if (r.action === "analysis_edit") {
        const { action, choice, elapsed_ms, revisions } = r.edit;
        if (r.edit.seq !== seq || !r.operation_id) throw new Error("陈旧视图");
        if (action === "resume") paused = false;
        else if (action === "rollback" || action === "clear") {
          stats.active = stats.eligible = false;
          stats.candidate_id = null;
          if (action === "clear") {
            analyzed = false;
            if (window.failPurge) throw new Error("已使旧缓存失效，磁盘清理未完成");
          }
        } else if (action === "activate") {
          if (choice !== stats.candidate_id || !stats.eligible) throw new Error("未评估");
          stats.active = true;
          stats.personal_active = false;
        } else {
          if (revisions.some(a => a.decision_rev !== 2 || a.asset_rev !== 1)) throw new Error("错误修订");
          if (action.endsWith("prefer")) {
            if (revisions.length !== 2 || !revisions.some(a => a.asset_id === choice)) throw new Error("比较对错误");
            stats.preferences++;
            stats.elapsed_ms += elapsed_ms;
          }
          seq++;
        }
        return seq;
      }
      if (r.action === "analysis_train") {
        if (r.seq !== seq || !r.operation_id) throw new Error("训练版本错误");
        stats.eligible = true;
        stats.personal_active = true;
        stats.candidate_id = "trial-1";
        return { ...stats };
      }
      throw new Error("Unexpected action " + r.action);
    }, { shouldMockEvents: true });
  });

  const btn = name => page.getByRole("button", { name, exact: true });
  const click = name => btn(name).click();
  const idle = () => page.locator('.catalog[aria-busy="false"]').waitFor();
  const run = async name => { await click(name); await idle(); };
  const log = action => page.evaluate(action => window.requests.filter(r => r.action === action), action);
  const marked = page.locator("#catalog-analysis .member input");
  await page.locator(".library").click({ timeout: 45000 });
  await click("选择图库目录"); await click("选择原片目录"); await run("打开图库");
  await run("相似与评分");
  assert.equal((await log("analyze")).length, 0);
  await click("分析当前筛选"); await run("暂停分析");
  await page.getByText(/已暂停，保留/).waitFor();
  await run("继续分析");
  await captureCatalog(page, "analysis");
  assert.equal((await log("analysis_edit"))[0].edit.action, "resume");
  await page.locator("#catalog-analysis select").selectOption("gpu"); await idle();
  await page.getByText(/GPU 不可用，已切回 CPU/).waitFor();
  assert.equal((await log("suggestions")).at(-1).profile, "gpu");

  await page.locator("#catalog-analysis summary").click();
  assert.ok(await btn("回滚全部模型").isEnabled());
  await page.locator("#catalog-analysis summary").click();
  await marked.first().check(); await marked.nth(2).check();
  assert.ok(await btn("并排比较").isDisabled());
  await run("清空勾选");

  assert.equal(await page.getByText("手动固定", { exact: true }).count(), 0);
  await marked.first().check(); await run("下一页");
  await page.getByText("手动固定", { exact: true }).waitFor();
  await run("仅看候选");
  assert.equal(await marked.count(), 4);
  await run("展开原组");
  assert.equal(await marked.count(), 5);
  await btn("优先换入").last().click(); await idle();
  const swap = (await log("vision_swap"))[0];
  assert.deepEqual(swap.selected, [{ asset_id: "a17", asset_rev: 1, decision_rev: 2 }]);
  await run("上一页"); await run("下一页");
  await page.getByText(/候选 1 · 人工选择/).waitFor();
  await run("本地 AI 初筛");
  assert.equal(await btn("初筛当前页").count(), 0);
  await run("选择离线模型包");
  const review = page.getByRole("region", { name: "本地 AI 初筛" });
  await review.getByText(/不继承整组的临时换入/).waitFor();
  await click("初筛勾选的 1 项");
  await review.getByText(/后端降级 0 次/).waitFor();
  assert.deepEqual(await review.locator("article .lib-text").allTextContents(), ["0.jpg"]);
  await review.getByText("第 1 组", { exact: true }).waitFor();
  const explicit = (await log("vision_analyze"))[0];
  assert.deepEqual(explicit.selected.map(a => a.asset_id), ["a0"]);
  assert.equal(explicit.snapshots, undefined);
  assert.equal(explicit.preferred, undefined);
  await run("收起初筛结果");
  await page.evaluate(() => { window.holdVision = true; });
  await click("初筛勾选的 1 项");
  await page.waitForFunction(() => window.visionPending);
  assert.ok(await btn("浏览照片").isEnabled());
  await click("停止初筛");
  await page.waitForFunction(() => !window.visionPending);
  await page.evaluate(() => { window.holdVision = false; });
  assert.equal(await review.locator("article").count(), 0);
  await run("清空勾选");
  await click("初筛当前页");
  await review.getByText(/后端降级 2 次/).waitFor();
  const full = (await log("vision_analyze")).at(-1);
  assert.equal(full.query.offset, 12);
  assert.equal(full.selected, undefined);
  assert.deepEqual(full.snapshots, [swap.snapshot_id]);
  assert.deepEqual(full.preferred, { [swap.snapshot_id]:swap.selected });
  await review.getByText("第 13 组", { exact: true }).waitFor();
  assert.deepEqual(await review.locator("article .lib-text").allTextContents(), ["17.jpg","14.jpg","15.jpg","13.jpg"]);
  await click("查看完整组");
  assert.equal(await review.locator("article .lib-text").count(), 5);
  await click("只看入围");
  await run("停用模型包");
  await run("本地 AI 初筛");
  await run("恢复算法候选");
  assert.equal((await log("analysis_edit")).length, 1);
  await run("上一页"); await marked.first().check(); await run("下一页");
  await marked.first().check();
  await run("仅看勾选范围");
  assert.deepEqual((await log("vision_selection"))[0].selected.map(a=>a.asset_id), ["a0","a13"]);
  assert.equal(await page.locator("#catalog-analysis .member").count(), 2);
  assert.doesNotMatch(await page.locator("#catalog-analysis").innerText(), /17\.jpg/);
  await run("返回完整分组");
  assert.equal((await log("analysis_edit")).length, 1);
  await run("合为一组");
  const merge = (await log("analysis_edit")).at(-1).edit;
  assert.equal(merge.action, "merge");
  assert.deepEqual(merge.revisions.map(a => a.asset_id), ["a0", "a13"]);
  await run("上一页");
  await btn("固定代表图").first().click(); await idle();
  const pin = (await log("analysis_edit")).at(-1).edit;
  assert.equal(pin.choice, "a0");
  assert.equal(pin.revisions.length, 2);
  for (const action of ["各自拆出", "恢复自动分组", "反馈错误合组", "反馈漏选"]) {
    await marked.first().check(); await marked.nth(1).check();
    await run(action);
  }
  assert.deepEqual((await log("analysis_edit")).slice(-4).map(r => r.edit.action), ["split","reset","false_match","missed_match"]);

  await page.getByLabel("盲评模式").check();
  assert.doesNotMatch(await page.locator("#catalog-analysis .sets").innerText(), /曝光正常|代表图|\.jpg/);
  await marked.first().check(); await marked.nth(1).check();
  await page.evaluate(() => { window.failCrop = true; });
  await click("开始盲评");
  await btn("重试查看").waitFor();
  assert.ok(await btn("偏好左图").isDisabled());
  await page.evaluate(() => { window.failCrop = false; });
  await click("重试查看");
  await page.locator(".comparison img").first().waitFor();
  await page.getByLabel("同步缩放").fill("4");
  await page.getByLabel("水平位置").fill("0.82");
  await page.getByLabel("垂直位置").fill("0.26");
  await page.locator(".comparison img").first().waitFor();
  const crops = (await log("analysis_crop")).slice(-2);
  assert.ok(crops.every(i => i.zoom === 4 && i.x === 0.82 && i.y === 0.26));
  assert.doesNotMatch(await page.locator(".comparison").innerText(), /\.jpg/);
  await run("偏好左图");
  const preference = (await log("analysis_edit")).at(-1).edit;
  assert.equal(preference.action, "blind_prefer");
  assert.equal(preference.choice, crops[0].asset_id);
  assert.ok(preference.elapsed_ms >= 0);
  await page.locator("#catalog-analysis summary").click();
  assert.ok(await btn("启用个性化排序").isDisabled());
  await run("训练并评估"); await run("启用个性化排序");
  await page.getByText(/当前个人审美将停用/).waitFor();
  await run("取消切换");
  assert.equal((await log("analysis_edit")).filter(r=>r.edit.action==="activate").length,0);
  await run("启用个性化排序");await run("确认切换排序");
  await page.getByText(/已启用个性化排序/).waitFor();
  await run("回滚全部模型");
  await page.evaluate(() => { window.failPurge = true; });
  await click("清除分析缓存…"); await run("确认清除");
  await page.getByText(/磁盘清理未完成/).waitFor();
  assert.equal(await marked.count(), 0);
  assert.equal(await btn("准备 DeepSeek 复评").count(), 0);
  await run("刷新建议");
  await page.getByText(/0 项有建议分/).waitFor();
  await page.evaluate(() => { window.failPurge = false; });
  await page.locator("#catalog-analysis summary").click();
  await click("清除分析缓存…"); await run("确认清除");
  await page.getByText(/0 项有建议分/).waitFor();
  await run("浏览照片");
  assert.deepEqual((await log("analysis_edit")).slice(-4).map(r => r.edit.action), ["activate", "rollback", "clear", "clear"]);
  assert.equal((await log("decide")).length, 0);
  assert.equal((await log("publish_plan")).length, 0);
  assert.deepEqual(outbound, []);
  assert.deepEqual(errors, []);
  console.log("Catalog local analysis, blind comparison, pause and model lifecycle passed");
} finally {
  await browser.close();
}
