import assert from "node:assert/strict";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 970, height: 740 } });
const errors = [];
page.on("pageerror", error => errors.push(error.message));
page.on("request", request => {
  const url = new URL(request.url());
  if (["http:", "https:"].includes(url.protocol) && !["localhost","127.0.0.1"].includes(url.hostname)) errors.push(url.origin);
});
page.setDefaultTimeout(12000);
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420", { timeout: 45000 });
  await page.evaluate(async () => {
    const { mockIPC } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const calls = window.requests = [];
    const ready = window.ready = { events:100, pairs:500, need_events:0, need_pairs:0, missing_pairs:0 };
    const s = window.modelState = {
      seq:5, source:"s03", paused:false, dev_groups:0,
      training:{ events:15, pairs:40, need_events:15, need_pairs:60, missing_pairs:0 },
      test_events:30, test_groups:102, compressed_groups:99, compressed_events:29,
      candidate:null, active:null,
    };
    const report = (eligible=false) => {
      const rate = { hits:106, total:108, event_mean:0.98, event_count:30 };
      const interval = { gain:0.08, lower:0.04, upper:0.12, events:30 };
      const metrics = { groups:110, events:30, skipped:0, no_qualified:2, all_required_missed:0, unavoidable_required_misses:0,
        unscored:0, split:0, merged:0, missing:0, hit_at_four:rate, compressed_hit_at_four:rate, end_to_end_top1:rate,
        conditional_top1:rate, required_miss_rate:rate, acceptable_top1:rate, false_push_rate:rate, unavailable_rate:rate,
        fallback_rate:{ hits:0,total:0,event_mean:null,event_count:0 } };
      const personal = { ...metrics, details:[
        {reference:1,algorithm:1,required_missed:0,hit:false},
        {reference:2,algorithm:null,required_missed:0,asset_id:"private-photo-id"},
        {reference:3,algorithm:2,required_missed:1,merged:true,all_required_missed:true},
        {reference:4,algorithm:2,required_missed:0,split:true,none_shortlisted:true},
        {reference:5,algorithm:3,required_missed:2},
      ] };
      return { fixed:metrics, current:metrics, personal, paired:interval, coverage:interval, vs_fixed:interval,
        coverage_vs_fixed:interval, missing_groups:0, missing_events:0, missing_compressed_groups:0, missing_compressed_events:0,
        eligible, reasons:eligible ? [] : ["必留漏选增加"] };
    };
    let nonce = 0;
    mockIPC(async (cmd, args) => {
      if (cmd === "catalog_cancel") {
        if (args.session === "s" && window.pending === args.operationId) {
          window.cancelled = args.operationId;
          window.release();
        }
        return;
      }
      if (cmd !== "catalog_call") throw new Error(cmd);
      const r = args.request;
      calls.push(structuredClone(r));
      if (r.action === "pick") return { token:"t"+ ++nonce, path:"/pick/"+nonce };
      if (r.action === "open") return { session:"s", library_id:"lib", epoch:"epoch", root:"/root", media:"/media", change_seq:s.seq };
      if (r.session !== "s") throw new Error("会话不匹配");
      if (r.action === "view" || r.action === "focus") return null;
      if (r.action === "stats") return { files:0, assets:0, unassembled:0, change_seq:s.seq };
      if (r.action === "page") return { seq:s.seq, items:[], total:0, offset:0, review:0, selected:0, focus_id:null };
      if (r.action === "vision_status") return { installed:!!window.pack, revision:"pack1" };
      if (r.action === "trial_list") return [];
      if (r.action === "preference_status") return structuredClone(s);
      if (!r.operation_id || r.seq !== s.seq) throw new Error("过期请求");
      const validate = run => {
        if (run?.model_key !== r.model_key || run?.report_digest !== r.report_digest) throw new Error("摘要错误");
      };
      switch (r.action) {
        case "preference_fit": {
          if (r.revision !== (r.branch==="semantic" || s.source==="semantic" ? "pack1" : null)) throw new Error("错误模型包");
          const candidate = { current:true, model_key:r.branch+s.seq, branch:r.branch, report_digest:"dev"+s.seq,
            stats:ready, lambda:0.1, dev_error:0.2, dev_missing:2, dev:report(), test:null, baseline:s.source,
            eligible:false, update_available:false, reason:null };
          if (window.delay) {
            window.pending = r.operation_id;
            await new Promise(resolve => { window.release = resolve; });
            return { ...s, candidate };
          }
          s.candidate = candidate;
          break;
        }
        case "preference_test":
          validate(s.candidate);
          if (!r.real_events || s.candidate.test || r.revision !== (s.candidate.branch==="semantic" || s.source==="semantic" ? "pack1" : null)) throw new Error("测试不合规");
          Object.assign(s.candidate, { report_digest:"final"+s.seq, test:report(window.pass), eligible:!!window.pass });
          s.compressed_groups = s.compressed_events = s.test_groups = s.test_events = 0;
          break;
        case "preference_activate":
          validate(s.candidate);
          if (!s.candidate.eligible || !s.candidate.test?.eligible) throw new Error("未通过验收");
          s.active = s.candidate;
          s.candidate = null;
          s.source = s.active.branch;
          break;
        case "preference_rollback":
          validate(s.active);
          s.active = null;
          s.source = "fixed";
          if (s.candidate) s.candidate.current = false;
          break;
        case "preference_forget":
          s.active = s.candidate = null;
          s.source = "fixed";
          s.training = { events:0, pairs:0, need_events:30, need_pairs:100, missing_pairs:0 };
          s.dev_groups = 0;
          break;
        default: throw new Error("请求错误 "+r.action);
      }
      s.seq++;
      return structuredClone(s);
    }, { shouldMockEvents:true });
  });
  const btn = name => page.getByRole("button", { name, exact:true });
  const click = async name => { await btn(name).click(); await page.locator('.catalog[aria-busy="false"]').waitFor(); };
  const log = action => page.evaluate(action => window.requests.filter(r => r.action === action), action);
  const twice = name => btn(name).evaluate(b => { b.click(); b.click(); });
  const check = page.getByLabel(/确认这些是真实的独立留出事件/);
  const fit = async () => { await click("训练新候选…"); await click("确认在本机训练"); };
  const ready = async () => {
    await page.evaluate(() => Object.assign(window.modelState, { test_events:30, test_groups:108, compressed_events:30, compressed_groups:100 }));
    await click("刷新训练状态");
  };
  await page.locator(".library").click({ timeout:45000 });
  for (const action of ["选择图库目录","选择原片目录","打开图库","全组盲评","查看训练条件"]) await click(action);
  await page.getByText(/还差 15 个独立事件、60 对/).waitFor();
  assert.ok(await btn("训练新候选…").isDisabled());
  await page.evaluate(() => Object.assign(window.modelState, {
    dev_groups:12, training:{ events:0, pairs:0, missing_pairs:100, need_events:30, need_pairs:100 },
  }));
  await click("刷新训练状态");
  await fit();
  await page.getByText("候选 · 技术修正", { exact:true }).waitFor();
  const cases = page.getByRole("region",{name:"开发集 · 参数选择"}).locator("details");
  assert.equal(await cases.locator("table").isVisible(),false);
  await cases.getByText("核对必留遗漏与全组漏失 · 4 条匿名记录").click();
  await cases.getByText("全组漏失", {exact:true}).waitFor();
  await cases.getByText("1 项 · 必留均落选", {exact:true}).waitFor();
  await cases.getByText("全组均未入围 · 拆组", {exact:true}).waitFor();
  assert.equal(await cases.getByText("第 1 组", {exact:true}).count(),0);
  assert.doesNotMatch(await cases.innerHTML(),/private-photo-id/);
  await page.getByText(/还差 1 个独立事件、1 组/).waitFor();
  assert.ok(await btn("准备最终测试…").isDisabled());
  assert.equal((await log("vision_status")).length,0);
  await ready();
  await click("准备最终测试…");
  assert.ok(await btn("确认使用一次性测试集").isDisabled());
  await check.check();
  await click("取消");
  assert.equal((await log("preference_test")).length,0);
  await click("准备最终测试…");
  assert.equal(await check.isChecked(), false);
  await check.check();
  await twice("确认使用一次性测试集");
  await page.getByText("必留漏选增加").waitFor();
  assert.equal((await log("preference_test")).length,1);
  assert.equal(await btn("准备最终测试…").count(),0);
  assert.ok(await btn("启用本次候选…").isDisabled());
  await page.evaluate(() => { window.modelState.training = window.ready; window.pass = true; });
  await ready();
  await page.getByLabel("训练方式").selectOption("semantic");
  await fit();
  await page.getByText(/请先选择同版离线语义模型包/).waitFor();
  assert.equal((await log("preference_fit")).length,1);
  await page.evaluate(() => { window.pack = true; });
  await fit();
  await page.getByText("候选 · 技术与语义", { exact:true }).waitFor();
  await click("准备最终测试…");await check.check();
  await click("确认使用一次性测试集");
  await page.getByText("可手动启用", { exact:true }).waitFor();
  assert.equal((await log("preference_activate")).length,0);
  assert.equal((await log("preference_test")).at(-1).revision,"pack1");
  await click("启用本次候选…");
  await twice("确认启用本次报告");
  await page.getByText("当前排序 · 技术与语义", { exact:true }).waitFor();
  assert.equal((await log("preference_activate")).length,1);
  assert.match((await log("preference_activate"))[0].report_digest,/^final/);
  await page.getByLabel("训练方式").selectOption("technical");
  await page.evaluate(() => { window.delay = true; });
  await fit();
  await page.waitForFunction(() => window.pending);
  await click("浏览照片");
  await page.waitForFunction(() => window.cancelled);
  await click("个人审美");
  assert.equal(await btn("准备最终测试…").count(),0);
  await page.evaluate(() => { window.delay = false; });
  await fit();
  await page.getByText("候选 · 技术修正", { exact:true }).waitFor();
  await page.getByText("当前排序 · 技术与语义", { exact:true }).waitFor();
  await click("回到固定规则…");await click("确认回到固定规则");
  await page.getByText("当前排序 · 固定规则", { exact:true }).waitFor();
  await ready();
  await page.getByText("对照已变化").waitFor();
  assert.ok(await btn("准备最终测试…").isDisabled());
  assert.equal((await log("preference_rollback"))[0].model_key,(await log("preference_activate"))[0].model_key);
  await click("忘记我的偏好…");await click("取消");
  assert.equal((await log("preference_forget")).length,0);
  await click("忘记我的偏好…");await click("确认忘记两代偏好");
  await page.getByText(/还差 30 个独立事件、100 对/).waitFor();
  assert.equal(await btn("准备最终测试…").count(),0);
  const actions = await page.evaluate(() => window.requests.map(r => r.action));
  assert.equal(actions.some(a => /^(review_|publish|decide|suggestions|analyze|analysis_|trial_choice|vision_analyze)/.test(a)), false);
  assert.deepEqual(errors, []);
  console.log("Local personal training, locked test cohorts, explicit activation, cancellation and rollback passed");
} finally { await browser.close(); }
