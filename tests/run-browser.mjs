import { spawn } from "node:child_process";
import { readdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const tests = new URL("./", import.meta.url);
const suites = (await readdir(tests)).filter(name => name.endsWith(".browser.mjs")).sort();
if (!suites.length) throw new Error("未找到浏览器测试");

const server = await createServer({
  server: { host: "127.0.0.1", port: 0, strictPort: true, hmr: false },
});
try {
  await server.listen();
  const url = server.resolvedUrls.local[0];
  for (const name of suites) {
    console.log("Running", name);
    await new Promise((resolve, reject) => {
      const child = spawn(process.execPath, [fileURLToPath(new URL(name, tests))], {
        env: { ...process.env, TIDY_URL: url },
        stdio: "inherit",
        timeout: 120_000,
      });
      child.once("error", reject);
      child.once("exit", (code, signal) => {
        if (code === 0) resolve();
        else reject(new Error(name + " failed (" + (signal || code) + ")"));
      });
    });
  }
} finally {
  await server.close();
}
