// Run with Electron on macOS to regenerate the checked-in template images.
const fs = require("node:fs/promises");
const path = require("node:path");
const { app, BrowserWindow } = require("electron");

const assets = path.resolve(__dirname, "../src/ui/assets");

async function generate() {
  const win = new BrowserWindow({ show: false, webPreferences: { sandbox: true } });
  try {
    await win.loadURL("about:blank");
    for (const scale of [1, 2]) {
      const suffix = scale === 2 ? "@2x" : "";
      const logo = await fs.readFile(path.join(assets, `codex-trayTemplate${suffix}.png`));
      const png = await win.webContents.executeJavaScript(`(async () => {
        const scale = ${scale};
        const logo = new Image();
        logo.src = "data:image/png;base64,${logo.toString("base64")}";
        await logo.decode();
        const canvas = document.createElement("canvas");
        canvas.width = 60 * scale;
        canvas.height = 102 * 20 * scale;
        const ctx = canvas.getContext("2d");
        ctx.scale(scale, scale);
        ctx.font = "600 9px system-ui";
        for (let i = 0; i <= 101; i++) {
          const top = i * 20;
          ctx.drawImage(logo, 0, top, 20, 20);
          for (const [row, label] of ["5h", "7d"].entries()) {
            const baseline = top + row * 10 + 8;
            ctx.textAlign = "left";
            ctx.fillText(label, 23, baseline);
            ctx.textAlign = "right";
            ctx.fillText(i === 101 ? "—" : i + "%", 59, baseline);
          }
        }
        return canvas.toDataURL("image/png").split(",")[1];
      })()`);
      await fs.writeFile(path.join(assets, `quota-rows${suffix}.png`), Buffer.from(png, "base64"));
    }
  } finally {
    win.destroy();
  }
}
app.whenReady().then(generate).then(() => app.quit()).catch(error => { console.error(error); app.exit(1); });
