const { task } = require("./runtime.cjs");
const MAX_BUNDLE_BYTES = 1024 * 1024;
function validatePassword(p) {
  if (typeof p !== "string" || p.length < 10 || p.length > 1024) throw Error("迁移密码须为 10～1024 个字符。");
}
function payload(p) {
  if (
    !p ||
    typeof p.auth !== "string" ||
    !p.auth ||
    Buffer.byteLength(p.auth) > 256 * 1024 ||
    typeof p.displayName !== "string" ||
    p.displayName.length > 200
  )
    throw Error("迁移文件中的账号数据无效。");
  return { auth: p.auth, displayName: p.displayName };
}
module.exports = {
  validatePassword,
  MAX_BUNDLE_BYTES,
  encryptPortableCredentials: (v, p) => task("portable", true, payload(v), p),
  decryptPortableCredentials: async (v, p) => payload(await task("portable", false, v, p)),
};
