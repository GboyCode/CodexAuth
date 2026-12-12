const { native } = require("./runtime.cjs");
let queued = false;
function broadcastStateChanged(value = { scope: "accounts" }) {
  native("emit", "*", "state:changed", value);
  if (value.scope !== "account-quota" && !queued) {
    queued = true;
    setTimeout(() => {
      queued = false;
      globalThis.refreshMenu().catch(() => {});
    }, 80);
  }
}
module.exports = { broadcastStateChanged };
