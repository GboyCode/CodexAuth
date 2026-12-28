const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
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
    const maskStart = 40 + size * size * 4;
    const maskStride = Math.ceil(size / 32) * 4;
    assert.equal(length, maskStart + maskStride * size);
    const pixels = dib.subarray(40, maskStart);
    validateFrame(path.basename(filename), size, pixels, true);
    // Windows also uses a 1-bit transparency mask, padded to 32 bits per row.
    for (let y = 0; y < size; y++) {
      for (let x = 0; x < size; x++) {
        const byte = dib[maskStart + y * maskStride + (x >> 3)];
        const transparent = Boolean(byte & (0x80 >> (x % 8)));
        assert.equal(transparent, pixels[(y * size + x) * 4 + 3] < 128,
          `${path.basename(filename)} ${size}px: incorrect transparency mask at ${x},${y}`);
      }
    }
  }
  assert.deepEqual(dimensions.sort((left, right) => left - right), [16, 24, 32, 48, 64, 128, 256]);
}

function validateFrame(name, size, pixels, bottomUp) {
  assert.equal(pixels.length, size * size * 4, `${name}: incomplete frame`);
  let opaque = 0;
  // Packaging must use the same neutral graphite palette as the desktop UI.
  for (let pixel = 0; pixel < pixels.length; pixel += 4) {
    if (pixels[pixel + 3] >= 240) opaque++;
    if (pixels[pixel + 3] < 64) continue;
    const channels = [pixels[pixel], pixels[pixel + 1], pixels[pixel + 2]];
    assert.ok(Math.max(...channels) - Math.min(...channels) <= 12,
      `${name} ${size}px: colored pixels in monochrome icon`);
  }
  assert.ok(opaque >= size * size * 0.7, `${name} ${size}px: missing opaque background`);
  for (const corner of [0, size - 1, size * (size - 1), size * size - 1]) {
    assert.ok(pixels[corner * 4 + 3] < 64, `${name} ${size}px: missing transparent corner`);
  }
  // Invisible pixels may retain RGB data. Only visible strokes count.
  const green = (x, y) => {
    const offset = ((bottomUp ? size - 1 - y : y) * size + x) * 4;
    return pixels[offset + 1] * pixels[offset + 3] / 255;
  };
  const sample = (x, y) => green(Math.floor(size * x), Math.floor(size * y));
  const peak = (x0, y0, x1, y1) => {
    let max = 0;
    for (let y = Math.floor(size * y0); y <= Math.min(size - 1, Math.floor(size * y1)); y++) {
      for (let x = Math.floor(size * x0); x <= Math.min(size - 1, Math.floor(size * x1)); x++) {
        max = Math.max(max, green(x, y));
      }
    }
    return max;
  };
  assert.ok(sample(.14, .22) < 70 && sample(.46, .56) < 70, `${name} ${size}px: missing dark obsidian background`);
  const strokeFloor = size < 32 ? 100 : 150;
  assert.ok(peak(.50, .18, .72, .27) > strokeFloor && peak(.34, .80, .54, .88) > strokeFloor,
    `${name} ${size}px: missing silver gradient capybara outline`);
  assert.ok(peak(.43, .29, .58, .38) > strokeFloor && peak(.64, .50, .84, .59) > strokeFloor,
    `${name} ${size}px: lost eye or smile stroke`);
}

function validateMacImage(filename, size, temp) {
  const name = path.basename(filename);
  const output = path.join(temp, `${name}.bmp`);
  execFileSync("sips", ["-s", "format", "bmp", filename, "--out", output]);
  const bmp = fs.readFileSync(output);
  const height = bmp.readInt32LE(22);
  assert.equal(bmp.readInt32LE(18), size, name);
  assert.equal(Math.abs(height), size, name);
  assert.equal(bmp.readUInt16LE(28), 32, name);
  validateFrame(name, size, bmp.subarray(bmp.readUInt32LE(10)), height > 0);
}

function validateIcns(filename, sourcePng) {
  // macOS can display noise for small icons even when the embedded PNGs decode correctly.
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "capyswitch-icon-"));
  try {
    if (sourcePng) validateMacImage(sourcePng, 1024, temp);
    const iconset = path.join(temp, "icon.iconset");
    execFileSync("iconutil", ["-c", "iconset", filename, "-o", iconset]);
    for (const points of [16, 32, 128, 256, 512]) {
      for (const scale of [1, 2]) {
        const name = `icon_${points}x${points}${scale === 2 ? "@2x" : ""}.png`;
        validateMacImage(path.join(iconset, name), points * scale, temp);
      }
    }
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
}

function validateAssets(directory) {
  const png = fs.readFileSync(path.join(directory, "codex-color.png"));
  assert.equal(png.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  assert.equal(png.readUInt32BE(16), 1024);
  assert.equal(png.readUInt32BE(20), 1024);
  for (const name of ["codex-color.ico", "codex-color-tray.ico"]) validateIco(path.join(directory, name));
}

module.exports = { validateIco, validateIcns, validateAssets };
if (require.main === module) {
  const assets = path.resolve(__dirname, "../src/ui/assets");
  validateAssets(assets);
  if (process.platform === "darwin") {
    validateIcns(path.resolve(__dirname, "../src-tauri/icons/icon.icns"), path.join(assets, "codex-color.png"));
    console.log("macOS icon passed: all 10 ICNS frames decoded with iconutil.");
  }
  console.log("Icon assets passed: 1024px PNG, all 7 ICO sizes, monochrome palette, complete frames and capybara profile.");
}
