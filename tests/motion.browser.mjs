import assert from "node:assert/strict";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 1100, height: 750 } });
const errors = [], videos = [];
page.on("pageerror", e => errors.push(e.message));
page.setDefaultTimeout(10000);
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420", { timeout: 45000 });
  // Generate an actual playable movie entirely inside Chromium, without a fixture file or ffmpeg.
  const movie = await page.evaluate(async () => {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 64;
    const ctx = canvas.getContext("2d");
    const stream = canvas.captureStream(12);
    const recorder = new MediaRecorder(stream, { mimeType: "video/webm;codecs=vp8" });
    const chunks = [];
    recorder.ondataavailable = e => chunks.push(e.data);
    const stopped = new Promise(resolve => { recorder.onstop = resolve; });
    recorder.start();
    for (let n = 0; n < 16; n++) {
      ctx.fillStyle = n % 2 ? "orange" : "purple";
      ctx.fillRect(0, 0, 64, 64);
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    recorder.stop();
    await stopped;
    stream.getTracks().forEach(t => t.stop());
    return Array.from(new Uint8Array(await new Blob(chunks).arrayBuffer()));
  });
  await page.route("http://mtidy-catalog.localhost/**", async route => {
    const token = new URL(route.request().url()).pathname;
    videos.push(token);
    await route.fulfill({ contentType: "video/webm", body: token === "/bad" ? "broken" : Buffer.from(movie) });
  });
  await page.evaluate(async () => {
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    mockConvertFileSrc("windows");
    window.requests = [];
    const assets = [
      ["still", "motion", "sidecar", "raw"], ["embedded", "raw"], ["video"],
      ["still", "motion"], ["photo"], ["raw"], ["sidecar"], ["video", "raw"], ["embedded", "raw", "raw"],
    ].map((roles, i) => ({
      asset_id: "a" + i, asset_rev: i + 1, decision_rev: 6, decision: "keep", rating: 0, favorite: false,
      state: i === 3 ? "needs_review" : "complete", capture_time: "", evidence: "",
      members: roles.map((role, ordinal) => ({ name: role + i, bytes: 42, role, ordinal, file_id: role + i + ordinal, ext: "", owner_ext: "" })),
    }));
    mockIPC(async (cmd, args) => {
      if (cmd !== "catalog_call") throw new Error("Unexpected command " + cmd);
      const r = args.request;
      window.requests.push(structuredClone(r));
      if (r.action === "pick") return { token: "t" + window.requests.length, path: "/test/" + window.requests.length };
      if (r.action === "open") return { session: "s", library_id: "lib", epoch: "ep", root: "/root", media: "/media", change_seq: 0 };
      if (r.action === "stats") return { change_seq: 0, assets: assets.length, files: 17, unassembled: 0, pending_backup: 0, pending_decisions: 0 };
      if (r.action === "view") return null;
      if (r.action === "page") return { seq: 0, items: assets, total: assets.length, selected: 0, review: 1, offset: 0, focus_id: "a0" };
      if (r.action === "focus") return;
      if (r.action === "preview") return document.createElement("canvas").toDataURL();
      if (r.action === "motion_release") return;
      if (r.action === "motion") {
        if (window.mode === "delay") await new Promise(resolve => { window.release = resolve; });
        if (window.mode === "error") throw new Error("test failure");
        return window.mode === "bad" ? "bad" : "token-" + r.asset_id;
      }
      throw new Error("Unexpected action " + r.action);
    }, { shouldMockEvents: true });
  });
  const button = name => page.getByRole("button", { name, exact: true });
  const click = name => button(name).click();
  const motion = () => page.evaluate(() => window.requests.filter(r => r.action === "motion"));
  const mode = value => page.evaluate(v => { window.mode = v; }, value);
  await page.locator(".library").click();
  await click("选择图库目录"); await click("选择原片目录"); await click("打开图库");
  await button("查看大图").waitFor();
  assert.equal(await page.locator(".badges").getByText("动态照片").count(), 1);
  await click("查看大图");
  await page.locator(".stage img").waitFor();
  assert.equal((await motion()).length, 0);
  await click("播放动态照片");
  const video = page.locator(".stage video");
  await button("返回封面").waitFor();
  assert.deepEqual((await motion())[0], { session: "s", action: "motion", asset_id: "a0", asset_rev: 1 });
  assert(await video.evaluate(v => v.videoWidth === 64 && !v.paused && v.controls && v.muted && !v.loop && !v.autoplay));
  await video.press("d");
  assert.equal(await page.evaluate(() => window.requests.some(r => r.action === "decide")), false);
  await video.waitFor({ state: "detached" }); // natural end returns to still
  const released = token => page.waitForFunction(token =>
    window.requests.some(r => r.action === "motion_release" && r.token === token && r.session === "s"), token);
  await released("token-a0");
  await click("下一张"); await mode("delay"); await click("播放动态照片");
  await page.waitForFunction(() => !!window.release);
  await click("下一张"); await page.evaluate(() => window.release());
  await released("token-a1");
  await button("播放视频").waitFor();
  assert.equal(await video.count(), 0);
  assert(!videos.includes("/token-a1"));
  await mode("ok"); await click("播放视频"); await button("返回封面").waitFor();
  await click("下一张");
  await released("token-a2");
  assert.equal(await video.count(), 0);
  assert.equal(await button("播放动态照片").count(), 0); // needs review
  for (let n = 0; n < 5; n++) {
    await click("下一张");
    assert.equal(await page.locator(".stage .motion").count(), 0); // no motion or invalid RAW grouping
  }
  for (let n = 0; n < 7; n++) await click("上一张");
  await mode("error"); await click("播放动态照片"); await page.getByText(/暂时无法读取视频/).waitFor();
  await mode("bad"); await click("播放动态照片"); await page.getByText(/无法播放/).waitFor();
  await released("bad");
  await mode("ok"); await click("播放动态照片"); await click("返回封面");
  assert(videos.includes("/token-a0") && videos.includes("/token-a1") && videos.includes("/token-a2"));
  assert.equal(await video.count(), 0);
  assert.deepEqual(errors, []);
  console.log("Catalog motion playback passed with synthetic video and isolated IPC");
} finally {
  await browser.close();
}
