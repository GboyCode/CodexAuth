// The outer ring is the session window, the inner ring is the weekly window.
function remainingQuota(window, now = Date.now()) {
  const used = window?.usedPercent;
  if (!Number.isFinite(used) || used < 0 || used > 100) return null;
  if (window.resetsAt > 0 && window.resetsAt * 1000 <= now) return null;
  return Math.round(100 - used);
}

function formatQuotaTitle(session, weekly) {
  if (session === null && weekly === null) return "";
  const value = percent => percent === null ? "—" : `${percent}%`;
  return `5h ${value(session)} · 7d ${value(weekly)}`;
}

function createQuotaRings(nativeImage, session, weekly) {
  const size = 36; // 18 points at Retina resolution.
  const bitmap = Buffer.alloc(size * size * 4);
  const rings = [{ radius: 14.8, remaining: session }, { radius: 8.6, remaining: weekly }];
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const dx = x + 0.5 - size / 2;
      const dy = y + 0.5 - size / 2;
      const radius = Math.hypot(dx, dy);
      const turn = (Math.atan2(dx, -dy) / (2 * Math.PI) + 1) % 1;
      for (const ring of rings) {
        if (ring.remaining === null) continue;
        const coverage = Math.max(0, Math.min(1, 2.2 - Math.abs(radius - ring.radius)));
        if (!coverage) continue;
        const opacity = turn < ring.remaining / 100 ? 255 : 68;
        bitmap[(y * size + x) * 4 + 3] = Math.round(coverage * opacity);
      }
    }
  }
  const image = nativeImage.createFromBitmap(bitmap, { width: size, height: size, scaleFactor: 2 });
  image.setTemplateImage(true);
  return image;
}
module.exports = { remainingQuota, formatQuotaTitle, createQuotaRings };
