import { mkdir } from "node:fs/promises";
import { join } from "node:path";

// Optional evidence collected only from the isolated mock IPC sessions.
export async function captureCatalog(page, name) {
  const dir = process.env.MTIDY_CATALOG_REPORT;
  if (!dir) return;
  await mkdir(dir, { recursive: true });
  const saved = page.viewportSize();
  try {
    for (const width of [1280, 760]) {
      await page.setViewportSize({ width, height: 810 });
      await page.locator(".lib-nav").waitFor();
      await page.evaluate(async () => {
        await document.fonts.ready;
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      });
      await page.screenshot({ path: join(dir, name + "-" + width + ".png"), animations: "disabled" });
    }
  } finally {
    if (saved) await page.setViewportSize(saved);
  }
}
