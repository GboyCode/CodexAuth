const { native } = require("./runtime.cjs");
const { emitter } = require("./processes.cjs");
let win;
function createRecoveryCountdownWindow() {
  const id = native("countdown");
  const current = (win = emitter());
  Object.assign(current, {
    webContents: { ...emitter(), send: (event, value) => native("emit", id, event, value) },
    isDestroyed: () => current !== win,
    showInactive: () => native("show", id),
    destroy() {
      if (win === current) win = null;
      native("destroy", id);
    },
  });
  return current;
}
module.exports = {
  createRecoveryCountdownWindow,
  sender: () => win?.webContents,
  closed: () => win?.emit("closed"),
};
