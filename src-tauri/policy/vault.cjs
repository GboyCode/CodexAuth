const { native } = require("./runtime.cjs");
const protect = (text) => native("seal", text),
  unprotect = (text) => native("unseal", text);
module.exports = {
  createWindowsDpapiWorker: () => ({ protect, unprotect, close() {} }),
  safeStorage: {
    isEncryptionAvailable: () => true,
    encryptString: (s) => Buffer.from(protect(s), "base64"),
    decryptString: (b) => unprotect(b.toString("base64")),
  },
};
