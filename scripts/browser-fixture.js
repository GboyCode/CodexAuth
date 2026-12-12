const { chromium } = require("playwright");
const path = require("node:path");
const fs = require("node:fs");

// One isolated browser profile per test. Serve ES modules and localStorage
// under a stable origin, without loading the native app or the user's data.
async function fixture(width, height, init) {
  const channel = process.env.PLAYWRIGHT_CHANNEL ||
    (fs.existsSync(chromium.executablePath()) ? "chromium" : "chrome");
  const browser = await chromium.launch({ channel });
  try {
    const page = await browser.newPage({ viewport: { width, height } });
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    page.on("console", msg => { if (msg.type() === "error") errors.push(msg.text()); });
    if (init) {
      const root = path.resolve(__dirname, "../src/ui");
      await page.route("**/*", async route => {
        const url = new URL(route.request().url());
        const file = path.resolve(root, "." + decodeURIComponent(url.pathname));
        if (url.origin !== "https://ui.test" || !file.startsWith(root + path.sep)) return route.abort();
        if (url.pathname === "/favicon.ico") return route.fulfill({ status: 204 });
        return route.fulfill({ path: file, contentType: file.endsWith(".mjs") ? "text/javascript" : undefined });
      });
      await page.addInitScript({ content: init });
    } else {
      await page.emulateMedia({ reducedMotion: "reduce" });
    }
    return { page, errors, close: () => browser.close() };
  } catch (error) {
    await browser.close();
    throw error;
  }
}
module.exports = { fixture };
