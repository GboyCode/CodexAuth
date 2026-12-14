const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

function validateIco(filename) {
  const bytes = fs.readFileSync(filename);
  assert.equal(bytes.readUInt16LE(0), 0);
  assert.equal(bytes.readUInt16LE(2), 1);
  assert.equal(bytes.readUInt16LE(4), 7, "all supported icon sizes must be present");
  const dimensions = [];
  for (let index = 0; index < 7; index++) {
    const entry = 6 + index * 16;
    const size = bytes[entry] || 256;
    assert.equal(bytes[entry + 1] || 256, size, "icon must be square");
    dimensions.push(size);
    const length = bytes.readUInt32LE(entry + 8), offset = bytes.readUInt32LE(entry + 12);
    assert.ok(offset >= 118 && offset + length <= bytes.length, "complete icon frame");
    const dib = bytes.subarray(offset, offset + length);
    assert.equal(dib.readUInt32LE(0), 40);
    assert.equal(dib.readInt32LE(4), size);
    assert.equal(dib.readInt32LE(8), size * 2);
    assert.equal(dib.readUInt16LE(14), 32);
    assert.equal(length, 40 + size * size * 4 + Math.ceil(size / 32) * 4 * size);
    // Packaging must use the same neutral graphite palette as the desktop UI.
    for (let pixel = 40; pixel < 40 + size * size * 4; pixel += 4) {
      if (dib[pixel + 3] < 64) continue;
      const channels = [dib[pixel], dib[pixel + 1], dib[pixel + 2]];
      assert.ok(Math.max(...channels) - Math.min(...channels) <= 12,
        `${path.basename(filename)} ${size}px: colored pixels in monochrome icon`);
    }
    // Check the obsidian background, dark interior and silver-white line-art strokes.
    const sample = (x, y) => dib[40 + ((size - 1 - Math.floor(size * y)) * size + Math.floor(size * x)) * 4 + 1];
    const peak = (x0, y0, x1, y1) => {
      let max = 0;
      for (let y = Math.floor(size * y0); y <= Math.min(size - 1, Math.floor(size * y1)); y++) {
        for (let x = Math.floor(size * x0); x <= Math.min(size - 1, Math.floor(size * x1)); x++) {
          max = Math.max(max, dib[40 + ((size - 1 - y) * size + x) * 4 + 1]);
        }
      }
      return max;
    };
    assert.ok(sample(.14, .22) < 70 && sample(.46, .56) < 70, `${size}px: missing dark obsidian background`);
    const strokeFloor = size < 32 ? 100 : 150;
    assert.ok(peak(.50, .18, .72, .27) > strokeFloor && peak(.34, .80, .54, .88) > strokeFloor,
      `${size}px: missing silver gradient capybara outline`);
    assert.ok(peak(.43, .29, .58, .38) > strokeFloor && peak(.64, .50, .84, .59) > strokeFloor,
      `${size}px: lost eye or smile stroke`);
  }
  assert.deepEqual(dimensions.sort((left, right) => left - right), [16, 24, 32, 48, 64, 128, 256]);
}

function validateAssets(directory) {
  const png = fs.readFileSync(path.join(directory, "codex-color.png"));
  assert.equal(png.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  assert.equal(png.readUInt32BE(16), 1024);
  assert.equal(png.readUInt32BE(20), 1024);
  for (const name of ["codex-color.ico", "codex-color-tray.ico"]) validateIco(path.join(directory, name));
}

module.exports = { validateIco, validateAssets };
if (require.main === module) {
  validateAssets(path.resolve(__dirname, "../src/ui/assets"));
  console.log("Icon assets passed: 1024px PNG, all 7 ICO sizes, monochrome palette, complete frames and capybara profile.");
}
