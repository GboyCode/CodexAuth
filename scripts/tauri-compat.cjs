// Cross-read Rust envelopes with the unmodified 0.1.119 portable codec.
// Only synthetic input is used. Windows exercises the existing CurrentUser DPAPI worker.
const crypto = require("node:crypto");
const { encryptPortableCredentials, decryptPortableCredentials } = require("../src/portable-credentials");
const payload = { displayName: "演示 🧪", auth: "synthetic credential" };
const password = "fictional-test-password";
const key = crypto.pbkdf2Sync("isolated-test-secret", "saltysalt", 1003, 16, "sha1");
async function verify() {
  if (process.platform === "win32") {
    const worker = require("../src/windows-dpapi-worker").createWindowsDpapiWorker({
      spawnProcess: require("node:child_process").spawn,
    });
    try {
      if (process.argv[2] === "create")
        return {
          portable: await encryptPortableCredentials(payload, password),
          legacy: await worker.protect(payload.auth),
        };
      const { portable, legacy } = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
      const assert = require("node:assert/strict");
      assert.deepEqual(await decryptPortableCredentials(portable, password), payload);
      assert.equal(await worker.unprotect(legacy), payload.auth);
      return "ok";
    } finally {
      worker.close();
    }
  }
  if (process.argv[2] === "create") {
    const cipher = crypto.createCipheriv("aes-128-cbc", key, Buffer.alloc(16, 32));
    const blob = Buffer.concat([Buffer.from("v10"), cipher.update(payload.auth), cipher.final()]);
    return { portable: await encryptPortableCredentials(payload, password), legacy: blob.toString("base64") };
  }
  const { portable, legacy } = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
  const assert = require("node:assert/strict");
  assert.deepEqual(await decryptPortableCredentials(portable, password), payload);
  if (legacy) {
    const bytes = Buffer.from(legacy, "base64");
    const cipher = crypto.createDecipheriv("aes-128-cbc", key, Buffer.alloc(16, 32));
    assert.equal(bytes.subarray(0, 3).toString(), "v10");
    assert.equal(Buffer.concat([cipher.update(bytes.subarray(3)), cipher.final()]).toString(), payload.auth);
  }
  return "ok";
}
verify()
  .then((v) => process.stdout.write(JSON.stringify(v)))
  .catch(() => {
    process.exitCode = 1;
  });
