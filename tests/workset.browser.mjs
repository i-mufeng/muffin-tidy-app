import assert from "node:assert/strict";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(6000);
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420");
  await page.evaluate(async () => {
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    mockConvertFileSrc("linux");
    const photo = {
      id: "P", source_path: "/photos/P.jpg", revision: "100:123:ab", media_type: "img",
      capture_time: "2026-09-29 12:00:00", file_size: 100, live_type: null, video_path: null,
      duration: null, exif_info: {},
    };
    const video = { ...photo, id: "clip", media_type: "vdo", source_path: "/photos/P.mov", revision: "100:456:cd" };
    const pair = {
      ...photo, media_type: "lpo", live_type: "apple", video_path: video.source_path,
      revision: photo.revision + "+" + video.revision, file_size: 200,
    };
    const others = ["Q", "R", "S"].map(id => ({ ...photo, id, source_path: "/photos/" + id + ".jpg" }));
    const scans = [
      [pair], [photo], [video], [pair], [video], [pair],
      [photo, video], [photo], [pair], [photo, video], [pair],
    ];
    let opened = false, generation = 0;
    window.committed = 0;
    window.sent = [];
    mockIPC(async (cmd, args) => {
      if (cmd === "plugin:dialog|open") {
        if (opened) return "/out";
        opened = true;
        return "/photos";
      }
      if (cmd === "scan_directory") {
        const files = [...scans[generation], ...others];
        const warnings = [1, 2, 4, 7].includes(generation) ? ["另一成员已锁定"] : [];
        args.onFiles.onmessage({ files, total: files.length, warnings, done: true });
        return ++generation;
      }
      if (cmd === "commit_scan") { window.committed = args.generation; return; }
      if (cmd === "preload_thumbnails") return;
      if (cmd === "get_thumbnail" || cmd === "get_preview") {
        return "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>');
      }
      if (cmd === "export_files") {
        window.sent.push(args.items.map(f => f.sourcePath));
        return { exported_img: 3, exported_vdo: 0, exported_lpo: 0, copied_files: 3,
          skipped_dedup: 0, skipped_conflict: 0, skipped_error: 0, errors: [], warnings: [], log_path: null };
      }
      throw new Error("Unexpected command " + cmd);
    });
  });

  const holdEnter = async () => {
    for (let i = 0; i < 4; i++) await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");
  };
  const marked = page.locator(".filter-tab").nth(1).locator("b");
  const removed = page.locator(".filter-tab").nth(2).locator("b");
  const refresh = async (generation) => {
    await page.locator(".tb-refresh").click();
    await page.waitForFunction(n => window.committed === n &&
      !document.querySelector(".tb-refresh.active"), generation);
  };
  const exportRetained = async () => {
    await page.locator(".export-btn").click();
    await page.locator(".target-row .btn").click();
    await page.locator(".btn.primary").click();
    await page.locator(".done-title").waitFor();
    assert.deepEqual(await page.evaluate(() => window.sent.at(-1)), ["/photos/Q.jpg", "/photos/R.jpg", "/photos/S.jpg"]);
    await page.keyboard.press("Escape");
    await page.locator(".overlay").waitFor({ state: "detached" });
  };

  await page.locator(".btn-open").click();
  await page.locator(".actions .btn").first().focus();
  await page.keyboard.press("Tab");
  assert.ok(await page.locator(".actions .btn-danger").evaluate(el => el === document.activeElement));
  await holdEnter();
  assert.equal(await removed.innerText(), "1");
  const prevented = await page.evaluate(() => [
    { key: "F5" }, { key: "F5", ctrlKey: true }, { key: "r", ctrlKey: true },
    { key: "R", shiftKey: true, ctrlKey: true }, { key: "r", metaKey: true },
  ].map(init => !document.activeElement.dispatchEvent(new KeyboardEvent("keydown",
    { ...init, bubbles: true, cancelable: true }))));
  assert.ok(prevented.every(Boolean));

  for (const generation of [2, 3, 4]) {
    await refresh(generation);
    assert.equal(await removed.innerText(), "1");
    await exportRetained();
  }

  // Return the pair to the workset, then exclude its video as an independent file.
  await page.keyboard.press("Control+z");
  await refresh(5);
  await page.locator(".thumb-card").first().click();
  await page.keyboard.press("d");
  await refresh(6);
  await exportRetained();

  // A deferred removal is newer than the shared mark. Undo must not roll back
  // the mark through that removal while the clip is missing.
  await page.keyboard.press("Control+z");
  await page.locator(".thumb-card").first().click();
  await page.keyboard.press("Space");
  await refresh(7);
  await page.locator(".thumb-card").nth(1).click();
  await page.keyboard.press("d");
  await refresh(8);
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+z");
  await page.getByText(/刷新后再撤销/).waitFor();
  assert.equal(await marked.innerText(), "1");
  await refresh(9);
  await exportRetained();
  await refresh(10);
  assert.equal(await removed.innerText(), "1");
  await page.keyboard.press("Control+z");
  assert.equal(await removed.innerText(), "0");
  assert.equal(await marked.innerText(), "2");
  await page.keyboard.press("Control+z");
  assert.equal(await marked.innerText(), "0");
  await refresh(11);
  await page.locator(".thumb-card").first().click();
  await page.keyboard.press("d");
  await page.locator(".actions .btn").first().focus();
  await holdEnter();
  assert.equal(await marked.innerText(), "1");
  await page.locator(".thumb-card").first().dblclick();
  await page.locator('.viewer button[aria-label="标记"]').focus();
  await holdEnter();
  assert.equal(await marked.innerText(), "0");
  await page.keyboard.press("Escape");
  await page.locator(".viewer").waitFor({ state: "detached" });
  await page.locator(".thumb-card").first().click();
  await page.keyboard.press("d");
  assert.equal(await removed.innerText(), "2");
  await page.locator(".filter-tab").nth(2).click();
  await page.locator(".btn-restore").focus();
  await holdEnter();
  assert.equal(await removed.innerText(), "1");
  assert.deepEqual(errors, []);
  console.log("PASS: Live Photo split, locked file, regrouped export, reload and held Enter.");
} finally {
  await browser.close();
}
