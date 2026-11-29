const path = require("node:path");

function remainingQuota(window, now = Date.now()) {
  const used = window?.usedPercent;
  if (!Number.isFinite(used) || used < 0 || used > 100) return null;
  if (window.resetsAt > 0 && window.resetsAt * 1000 <= now) return null;
  return Math.round(100 - used);
}

// Each 20pt tile contains the same percentage on both rows. Copy one half
// from each tile so AppKit receives one image with a fixed logical height.
function createQuotaIconRenderer(nativeImage, logo) {
  const atlas = nativeImage.createFromPath(path.join(__dirname, "ui/assets/quota-rows.png"));
  const scales = [1, 2].map(scaleFactor => ({
    scaleFactor,
    bitmap: atlas.toBitmap({ scaleFactor }),
    width: atlas.getSize().width * scaleFactor,
    height: 20 * scaleFactor,
  }));
  return (session, weekly) => {
    if (session === null && weekly === null) return logo;
    const image = nativeImage.createEmpty();
    for (const { scaleFactor, bitmap, width, height } of scales) {
      const tileBytes = width * height * 4;
      const half = tileBytes / 2;
      const upper = (session ?? 101) * tileBytes;
      const lower = (weekly ?? 101) * tileBytes + half;
      const buffer = Buffer.concat([bitmap.subarray(upper, upper + half), bitmap.subarray(lower, lower + half)]);
      image.addRepresentation({ scaleFactor, width, height, buffer });
    }
    image.setTemplateImage(true);
    return image;
  };
}

module.exports = { createQuotaIconRenderer, remainingQuota };
