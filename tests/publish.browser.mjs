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
    window.interrupts = [];
    window.mode = "retry";
    window.motionLibrary = () => {
      binding.probe.compatibility.supported = ["photo", "live", "huawei"];
      assets.push({ ...assets[49], asset_id: "a50" });
      ["live", "huawei", "embedded"].forEach((kind, i) => {
        const asset = assets[48 + i];
        const member = (role, ext) => ({
          role, ext, name: kind + "." + ext, file_id: kind + "-" + role, bytes: 123, ordinal: 0, owner_ext: "",
        });
        Object.assign(asset, {
          decision: "select", kind,
          members: kind === "embedded" ? [member("embedded", "jpg")] :
            [member("still", "heic"), member("motion", i === 0 ? "mov" : "mp4")],
        });
        if (kind !== "huawei") asset.members.push(member("raw", "dng"));
      });
      report = null;
      window.mode = "motion";
      window.enableEmbedded = () => binding.probe.compatibility.supported.push("embedded");
    };
    mockIPC(async (cmd, args) => {
      if (cmd === "catalog_cancel") {
        window.interrupts.push(structuredClone(args));
        const attempts = window.interrupts.filter(s => s.operationId === args.operationId).length;
        if (window.lateInterrupt) {
          stop();
          return new Promise((_, reject) => { window.rejectLate = () => reject("该操作未开始或已结束"); });
        }
        if (attempts === 1 || window.alwaysReject) throw new Error("该操作未开始或已结束");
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
        return { seq, items, total: assets.length, selected: assets.length - 48, review: 0, offset, focus_id: items[0].asset_id };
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
        if (window.mode === "motion") {
          for (const c of plan.items) {
            const { kind, members } = assets.find(a => a.asset_id === c.asset_id);
            c.kind = kind;
            c.parts = members.filter(m => m.role !== "raw").map(({ name, ...m }) => ({
              ...m, sha1: "wire", sha256: "local", modified_ms: 10, source_identity: "node",
              ...(kind === "live" ? { publication_cid: "synthetic-pair-id", published_sha256: "copy", original_sha1: "original" } : {}),
              ...(kind === "embedded" && !window.incomplete ? { embedded_motion_sha1: "motion-wire", embedded_motion_sha256: "motion-local" } : {}),
            }));
            if (kind === "live" && window.incomplete) c.parts.pop();
          }
        }
        window.plan = plan;
        if (window.mode === "wrongRevision") plan.items[0].decision_rev++;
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
        if (window.mode === "anotherPlan") return { ...structuredClone(report), plan: { ...plan, plan_id: "unrelated" } };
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
          window.dropPrimary = () => { item.remote_id = null; };
        } else if (window.mode === "wait") {
          await new Promise(resolve => { stop = resolve; window.finishAdvance = resolve; window.started = r.operation_id; });
        } else if (window.mode === "paused") {
          for (const i of report.items) i.next_run = Math.floor(Date.now() / 1000) + 60;
          window.due = () => { for (const i of report.items) i.next_run = 0; };
        } else if (window.mode === "motion") {
          const [live, huawei, embedded] = report.items;
          if (live.state === "queued") {
            Object.assign(live, { state: "video_check", motion_id: "motion-live" });
            for (const i of report.items) i.next_run = Math.floor(Date.now() / 1000) + 600;
            window.due = () => { for (const i of report.items) i.next_run = 0; };
            return structuredClone(report);
          }
          Object.assign(live, { state: "verified", remote_id: "still-live", motion_id: "motion-live", checked_at: 101 });
          Object.assign(huawei, { state: "needs_review", reason: "不能重绑已有视频", motion_id: "motion-conflict" });
          Object.assign(embedded, { state: "verified", remote_id: "still-embedded", motion_id: "motion-embedded", checked_at: 102 });
          window.dropMotionId = () => { delete live.motion_id; };
          window.dropCandidate = () => { embedded.item_id = "missing"; };
        }
        return structuredClone(report);
      }
      if (r.action === "publish_cancel") {
        if (window.holdReceipt) await new Promise(resolve => { window.save = resolve; });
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
  await page.evaluate(() => window.dropPrimary());
  await click("刷新本地记录"); await idle();
  await page.getByText("已核验 0 / 1 组").waitFor();
  await page.getByText("发布回执不完整，请核对").waitFor();
  await field("目标相册").selectOption("mine");
  await field("发布范围").selectOption("page");
  await click("预演发布"); await idle();
  assert.deepEqual((await log("publish_plan")).at(-1).selected.map(a => a.asset_id), ["a48", "a49"]);
  await page.evaluate(() => { window.mode = "wait"; window.holdReceipt = true; });
  await page.getByLabel(/已逐项核对/).check();
  await click("确认并发布");
  await page.waitForFunction(() => window.started);
  // A second click in the same event loop must not replace the first scope.
  await button("撤销此项").evaluateAll(buttons => { buttons[0].click(); buttons[1].click(); });
  await page.waitForFunction(() => !!window.save);
  await page.getByText(/正在撤销所选项/).waitFor();
  assert(await button("整批撤销").evaluateAll(buttons => buttons.length === 2 && buttons.every(b => b.disabled)));
  assert(await button("撤销此项").evaluateAll(buttons => buttons.length > 0 && buttons.every(b => b.disabled)));
  assert(await button("正在撤销…").isDisabled());
  assert(await page.evaluate(() => window.interrupts.length === 2 && window.interrupts.every(
    s => s.session === "session" && s.operationId === window.started && s.itemId === "item0")));
  await page.evaluate(() => { window.holdReceipt = false; window.save(); }); await idle();
  assert(await page.evaluate(() => window.interrupt.operationId === window.started && window.interrupt.itemId === "item0"));
  assert.equal((await log("publish_cancel")).at(-1).item_id, "item0");
  await page.evaluate(() => { window.started = null; window.interrupt = null; });
  await click("刷新本地记录"); await idle();
  await click("继续发布与对账");
  await page.waitForFunction(() => window.started);
  await click("整批撤销"); await idle();
  assert(await page.evaluate(() => window.interrupt.operationId === window.started && window.interrupt.session === "session"));
  assert(await page.evaluate(() => window.interrupts.length === 4 && window.interrupts.slice(2).every(
    s => s.operationId === window.started && s.itemId === undefined)));
  assert.equal((await log("publish_cancel")).at(-1).item_id, undefined);
  assert.equal(await page.getByText("已撤销授权", { exact: true }).count(), 2);
  assert(await button("继续发布与对账").isDisabled());

  // A rejected signal from a completed step cannot interrupt the next step.
  await page.evaluate(() => { window.started = null; window.lateInterrupt = true; });
  await click("预演发布"); await idle();
  await page.getByLabel(/已逐项核对/).check(); await click("确认并发布");
  await page.waitForFunction(() => window.started);
  await button("撤销此项").nth(1).click(); await idle();
  assert.equal((await log("publish_cancel")).at(-1).item_id, "item1");
  await page.evaluate(() => { window.started = null; window.lateInterrupt = false; });
  await click("继续发布与对账"); await page.waitForFunction(() => window.started);
  await page.evaluate(() => window.rejectLate());
  await page.waitForTimeout(150);
  assert.equal(await page.evaluate(() => window.interrupts.length), 5);

  // A permanently unavailable interrupt channel stops retrying. The
  // explicit revocation still gets persisted when advance finally returns.
  await page.evaluate(() => { window.alwaysReject = true; });
  await click("整批撤销");
  await page.getByText(/暂未确认中断/).waitFor({ timeout: 15000 });
  assert(await page.evaluate(() => window.interrupts.length === 65 && window.interrupts.slice(5).every(
    s => s.operationId === window.started && s.itemId === undefined)));
  await page.evaluate(() => { window.alwaysReject = false; window.finishAdvance(); });
  await idle();
  assert.equal((await log("publish_cancel")).at(-1).item_id, undefined);
  assert.equal(await page.getByText("已撤销授权", { exact: true }).count(), 2);
  const calls = (await log("publish_advance")).length;
  await page.evaluate(() => { window.mode = "wrongRevision"; });
  await click("预演发布"); await idle();
  assert.equal(await button("确认并发布").count(), 0);
  await page.getByText(/预演与选定的原件或发布目标不一致/).waitFor();
  await page.evaluate(() => { window.mode = "anotherPlan"; });
  await click("预演发布"); await idle();
  await confirm();
  assert.equal((await log("publish_advance")).length, calls);
  await page.getByText(/发布回执与已确认的计划不一致/).waitFor();
  await click("整批撤销"); await idle();
  await page.evaluate(() => { window.mode = "lost"; });
  await click("预演发布"); await idle();
  await confirm();
  await page.getByText(/确认回执丢失/).waitFor();
  assert.equal((await log("publish_advance")).length, calls);
  assert(await button("继续发布与对账").isEnabled());
  await click("整批撤销"); await idle();
  await click("本地导出"); await click("选择导出目录"); await click("预演导出"); await idle();
  assert.equal((await log("plan_export"))[0].query.seq, await page.evaluate(() => window.seq));
  await page.evaluate(() => window.motionLibrary());
  await click("浏览照片"); await click("清空勾选"); await click("刷新"); await idle();
  await click("发布到 Immich"); await idle();
  const matrix = field("动态照片兼容性");
  assert.equal(await matrix.getByText("已验证", { exact: true }).count(), 2);
  assert.equal(await matrix.getByText("未验证", { exact: true }).count(), 1);
  await field("目标相册").selectOption("mine");
  await click("预演发布"); await idle();
  await page.getByText("当前目标未验证此类型").waitFor();
  assert.equal(await button("确认并发布").count(), 0);
  await page.evaluate(() => { window.enableEmbedded(); window.incomplete = true; });
  await click("刷新本地记录"); await idle();
  await click("预演发布"); await idle();
  await page.getByText(/预演成员与类型不符/).waitFor();
  await page.getByText(/未核实内嵌视频/).waitFor();
  assert.equal(await button("确认并发布").count(), 0);
  await page.evaluate(() => { window.incomplete = false; });
  await click("预演发布"); await idle();
  await page.getByText(/预演清单 · 3 组 · 5 件/).waitFor();
  await page.getByText(/附带的 RAW 和侧车文件留在本地/).waitFor();
  assert.equal(await page.locator("summary").filter({ hasText: ".dng" }).count(), 0);
  await page.getByText(/已有独立视频/).waitFor();
  await page.getByText(/live.mov · 实况视频 · MOV/).waitFor();
  await page.getByText(/huawei.mp4 · 实况视频 · MP4/).waitFor();
  await page.getByText(/2 个文件将使用更换配对标识的发布副本/).waitFor();
  await page.getByLabel(/同意更换发布副本的配对标识/).waitFor();
  const clip = page.locator("details").filter({ hasText: "live.mov" });
  await clip.locator("summary").click();
  assert.equal(await page.getByText("synthetic-pair-id").count(), 0);
  await clip.getByText("发布副本 SHA-256 copy", { exact: true }).waitFor();
  await clip.getByText("原件 SHA-1 original", { exact: true }).waitFor();
  await page.locator("summary").filter({ hasText: "embedded.jpg" }).click();
  await page.getByText("内嵌 MP4 · SHA-256 motion-local").waitFor();
  await confirm();
  await page.getByText("已核验 0 / 3 组").waitFor();
  const pending = page.getByRole("row").filter({ hasText: "核验动态视频" });
  await pending.getByText("视频 · motion-live").waitFor();
  await pending.getByText("静图 · 暂无回执").waitFor();
  assert(await button("继续发布与对账").isDisabled());
  await page.evaluate(() => window.due());
  await click("刷新本地记录"); await idle();
  await click("继续发布与对账"); await idle();
  await page.getByText("已核验 2 / 3 组").waitFor();
  assert.equal(await page.getByText("配对与入册已核验").count(), 2);
  await page.getByText("不能重绑已有视频").waitFor();
  await page.getByText("静图 · 暂无回执").waitFor();
  await page.getByText("视频 · motion-conflict").waitFor();
  await page.getByText("视频 · motion-embedded").waitFor();
  await page.getByText("静图 · still-live").waitFor();
  assert(await button("继续发布与对账").isDisabled());
  await page.evaluate(() => window.dropMotionId());
  await click("刷新本地记录"); await idle();
  await page.getByText("已核验 1 / 3 组").waitFor();
  await page.getByText(/缺少配对回执/).waitFor();
  await page.evaluate(() => window.dropCandidate());
  await click("刷新本地记录"); await idle();
  await page.getByText("已核验 0 / 3 组").waitFor();
  await page.getByText("发布回执不完整，请核对").waitFor();
  assert.deepEqual(errors, []);
  console.log("Immich publication UI passed with isolated IPC fixtures");
} finally {
  await browser.close();
}
