const assert = require("node:assert/strict");
const path = require("node:path");
const { app, nativeImage, Tray } = require("electron");
const { createQuotaIconRenderer } = require("../src/mac-tray-quota");

async function validate() {
  if (process.platform !== "darwin") return;
  app.setActivationPolicy("accessory");
  const logo = nativeImage.createFromPath(path.resolve(__dirname, "../src/ui/assets/codex-trayTemplate.png"));
  logo.setTemplateImage(true);
  const render = createQuotaIconRenderer(nativeImage, logo);
  assert.equal(render(null, null), logo);
  for (const percent of [null, ...Array.from({ length: 101 }, (_, i) => i)]) {
    const icon = render(percent, percent === null ? 100 : 100 - percent);
    assert.deepEqual(icon.getSize(), { width: 60, height: 20 });
    assert.deepEqual(icon.getScaleFactors(), [1, 2]);
    assert.ok(icon.isTemplateImage());
    for (const scaleFactor of [1, 2]) {
      const width = 60 * scaleFactor;
      const pixels = icon.toBitmap({ scaleFactor });
      assert.equal(pixels.length, width * 20 * scaleFactor * 4);
      for (const row of [0, 1]) {
        const rows = [];
        for (let y = 0; y < 10 * scaleFactor; y++) {
          const start = (row * 10 * scaleFactor + y) * width;
          // Check the value separately so a visible label cannot mask a missing number.
          const visible = pixels.subarray((start + 36 * scaleFactor) * 4, (start + width) * 4)
            .some((byte, index) => index % 4 === 3 && byte > 0);
          if (visible) rows.push(y);
        }
        assert.ok(rows.length >= scaleFactor, "remaining percentage or placeholder is visible");
        assert.ok(rows[0] >= scaleFactor && rows.at(-1) < 9 * scaleFactor, "each row retains vertical padding");
      }
    }
  }
  const tray = new Tray(render(92, 37));
  try {
    await new Promise(resolve => setTimeout(resolve, 200));
    const { width, height } = tray.getBounds();
    assert.ok(width >= 60 && height >= 20, `native status item must fit the image: ${width}x${height}`);
    console.log(`Quota text fits both 10pt rows at 1x/2x; native status item is ${width}x${height}pt.`);
  } finally {
    tray.destroy();
  }
}
app.whenReady().then(validate).then(() => app.quit()).catch(error => { console.error(error); app.exit(1); });
