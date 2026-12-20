import assert from "node:assert/strict";
import { join } from "node:path";
import { tmpdir } from "node:os";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({ headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(4500);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420");
  await page.evaluate(async () => {
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const files = Array.from({ length: 4 }, (_, i) => ({
      id: String(i), source_path: "C:\\Photos\\IMG_" + i + ".jpg", revision: "v" + i,
      media_type: "img", capture_time: "2026-09-29 12:00:00", file_size: 1024,
      live_type: null, video_path: null, duration: null, exif_info: {},
    }));
    mockConvertFileSrc("windows");
    const uri = window.__TAURI_INTERNALS__.convertFileSrc("D:\\猫 1.mov", "mtidy-video");
    if (uri !== "http://mtidy-video.localhost/" + encodeURIComponent("D:\\猫 1.mov")) throw Error(uri);
    mockConvertFileSrc("linux");
    const linux = window.__TAURI_INTERNALS__.convertFileSrc("/tmp/猫 1.jpg", "mtidy-mphoto");
    if (linux !== "mtidy-mphoto://localhost/" + encodeURIComponent("/tmp/猫 1.jpg")) throw Error(linux);
    mockConvertFileSrc("windows");
    let open = 0;
    window.exported = [];
    mockIPC(async (cmd, args) => {
      if (cmd === "plugin:dialog|open") return open++ ? "D:\\Out" : "C:\\Photos";
      if (cmd === "scan_directory") {
        args.onFiles.onmessage({ files, total: files.length, done: true, warnings: ["无法读取损坏的文件"] });
        return 17;
      }
      if (cmd === "commit_scan" && args.generation === 17) return;
      if (cmd === "preload_thumbnails") return;
      if (cmd === "get_thumbnail" || cmd === "get_preview") {
        if (args.path.endsWith("IMG_3.jpg")) throw new Error("测试文件无法解码");
        return "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="240" height="180"><rect width="240" height="180" fill="#8bb8b8"/><circle cx="65" cy="50" r="24" fill="#ffe6ae"/><path d="M0 100L90 140L190 70L240 90V180H0" fill="#295853"/></svg>');
      }
      if (cmd === "export_files") {
        window.exported.push(args.items);
        return {
          exported_img: 0, exported_vdo: 0, exported_lpo: 0, copied_files: 0,
          skipped_dedup: 0, skipped_conflict: 0, skipped_error: 1, errors: ["文件已更改"],
          warnings: ["目标目录空间不足"], log_path: null,
        };
      }
      throw new Error("Unexpected IPC " + cmd);
    });
  });

  const card = page.locator(".thumb-card");
  const filter = page.locator(".filter-tab");
  const key = (value) => page.keyboard.press(value);
  await page.locator(".btn-open").click();
  await card.last().locator(".thumb-error").waitFor();
  await card.last().dblclick();
  await page.locator(".viewer .preview-error").waitFor();
  await page.locator(".preview-panel .preview-error").waitFor();
  await key("ArrowLeft");
  await page.locator(".viewer .layer.full.ready").waitFor();
  assert.equal(await page.locator(".preview-error").count(), 0);
  await key("Escape");
  await page.locator(".viewer").waitFor({ state: "detached" });
  await card.first().click();
  await key("Space");
  await filter.nth(1).click();
  await page.waitForFunction(() => document.querySelectorAll(".thumb-card").length === 1);
  await page.locator(".ctl.help").click();
  await key("d");
  await key("e");
  assert.equal(await card.count(), 1);
  assert.equal(await page.locator(".seg-btn").count(), 0);
  await key("Escape");
  await key("e");
  assert.match(await page.locator(".seg-btn.on").innerText(), /仅已标记/);
  await page.locator(".target-row .btn").click();
  // A leaving dialog is still in the DOM. Neither click may launch native work.
  const primary = page.locator(".btn.primary");
  await primary.hover();
  const bounds = await primary.boundingBox();
  assert.ok(bounds);
  await key("Escape");
  await page.mouse.click(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  await page.locator(".overlay").waitFor({ state: "detached" });
  assert.deepEqual(await page.evaluate(() => window.exported), []);
  await key("e");
  await primary.click();
  assert.match(await page.locator(".done-title").innerText(), /有失败项/);
  assert.deepEqual(await page.evaluate(() => window.exported.map(batch => batch.map(f => f.revision))), [["v0"]]);
  await page.locator(".errbox").last().locator("summary").click();
  await page.getByText("目标目录空间不足").waitFor();
  await page.screenshot({ path: join(tmpdir(), "tidy-workspace-export.png"), animations: "disabled" });
  await key("Escape");
  await card.first().dblclick();
  await page.locator(".viewer").waitFor();
  await key("Space");
  await page.locator(".viewer").waitFor({ state: "detached" });
  await key("Control+z");
  await card.first().click();
  await key("d");
  await filter.nth(2).click();
  await key("e");
  assert.equal(await page.locator(".seg-btn").count(), 0);
  await card.first().dblclick();
  await page.locator(".viewer").waitFor();
  await key("Space");
  await page.locator(".viewer").waitFor({ state: "detached" });
  await filter.nth(1).click();
  await card.first().waitFor();
  await filter.nth(0).click();
  await card.first().click();
  await page.locator(".actions .btn-danger").click();
  await key("ArrowRight");
  await key("Space");
  assert.equal(await filter.nth(2).locator("b").innerText(), "1");
  assert.equal(await filter.nth(1).locator("b").innerText(), "1");
  await filter.nth(1).click();
  await key("ArrowRight");
  await key("Space");
  assert.equal(await filter.nth(1).locator("b").innerText(), "0");
  await filter.nth(0).click();
  await key("Space");
  assert.equal(await filter.nth(1).locator("b").innerText(), "1");
  await key("d");
  await key("d");
  await key("d");
  await page.getByText("已从工程移除全部媒体").waitFor();
  await page.getByText("查看已移除").click();
  await page.waitForFunction(() => document.querySelectorAll(".thumb-card").length === 4);
  await key("Space");
  await page.waitForFunction(() => document.querySelectorAll(".thumb-card").length === 3);
  assert.deepEqual(errors, []);
  console.log("Workspace filters, viewer, shortcuts, revision export and partial failure passed.");
} finally {
  await browser.close();
}
