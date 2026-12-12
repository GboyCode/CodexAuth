const { task } = require("./runtime.cjs");
const runProcess = (exe, args, stdin = "", opts = {}) => task("run", exe, args, opts.timeoutMs || 30000);
const runPowerShell = (script) => task("powershell", script);
const promisify = () => async (exe, args, opts) => ({
  stdout: await runProcess(exe, args, "", { timeoutMs: opts.timeout }),
});
module.exports = {
  runPowerShell,
  runProcess,
  promisify,
  wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
};
