// Only simulated process snapshots and a virtual clock; never signal live apps.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { createRequire } = require('node:module');

async function scenario({ exitAt = 450, scanError = false } = {}) {
  const filename = path.resolve(__dirname, '../src/main.js');
  const realRequire = createRequire(filename);
  let now = 0, desktop = true;
  const signals = [];
  const context = vm.createContext({
    require: name => name === 'electron' ? {
      app: { requestSingleInstanceLock: () => false, quit() {}, on() {} },
    } : name === 'node:child_process' ? { spawn() { throw new Error('Live processes forbidden'); } } : realRequire(name),
    __dirname: path.dirname(filename), process: { ...process, platform: 'darwin', env: {} },
    Buffer, console, Date: { now: () => now }, setTimeout, clearTimeout, setInterval, clearInterval,
  });
  vm.runInContext(fs.readFileSync(filename, 'utf8'), context);
  context.wait = async ms => { now += ms; };
  context.runProcess = async (command, args) => {
    const xIdx = args.indexOf('-x');
    assert.ok(xIdx >= 0, 'pgrep/pkill must pass -x');
    const processName = args[xIdx + 1];
    if (command === '/usr/bin/pkill') {
      signals.push(processName);
      assert.equal(processName, 'ChatGPT');
      desktop = false;
      return '';
    }
    assert.equal(command, '/usr/bin/pgrep');
    if (scanError) throw Object.assign(new Error('scan failed'), { exitCode: 2 });
    const running = processName === 'ChatGPT' ? desktop : processName === 'codex' && now < exitAt;
    if (!running) throw Object.assign(new Error('not found'), { exitCode: 1 });
    return '123';
  };
  if (scanError) {
    await assert.rejects(context.stopCodexAppMac(), /scan failed/);
    assert.deepEqual(signals, []);
  } else if (exitAt === Infinity) {
    await assert.rejects(context.stopCodexAppMac(), /凭证尚未切换/);
    assert.ok(now >= 10000 && now <= 10200);
    await assert.rejects(context.assertCodexStopped(), /凭证尚未切换/);
  } else {
    await context.stopCodexAppMac();
    assert.ok(now >= exitAt, 'wait until the background credential writer exits');
    await context.assertCodexStopped();
  }
  assert.ok(!signals.includes('codex'), 'never terminate independent CLI jobs');
}
(async () => {
  await scenario();
  await scenario({ exitAt: 0 });
  await scenario({ exitAt: Infinity });
  await scenario({ scanError: true });
  console.log('macOS exit validation passed: delayed backend exit, immediate exit, timeout, independent CLI protection and scan failures.');
})().catch(error => { console.error(error); process.exitCode = 1; });
