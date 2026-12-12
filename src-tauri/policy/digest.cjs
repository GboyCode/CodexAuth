const { native } = require("./runtime.cjs");
module.exports = {
  randomUUID: () => native("uuid"),
  createHash(name) {
    if (name !== "sha256") throw Error("Unsupported hash");
    return { update: (s) => ({ digest: () => native("sha256", s) }) };
  },
};
