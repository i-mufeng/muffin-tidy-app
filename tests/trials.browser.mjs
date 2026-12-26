import assert from "node:assert/strict";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 1080, height: 760 } });
const errors = [];
page.on("pageerror", error => errors.push(error.message));
page.on("request", req => {
  const url = new URL(req.url());
  if (["http:", "https:"].includes(url.protocol) && !["localhost","127.0.0.1"].includes(url.hostname)) errors.push(url.origin);
});
page.setDefaultTimeout(10000);
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420", { timeout: 45000 });
  await page.evaluate(async () => {
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    mockConvertFileSrc("linux");
    const assets = Array.from({ length: 22 }, (_, i) => ({
      asset_id: "a" + i, asset_rev: 1, decision_rev: 2, decision: "keep", state: "complete",
      favorite: true, rating: 4, capture_time: "", evidence: "来源记录",
      members: [{ name: "sample" + i + ".jpg", bytes: 1234, role: i < 4 || i >= 13 ? "photo" : "embedded", ordinal: 0, owner_ext: "", file_id: "f" + i }],
    }));
    const image = "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"/>');
    let seq = 9, nonce = 0, trial, frozen;
    let config = { installed:false };
    window.requests = [];
    window.failCrop = true;
    mockIPC(async (cmd, args) => {
      if (cmd !== "catalog_call") throw new Error("unexpected command " + cmd);
      const r = args.request;
      window.requests.push(structuredClone(r));
      if (r.action === "pick") return { token: "t" + ++nonce, path: "/pick/" + nonce };
      if (r.action === "cancel_upgrade") return null;
      if (r.action === "open") {
        if (!r.upgrade_token) return { upgrade: { token: "confirm" + nonce, library_id: "lib", from_version: 3, to_version: 4, change_seq: seq } };
        if (r.upgrade_token !== "confirm" + nonce) throw new Error("stale confirmation");
        return { session: "s", library_id: "lib", epoch: "epoch", root: "/root", media: "/media", change_seq: seq };
      }
      if (r.session !== "s") throw new Error("old session");
      if (r.action === "view" || r.action === "focus") return null;
      if (r.action === "stats") return { files: assets.length, assets: assets.length, unassembled: 0, change_seq: seq, pending_changes: !!trial };
      if (r.action === "page") return { seq, items: assets, total: assets.length, offset: 0, review: 0, selected: 0, focus_id: "a1" };
      if (r.action === "preview") return image;
      if (r.action === "trial_list") return trial ? [structuredClone(trial)] : [];
      if (r.action === "trial_open") {
        if (r.plan.seq !== seq || !r.operation_id) throw new Error("wrong version");
        trial = { motion:r.motion, trial_id: "trial", seq: ++seq, state: "open", split: r.plan.split,
          groups: r.plan.groups.map((g,i) => ({ group_id: "g"+i, event_id: "e1",
            members: [...g].reverse(), status: "pending", blocked: false })) };
        return structuredClone(trial);
      }
      if (r.action === "analysis_crop") {
        if (!r.group_id || r.trial_id !== "trial" || r.zoom !== 1) throw new Error("wrong group");
        if (window.failCrop && r.asset_id === "a0") throw new Error("missing decoder");
        if (r.motion && r.asset_id === "a4" && window.shortFrame) return [image,image];
        return r.motion ? [image,image,image] : image;
      }
      if (r.action === "trial_choice") {
        if (r.choice.seq !== seq) throw new Error("stale");
        trial.seq = ++seq;
        if (r.choice.action === "withdraw") trial.state = "withdrawn";
        else {
          trial.groups.find(g => g.group_id === r.choice.group_id).status = r.choice.action;
          if (!trial.groups.some(g => g.status === "pending")) trial.state = "sealed";
        }
        return structuredClone(trial);
      }
      if (r.action === "vision_status") {
        if (!window.delayedOnce) {
          window.delayedOnce = true;
          await new Promise(resolve => { window.resumeStatus = resolve; });
        }
        return config;
      }
      if (r.action === "vision_configure") {
        if (!r.operation_id || r.package !== "t4" || r.cuda !== false) throw new Error("wrong package");
        config = { installed:true, revision:"v1", cuda:r.cuda, cuda_available:true, ort:"1.23.2" };
        return config;
      }
      if (r.action === "vision_disconnect") {
        config = { installed:false };
        return config;
      }
      if (r.action === "trial_comparison") {
        if (r.trial_id !== trial.trial_id || r.seq !== seq || !r.operation_id) throw new Error("wrong comparison");
        if (frozen) return frozen;
        if (!config.installed || r.revision !== "v1") throw new Error("no model");
        trial.seq = ++seq;
        const rate = { hits:1, total:1, event_count:1, event_mean:1 };
        const arm = { hit_at_four:rate, compressed_hit_at_four:{ hits:0,total:0,event_count:0,event_mean:null },
          required_miss_rate:rate, conditional_top1:rate, end_to_end_top1:rate };
        frozen = { current_active:false, semantic_groups:1, fallback_groups:1, baseline:arm,current:arm,quality_pool:arm,explore_last:arm };
        return frozen;
      }
      if (r.action === "trial_report") {
        if (!r.operation_id || trial.split !== "dev" || trial.state !== "sealed") throw new Error("unready trial");
        trial.state = "consumed";
        trial.seq = ++seq;
        const rate = { hits: 1, total: 1, event_count: 1, event_mean: 1 };
        return { details: [{ reference:1, size:2, algorithm:1, algorithm_size:1, overlap:1, split:true, hit:false, required_missed:1 }],
          groups: 2, events: 1, no_qualified: 1, skipped: 0, hit_at_four: rate, compressed_hit_at_four: rate,
          conditional_top1: rate, end_to_end_top1: rate, acceptable_top1: rate, required_miss_rate: rate, false_push_rate: rate };
      }
      throw new Error("unexpected " + r.action);
    }, { shouldMockEvents: true });
  });
  const btn = name => page.getByRole("button", { name, exact: true });
  const run = async name => { await btn(name).click(); await page.locator('.catalog[aria-busy="false"]').waitFor(); };
  const log = action => page.evaluate(action => window.requests.filter(r => r.action === action), action);
  await page.locator(".library").click({ timeout: 45000 });
  await run("选择图库目录"); await run("选择原片目录"); await run("打开图库");
  await page.getByText(/升级图库 v3/).waitFor();
  await page.getByText(/旧排序模型将停用/).waitFor();
  await run("取消升级");
  assert.equal((await log("cancel_upgrade"))[0].upgrade_token, "confirm2");
  assert.equal((await log("view")).length, 0);
  await run("打开图库"); await run("选择原片目录");
  assert.equal(await btn("确认备份索引并升级").count(), 0);
  await run("打开图库"); await run("确认备份索引并升级");
  assert.deepEqual((await log("open")).map(r => r.upgrade_token), [undefined, undefined, undefined, "confirm3"]);
  for (let i=0; i<2; i++) {
    await page.getByLabel("勾选 sample" + 2*i + ".jpg").check();
    await page.getByLabel("勾选 sample" + (2*i+1) + ".jpg").check();
    await run("全组盲评");
    await run("把跨页勾选的 2 项移入新组");
    if (i === 0) await run("去浏览勾选");
  }
  await page.getByLabel("拍摄事件").last().fill("1");
  await run("冻结范围并开始");
  assert.deepEqual((await log("trial_open"))[0].plan.events, [1,1]);
  assert.deepEqual((await log("trial_open"))[0].plan.groups.map(g => g.map(a => a.asset_id)), [["a0","a1"],["a2","a3"]]);
  const panel = page.locator("#catalog-trials");
  await btn("重试全组").waitFor();
  assert.ok(await btn("提交首选").isDisabled());
  assert.ok(await btn("无合格项").isDisabled());
  assert.doesNotMatch(await panel.innerText(), /代表图|sample|\.jpg|评分|模型|候选/);
  await page.evaluate(() => { window.failCrop = false; });
  await run("重试全组");
  await panel.getByRole("radio").first().check();
  await panel.getByRole("checkbox", { name: "可接受" }).last().check();
  await panel.getByRole("checkbox", { name: "必留" }).first().check();
  await run("提交首选");
  const choice = (await log("trial_choice"))[0].choice;
  assert.equal(choice.first, "a1");
  assert.deepEqual(choice.acceptable, ["a0"]);
  assert.deepEqual(choice.required, ["a1"]);
  await run("返回试验列表"); await run("继续盲评");
  await run("无合格项");
  assert.equal(await btn("设置对照模型包").count(), 0);
  await run("计算并冻结报告");
  await page.getByText("端到端首选命中").waitFor();
  await page.getByText("逐组核对漏选").click();
  await page.getByText(/首选落选 · 漏掉必留 1 项/).waitFor();
  assert.equal((await log("vision_status")).length, 0);
  await run("开发集 · 读取或冻结四路对照");
  await page.waitForFunction(() => !!window.resumeStatus);
  await run("浏览照片");
  await page.evaluate(() => window.resumeStatus());
  await run("全组盲评");
  assert.equal((await log("trial_comparison")).length, 0);
  await run("设置对照模型包");
  await panel.getByLabel("下次选包优先 CUDA").uncheck();
  await run("选择离线模型包");
  await panel.getByText(/ORT 1.23.2 · CPU/).waitFor();
  await run("开发集 · 读取或冻结四路对照");
  await page.getByText("末位探索", { exact: true }).waitFor();
  await page.getByText(/语义组 1 · 回退 1 · 冻结时沿用规则/).waitFor();
  await panel.getByText("压缩组入围", { exact: true }).waitFor();
  assert.equal(await panel.getByText("0/0 · —", { exact: true }).count(), 4);
  await run("停用模型包");
  await run("浏览照片");
  await run("全组盲评");
  await run("开发集 · 读取或冻结四路对照");
  await page.getByText("末位探索", { exact: true }).waitFor();
  assert.deepEqual((await log("trial_comparison")).map(r => r.revision), ["v1",null]);
  await run("撤回试验…"); await run("确认撤回");
  assert.equal((await log("trial_choice")).at(-1).choice.action, "withdraw");
  await run("浏览照片");
  for (let i=4; i<13; i++) await page.getByLabel("勾选 sample" + i + ".jpg").check();
  await run("全组盲评"); await run("把跨页勾选的 9 项移入新组");
  await page.getByLabel("动态盲评（封面及两个瞬间）").check();
  await page.evaluate(() => { window.shortFrame = true; });
  await run("冻结范围并开始");
  const firstPage = panel.getByText("第 1 / 2 页 · 已查看 1 页");
  const motionCrops = async () => (await log("analysis_crop")).filter(r => r.motion);
  await firstPage.waitFor();
  assert.equal(await panel.locator(".frame img").count(),24);
  assert.equal((await motionCrops()).length,8);
  assert.ok(await panel.getByRole("radio").first().isDisabled());
  assert.ok(await btn("提交首选").isDisabled());
  assert.ok(await btn("无合格项").isDisabled());
  // The last item's cover and a single frame do not complete the trial.
  await run("下页画面");
  await btn("重试全组").waitFor();
  assert.ok(await btn("提交首选").isDisabled());
  assert.ok(await btn("无合格项").isDisabled());
  await page.evaluate(() => { window.shortFrame = false; });
  await run("重试全组");
  await firstPage.waitFor();
  assert.ok(await btn("无合格项").isDisabled());
  await run("下页画面");
  await panel.getByText("第 2 / 2 页 · 已查看 2 页").waitFor();
  assert.equal(await panel.locator(".frame img").count(),3);
  await panel.getByRole("img",{name:"照片 9 瞬间 2"}).waitFor();
  const loaded = (await motionCrops()).slice(-9);
  assert.deepEqual(loaded.map(r=>r.asset_id),Array.from({length:9},(_,i)=>"a"+(12-i)));
  assert.ok(loaded.every(r => r.member.asset_id === r.asset_id && r.member.asset_rev === 1));
  await panel.getByRole("radio",{name:"照片 9 · 首选"}).check();
  await run("上页画面");
  await panel.getByText("第 1 / 2 页 · 已查看 2 页").waitFor();
  await panel.getByRole("checkbox",{name:"必留"}).first().check();
  await run("下页画面");
  await panel.getByText("第 2 / 2 页 · 已查看 2 页").waitFor();
  assert.ok(await panel.getByRole("radio",{name:"照片 9 · 首选"}).isChecked());
  assert.doesNotMatch(await panel.innerText(), /代表图|sample|\.jpg|评分|模型|候选/);
  await run("提交首选");
  const motionChoice=(await log("trial_choice")).at(-1).choice;
  assert.equal(motionChoice.first,"a4");
  assert.deepEqual(motionChoice.required,["a12"]);
  await panel.getByText("动态偏好已单独封存，不参与封面训练或评分。").waitFor();
  assert.equal(await btn("计算并冻结报告").count(),0);
  // A long group of covers also has a bounded working set. Loading eight
  // out of nine must not authorize a vote or "none" for the complete group.
  await run("浏览照片");
  for (let i=13; i<22; i++) await page.getByLabel("勾选 sample" + i + ".jpg").check();
  await run("全组盲评"); await run("把跨页勾选的 9 项移入新组");
  const staticCrops = async () => (await log("analysis_crop")).filter(r => !r.motion).length;
  const countBefore = await staticCrops();
  await run("冻结范围并开始");
  await firstPage.waitFor();
  assert.equal(await staticCrops() - countBefore, 8);
  assert.equal(await panel.locator(".frame img").count(), 8);
  assert.ok(await panel.getByRole("radio").first().isDisabled());
  assert.ok(await btn("无合格项").isDisabled());
  await run("下页画面");
  await panel.getByText("第 2 / 2 页 · 已查看 2 页").waitFor();
  assert.equal(await panel.locator(".frame img").count(), 1);
  await panel.getByRole("radio", { name: "照片 9 · 首选" }).check();
  await run("提交首选");
  assert.equal((await log("trial_choice")).at(-1).choice.first,"a13");
  for (const name of ["analysis_edit","analyze","suggestions","vision_analyze","decide","publish_plan"]) {
    assert.equal((await log(name)).length, 0);
  }
  assert.deepEqual(errors, []);
  console.log("Upgrade confirmation, neutral full-group trials, resume, failed preview and report passed");
} finally { await browser.close(); }
