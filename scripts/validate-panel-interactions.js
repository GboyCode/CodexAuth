const { fixture } = require("./browser-fixture");
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");

// Render the production UI against isolated fixtures, never the app main process or real credentials.
function installFixture(appVersion, platform = "win32") {
  const quota = {
    source: "online-account", checkedAt: new Date().toISOString(), planType: "plus",
    session: { windowMinutes: 300, usedPercent: 20, resetsAt: Date.now() / 1000 + 7200 },
    weekly: { windowMinutes: 10080, usedPercent: 40, resetsAt: Date.now() / 1000 + 86400 },
  };
  const accounts = [
    { id: "current", displayName: "工作账号", email: "work@example.com", isActive: true, planType: "plus", quotaSnapshot: quota },
    { id: "backup", displayName: "备用账号", email: "backup@example.com", planType: "business", quotaSnapshot: { ...quota, source: "account-cache" } },
    { id: "reauth", displayName: "需要重新登录的账号", email: "login@example.com", needsReauth: true, reauthReason: "登录已失效", planType: "plus" },
    { id: "unknown", displayName: "very-long-account-name-that-must-not-hide-the-account-actions@example.com", email: "very-long-account-name-that-must-not-hide-the-account-actions@example.com", planType: "business" },
  ];
  const usage = { tokenUsage: { totalTokens: 1200, inputTokens: 1000, outputTokens: 200 }, scannedFiles: 2, totalFiles: 2, sessionsAnalyzed: 2, coverage: {} };
  const fixture = window.panelFixture = {
    snapshot: { platform, platformName: platform === "darwin" ? "macOS" : "Windows", current: { exists: true, email: "work@example.com" }, accounts,
      authPath: "C:/example/.codex/auth.json", storeRoot: "C:/example/accounts", accountLogin: { state: "idle" },
      settings: { language: localStorage.getItem("fixture.language") || "zh-CN", autoSwitchCountdownSeconds: Number(localStorage.getItem("fixture.countdown") ?? 30),
        resumeOnSwitch: localStorage.getItem("fixture.resume") === "true",
        switchOnExhaustion: localStorage.getItem("fixture.exhaustion") === "true",
        restartAfterSwitch: true, autoSwitchOnLimit: false, autoResetOnWeeklyLimit: false }, autoRecovery: { state: "disabled" } },
    quota, usage, calls: [], allTotalTokens: 9999,
    gravityAuth: {
      cli: { installed: false, path: null, version: null, supportsUsage: false, supportsSilentUsage: false, installUrl: "https://antigravity.google/docs/getting-started?tab=cli" },
      desktop: { installed: true, running: false },
      current: { signedIn: true, email: "personal@example.com", subject: "sub-1", tier: "Google AI Pro", authMethod: "oauth-personal", matchedAccountId: "ag-1", error: null },
      accounts: [
        {
          id: "ag-1",
          displayName: "主号",
          email: "personal@example.com",
          tier: "Google AI Pro",
          isActive: true,
          usage: {
            checkedAt: Date.now(),
            buckets: [
              { id: "gemini-5h", group: "Gemini Models", name: "Five Hour Limit Remaining", window: "5h", usedPercent: 10, remainingPercent: 90, resetsAt: Date.now() + 7200_000 },
              { id: "gemini-weekly", group: "Gemini Models", name: "Weekly Limit Remaining", window: "weekly", usedPercent: 3, remainingPercent: 97, resetsAt: Date.now() + 86400_000 },
              { id: "3p-5h", group: "Claude and GPT models", name: "Five Hour Limit Remaining", window: "5h", usedPercent: 0, remainingPercent: 100, resetsAt: null },
              { id: "3p-weekly", group: "Claude and GPT models", name: "Weekly Limit Remaining", window: "weekly", usedPercent: 0, remainingPercent: 100, resetsAt: null },
            ],
          },
        },
        {
          id: "ag-2",
          displayName: "备用工作号",
          email: "studio@example.com",
          tier: "Google AI Ultra",
          isActive: false,
          usage: null,
        },
      ],
      activeAccountId: "ag-1",
      selectedAccountId: "ag-1",
      login: { flowId: 0, state: "idle", url: null, message: null, error: null, canCancel: false, canOpen: false },
      usageBusy: false,
    },
  };
  const copy = (value) => structuredClone(value);
  fixture.timers = new Set();
  const start = window.setInterval;
  const stop = window.clearInterval;
  window.setInterval = (callback, delay, ...args) => {
    const id = start(callback, delay, ...args);
    if ([5000, 8000, 60000].includes(delay)) fixture.timers.add(id);
    return id;
  };
  window.clearInterval = id => { fixture.timers.delete(id); stop(id); };
  window.codexAuth = {
    platform,
    selectProvider: async provider => {
      fixture.calls.push(["provider-select", provider]);
      fixture.snapshot.settings.lastProvider = provider;
    },
    gravityAuthState: async force => {
      fixture.calls.push(["gravity-auth-state", Boolean(force)]);
      if (force && fixture.installCliOnRefresh) {
        fixture.gravityAuth.cli = {
          installed: true,
          path: "C:\\Users\\example\\AppData\\Local\\agy\\bin\\agy.exe",
          version: "1.5.30",
          supportsUsage: true,
          supportsSilentUsage: true,
          installUrl: "https://antigravity.google/docs/getting-started?tab=cli",
        };
      }
      return copy(fixture.gravityAuth);
    },
    gravityAuthRetry: async () => {
      fixture.calls.push(["gravity-retry"]);
      fixture.gravityAuth.current.error = null;
      return copy(fixture.gravityAuth);
    },
    gravityAuthSaveCurrent: async label => {
      fixture.calls.push(["gravity-auth-save", label]);
      return copy(fixture.gravityAuth);
    },
    gravityAuthLoginStart: async (label, targetId) => {
      fixture.calls.push(["gravity-auth-login-start", label, targetId]);
      fixture.gravityAuth.login = {
        flowId: 1,
        state: "waiting",
        url: "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=abc",
        message: "请在浏览器完成 Google 登录，然后将页面显示的授权码或回调链接粘贴到下方。",
        error: null,
        canCancel: true,
        canOpen: true,
      };
      return copy(fixture.gravityAuth.login);
    },
    gravityAuthLoginSubmit: async pasted => {
      fixture.calls.push(["gravity-auth-login-submit", pasted]);
      fixture.gravityAuth.accounts.push({
        id: "ag-3",
        displayName: "粘贴码新号",
        email: "new@example.com",
        tier: "Pro",
        isActive: false,
        usage: null,
      });
      fixture.gravityAuth.login = {
        flowId: 1,
        state: "done",
        url: null,
        message: "已保存新账号；当前 Antigravity 登录未改变，可在列表中一键切换。",
        error: null,
        canCancel: false,
        canOpen: false,
      };
      return copy(fixture.gravityAuth.login);
    },
    gravityAuthLoginCancel: async () => {
      fixture.calls.push(["gravity-auth-login-cancel"]);
      fixture.gravityAuth.login = { flowId: 1, state: "cancelled", url: null, message: "已取消登录。", error: null, canCancel: false, canOpen: false };
      return copy(fixture.gravityAuth.login);
    },
    gravityAuthLoginOpen: async () => {
      fixture.calls.push(["gravity-auth-login-open"]);
      return copy(fixture.gravityAuth.login);
    },
    gravityAuthSwitch: async (id, restart = fixture.snapshot.settings.restartAfterSwitch) => {
      fixture.calls.push(["gravity-auth-switch", id, restart]);
      fixture.gravityAuth.accounts.forEach(a => { a.isActive = a.id === id; });
      fixture.gravityAuth.activeAccountId = id;
      fixture.gravityAuth.selectedAccountId = id;
      fixture.gravityAuth.desktop.running = true;
      return copy(fixture.gravityAuth);
    },
    gravityAuthRename: async (id, name) => {
      fixture.calls.push(["gravity-auth-rename", id, name]);
      fixture.gravityAuth.accounts.find(a => a.id === id).displayName = name;
      return copy(fixture.gravityAuth);
    },
    gravityAuthDelete: async id => {
      fixture.calls.push(["gravity-auth-delete", id]);
      fixture.gravityAuth.accounts = fixture.gravityAuth.accounts.filter(a => a.id !== id);
      return copy(fixture.gravityAuth);
    },
    gravityAuthUsage: async id => {
      fixture.calls.push(id ? ["gravity-auth-usage", id] : ["gravity-auth-usage"]);
      const target = id ? fixture.gravityAuth.accounts.find(a => a.id === id) : fixture.gravityAuth.accounts[0];
      if (target && !target.usage) {
        target.usage = {
          checkedAt: Date.now(),
          buckets: [
            { id: "gemini-5h", group: "Gemini Models", name: "Five Hour Limit Remaining", window: "5h", usedPercent: 20, remainingPercent: 80, resetsAt: Date.now() + 7_200_000 },
            { id: "gemini-weekly", group: "Gemini Models", name: "Weekly Limit Remaining", window: "weekly", usedPercent: 10, remainingPercent: 90, resetsAt: Date.now() + 432_000_000 },
          ],
        };
      }
      return { usage: copy((target || fixture.gravityAuth.accounts[0]).usage), accountId: id || null };
    },
    gravityRestart: async () => {
      fixture.calls.push(["gravity-restart"]);
      return { ok: true };
    },
    gravityOpen: async id => { fixture.calls.push(["gravity-open", id]); },
    getState: async () => copy(fixture.snapshot),
    getQuota: async (options) => { fixture.calls.push(["current-quota", options]); if (fixture.failQuota) throw new Error("quota unavailable"); return { quota: copy(fixture.quota), refreshError: options?.online && fixture.refreshError }; },
    getDashboard: async () => { fixture.calls.push(["dashboard"]); return { quota: copy(fixture.quota), usage: copy(fixture.usage), scope: { since: new Date().toISOString() } }; },
    getAllUsage: async () => { fixture.calls.push(["local-usage"]); return { ...copy(fixture.usage), tokenUsage: { totalTokens: fixture.allTotalTokens } }; },
    refreshStaleQuotas: async () => { fixture.calls.push(["refresh-stale"]); },
    getAllAccountsQuota: async () => ({ accounts: copy(fixture.snapshot.accounts) }),
    checkAccountQuota: async (id) => { fixture.calls.push(["quota", id]); if (fixture.failQuota) throw new Error("quota unavailable"); return { refreshed: !fixture.refreshError, reason: fixture.refreshError || "已刷新" }; },
    onStateChanged: (listener) => { fixture.notify = listener; },
    getVersion: async () => appVersion,
    fitMacPanel: async height => { fixture.panelHeight = height; },
    checkForUpdates: async () => ({ ok: true, comparison: 0 }),
    saveResumePreference: async (enabled) => {
      if (fixture.failSettings) throw new Error("设置保存失败");
      fixture.snapshot.settings.resumeOnSwitch = enabled;
      localStorage.setItem("fixture.resume", enabled);
      return copy(fixture.snapshot);
    },
    updateSettings: async (patch) => {
      fixture.calls.push(["settings", patch]);
      if (fixture.failSettings) throw new Error("设置保存失败");
      Object.assign(fixture.snapshot.settings, patch);
      if (patch.language) localStorage.setItem("fixture.language", patch.language);
      if ("switchOnExhaustion" in patch) localStorage.setItem("fixture.exhaustion", patch.switchOnExhaustion);
      if ("autoSwitchCountdownSeconds" in patch) localStorage.setItem("fixture.countdown", patch.autoSwitchCountdownSeconds);
      return copy(fixture.snapshot);
    },
    updateAccount: async (id, patch) => { Object.assign(fixture.snapshot.accounts.find(a => a.id === id), patch); return copy(fixture.snapshot); },
    switchAccount: async (id, options) => { fixture.calls.push(["switch", id, options]); return fixture.cancelSwitch ? { canceled: true } : copy(fixture.snapshot); },
    deleteAccount: async (id, options) => {
      fixture.calls.push(["delete", id, options]);
      if (fixture.rejectErase) throw new Error("登录或账号库已变化，已停止清除。请刷新后重新核对账号。");
      return { ...copy(fixture.snapshot), purgeResult: { removed: 3, unknown: fixture.unknown || 0 } };
    },
    reauthAccount: async (id) => { fixture.calls.push(["reauth", id]); return copy(fixture.snapshot); },
    importCurrent: async (name) => { fixture.calls.push(["save", name]); return copy(fixture.snapshot); },
    getAccountLoginLink: async () => "https://auth.openai.com/example",
    loginAccount: async (name, manual) => { fixture.manual = manual; fixture.calls.push(["login", name]); fixture.snapshot.accountLogin = { state: "waiting", message: "请完成官方登录", canOpen: true, canCancel: true }; return copy(fixture.snapshot.accountLogin); },
    cancelAccountLogin: async () => { fixture.snapshot.accountLogin = { state: "idle" }; return copy(fixture.snapshot.accountLogin); },
    openAccountLogin: async () => copy(fixture.snapshot.accountLogin),
    exportPortable: async (_password, scope) => {
      fixture.calls.push(["portable-export", scope]);
      return { count: 2, codexCount: 1, gravityCount: 1 };
    },
    selectPortable: async () => { fixture.calls.push(["import-file"]); return { canceled: true }; },
    cancelPortable: async () => {},
    importCodexAuth: async () => {
      fixture.calls.push(["import-codexauth"]);
      if (fixture.partial) {
        fixture.snapshot.legacyCodexAuth = { available: true, count: 3, newCount: 1, failedCount: 1 };
        return { importedCount: 1, skippedCount: 1, failedCount: 1, failures: [{displayName: "test-account"}], snapshot: copy(fixture.snapshot) };
      }
      fixture.snapshot.legacyCodexAuth = { available: true, count: 3, newCount: 0, completed: true, launchAtLogin: true };
      return { canceled: false, importedCount: 1, skippedCount: 2, alreadyImported: false, snapshot: copy(fixture.snapshot) };
    },
    restartCodex: async () => { fixture.calls.push(["restart"]); },
    showWidget: async () => { fixture.calls.push(["show-widget"]); }, openPath: async () => {},
    openAppLink: async key => { fixture.calls.push(["open-link", key]); },
    showMainWindow: async provider => { fixture.calls.push(["main", provider]); },
    resizeWidget: async rows => { fixture.calls.push(["resize-widget", rows]); },
    hideWidget: async () => { fixture.calls.push(["hide"]); },
  };
  window.confirm = () => { throw Error("Use in-app confirmation"); };
}

// Exercise the real renderer with in-memory IPC. No account files or network.
async function runBatchFixture(count) {
  const accounts = Array.from({ length: count }, (_, i) => ({
    id: "row-" + i, displayName: "private-" + i, quotaSnapshot: panelFixture.quota,
  }));
  panelFixture.snapshot.accounts = accounts;
  await panelFixture.notify({ scope: "accounts" });
  const grid = document.getElementById("allAccountsGrid");
  const button = document.getElementById("overviewRefreshBtn");
  const original = [...grid.children];
  const { getAllAccountsQuota, checkAccountQuota, getState } = codexAuth;
  let reads = 0, stateReads = 0, updates = 0;
  codexAuth.getAllAccountsQuota = () => { reads++; return getAllAccountsQuota(); };
  codexAuth.getState = () => { stateReads++; return getState(); };
  codexAuth.checkAccountQuota = async id => {
    const i = Number(id.slice(4));
    const quotaSnapshot = { ...panelFixture.quota, session: { usedPercent: 33 } };
    accounts[i].quotaSnapshot = quotaSnapshot;
    await panelFixture.notify({ scope: "account-quota", id, patch: { quotaSnapshot } });
    if (i === 0) await panelFixture.notify({ scope: "quota" });
    if (original[i].querySelector(".all-account-meter span").style.width === "67%") updates++;
    return { refreshed: true };
  };
  try {
    await new Promise(resolve => {
      const observer = new MutationObserver(() => {
        if (!button.disabled) { observer.disconnect(); resolve(); }
      });
      observer.observe(button, { attributes: true, attributeFilter: ["disabled"] });
      button.click();
    });
    return { reads, stateReads, updates, preserved: original.length === count &&
      original.every((row, i) => grid.children[i] === row), hidden: !grid.textContent.includes("private-") };
  } finally {
    Object.assign(codexAuth, { getAllAccountsQuota, checkAccountQuota, getState });
  }
}

// Exercise the actual Tauri initialization script before the first UI module.
async function checkBridge(init, output) {
  const channels = require("../src-tauri/src/channels.json");
  const bridge = (await fs.readFile(path.join(__dirname, "../src-tauri/src/bridge.js"), "utf8"))
    .replace("__PLATFORM__", "win32")
    .replace("__PREFERENCES__", JSON.stringify({ "codexauth.overview.hideEmails": "true", "codex-auth-widget-opacity": "67", "codexauth.language": "en", "__initialProvider": "gravity", "__openSettings": true }))
    .replace("__CHANNELS__", JSON.stringify(channels));
  const mock = `
    localStorage.setItem("codexauth.language", "zh-CN");
    window.panelFixture.snapshot.settings.language = "en";
    const handlers = Object.fromEntries(Object.entries(${JSON.stringify(channels)})
      .map(([key, op]) => [op, window.codexAuth[key]]));
    window.ops = [];
    window.maximized = false;
    window.__TAURI_INTERNALS__ = {
      async invoke(_, { op, args }) {
        if (handlers[op]) return handlers[op](...args);
        if (op === "window:is-maximized") return window.maximized;
        if (op === "window:toggle-maximize") window.maximized = !window.maximized;
        window.ops.push(op);
      }
    };
  `;
  const { page, errors, close } = await fixture(860, 620, init + mock + bridge +
    '\nwindow.initialLanguage = localStorage.getItem("codexauth.language");');
  try {
    page.setDefaultTimeout(5000);
    await page.goto("https://ui.test/index.html");
    await page.waitForSelector('#overviewPrivacyBtn[aria-pressed="true"]', { state: "attached" });
    await page.waitForSelector('#gravityTab[aria-pressed="true"]');
    assert.equal(await page.evaluate(() => localStorage.getItem("__initialProvider")), null, "initial provider must not persist to localStorage");
    assert.equal(await page.evaluate(() => window.initialLanguage), "en", "installer selection replaces stale language before render");
    assert.equal(await page.evaluate(() => document.documentElement.lang), "en");
    await page.waitForSelector("#settingsDialog[open]");
    assert.equal(await page.evaluate(() => localStorage.getItem("__openSettings")), null);
    assert.equal(await page.isVisible("#launchAtLogin"), true, "Windows must expose the login item in settings");
    assert.equal(await page.evaluate(() => panelFixture.calls.some(c => c[0] === "provider-select")), false, "restoring a platform must not publish a selection");
    // Exercise the close control without depending on a pointer hit target
    // staying still across animation frames on slower CI runners.
    await page.locator('[data-close-dialog="settingsDialog"]').press("Enter");
    await page.waitForSelector("#settingsDialog", { state: "hidden" });
    const bar = page.locator(".window-titlebar");
    assert.deepEqual(await bar.boundingBox(), { x: 0, y: 0, width: 722, height: 32 });
    assert.equal(await page.locator(".window-controls button:visible").count(), 3);
    // Capturing the first frame can exceed the interaction timeout on macOS CI.
    await page.screenshot({
      path: path.join(output, "windows-titlebar.png"),
      clip: { x: 0, y: 0, width: 860, height: 100 },
      timeout: 30_000,
    });
    await bar.dblclick();
    assert.deepEqual(await page.evaluate(() => ops), [], "title bar double-click must not drag or maximize");
    await page.mouse.move(150, 16);
    await page.mouse.down();
    await page.mouse.move(151, 17);
    await page.mouse.up();
    assert.deepEqual(await page.evaluate(() => ops), [], "a slight wobble while clicking must not drag");
    // Re-entering with the button down must not reuse the previous press.
    await page.mouse.move(150, 42);
    await page.mouse.down();
    await page.mouse.move(180, 16);
    await page.mouse.up();
    assert.deepEqual(await page.evaluate(() => ops), [], "drag must start inside the title bar");
    await page.mouse.down();
    await page.mouse.move(200, 45);
    await page.mouse.move(220, 16);
    await page.mouse.up();
    assert.deepEqual(await page.evaluate(() => ops), ["window:drag"], "one native drag per gesture");
    await page.click("#windowMaximize");
    await page.waitForSelector("#windowRestore");
    await bar.locator("span").dblclick();
    assert.equal(await page.evaluate(() => window.maximized), true, "double-click must not restore a maximized window");
    await page.click("#windowRestore");
    await page.waitForSelector("#windowMaximize");
    await page.click("#windowMaximize");
    await page.waitForSelector("#windowRestore");
    await page.evaluate(() => { window.maximized = false; window.dispatchEvent(new Event("resize")); });
    await page.waitForSelector("#windowMaximize");
    await page.click("#windowMinimize");
    await page.click("#windowClose");
    assert.deepEqual(await page.evaluate(() => ops), ["window:drag", "window:toggle-maximize",
      "window:toggle-maximize", "window:toggle-maximize", "window:minimize", "window:hide-main"]);
    await page.evaluate(() => document.querySelector("#overviewPrivacyBtn").click());
    await page.reload();
    assert.equal(await page.evaluate(() => localStorage.getItem("codexauth.overview.hideEmails")), "false");
    await page.goto("https://ui.test/widget.html");
    await page.waitForFunction(() => document.querySelector("#opacityRange")?.value === "67");
    await page.evaluate(() => {
      window.ops = [];
      document.querySelector(".widget-head").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, detail: 2 }));
    });
    assert.deepEqual(await page.evaluate(() => window.ops), [], "double-clicking widget header must not trigger drag/maximize");
    await page.evaluate(() => localStorage.setItem("codex-auth-widget-opacity", "90"));
    await page.reload();
    await page.waitForFunction(() => document.querySelector("#opacityRange")?.value === "90");
    await page.click("#checkUpdatesBtn");
    await page.waitForFunction(() => document.querySelector("#toast")?.textContent === "You're up to date");

    // Exercise an older WebKit feature set, including a click that does not
    // focus its button. The menu must anchor to the actual invoker.
    await page.addInitScript(() => {
      Object.defineProperty(HTMLElement.prototype, "showPopover", { value: undefined, configurable: true });
      Promise.withResolvers = undefined;
    });
    await page.goto("https://ui.test/index.html");
    await page.waitForSelector("#settingsDialog[open]");
    await page.locator('[data-close-dialog="settingsDialog"]').press("Enter");
    await page.waitForSelector("#settingsDialog", { state: "hidden" });
    await page.click("#codexTab");
    const more = page.locator('.account-more[popovertarget="accountMenu"]').first();
    await more.waitFor({ state: "visible" });
    await more.evaluate(el => el.click());
    await page.waitForSelector("#accountMenu");
    const menu = await page.locator("#accountMenu").boundingBox();
    const trigger = await more.boundingBox();
    assert.ok(Math.abs(menu.x + menu.width - trigger.x - trigger.width) < 2);
    await page.keyboard.press("Escape");
    await page.waitForSelector("#accountMenu", { state: "hidden" });
    assert.equal(await more.getAttribute("aria-expanded"), "false");
    await page.click('[popovertarget="transferMenu"]:visible');
    await page.waitForSelector("#transferMenu");
    await page.click("#accountsTab");
    await page.waitForSelector("#transferMenu", { state: "hidden" });
    assert.deepEqual(errors, []);
    console.log("Bridge validation passed for window controls, preferences, widget updates and legacy WebKit menu fallback.");
  } finally {
    await close();
  }
}

async function checkFallbackCountdown(output) {
  function installCountdown() {
    window.pendingSwitch = { provider: "codex", manual: true, fallback: true, seconds: 30, targetLabel: "备用工作账号", taskCount: 2 };
    window.cancellations = 0;
    window.codexAuth = {
      onRecoveryCountdown(fn) { window.refreshCountdown = fn; },
      onStateChanged(fn) { window.changeLanguage = fn; },
      async readyRecoveryCountdown() { return window.pendingSwitch; },
      async cancelRecoveryCountdown() { window.cancellations++; },
      async getState() { return { settings: { language: window.testLanguage || "zh-CN" } }; },
    };
  }
  const { page, errors, close } = await fixture(320, 112, "(" + installCountdown.toString() + ")();");
  try {
    await page.goto("https://ui.test/recovery-countdown.html");
    await page.waitForSelector("#fallbackTarget", { timeout: 3000 });
    assert.match(await page.textContent("#title"), /额度不足，继续换号/);
    assert.match(await page.textContent("#fallbackTarget"), /备用工作账号/);
    assert.match(await page.textContent("#fallbackCount"), /待续任务 2/);
    assert.match(await page.getAttribute("#cancelBtn", "title"), /后续换号/);
    await page.screenshot({ path: path.join(output, "resume-countdown.png"), animations: "disabled" });
    await page.evaluate(() => window.refreshCountdown({ ...window.pendingSwitch, recent: true, manual: false, fallback: false, taskCount: 1, remainingPercent: 83 }));
    assert.match(await page.textContent("#title"), /换号后继续中断任务/);
    assert.match(await page.textContent("#fallbackCount"), /待续任务 1 · 剩余 83%/);
    assert.equal(await page.isVisible("#fallbackTarget"), true);
    await page.screenshot({ path: path.join(output, "resume-recent.png"), animations: "disabled" });
    await page.evaluate(() => window.refreshCountdown({ provider: "codex", quotaFirst: true, seconds: 5 }));
    assert.match(await page.textContent("#title"), /额度已用尽/);
    assert.equal(await page.textContent("#seconds"), "5");
    assert.match(await page.textContent("#fallbackTarget"), /核验备用账号/);
    assert.match(await page.textContent("#fallbackCount"), /任务可能中断/);
    assert.doesNotMatch(await page.textContent("main"), /undefined/);
    assert.equal(await page.isVisible("#cancelBtn"), true);
    await page.screenshot({ path: path.join(output, "resume-quota.png"), animations: "disabled" });
    await page.evaluate(async () => {
      window.testLanguage = "en";
      await window.changeLanguage({ scope: "accounts" });
      window.refreshCountdown({ ...window.pendingSwitch, seconds: 300, remainingPercent: 100, targetLabel: "very-long-label-".repeat(5) });
    });
    assert.match(await page.textContent("#title"), /Low quota/);
    assert.match(await page.textContent("#fallbackCount"), /Tasks 2 · 100% left/);
    assert.equal(await page.evaluate(() => {
      const rect = selector => document.querySelector(selector).getBoundingClientRect();
      return rect("#fallbackTarget").right <= rect("#fallbackCount").left
        && rect("#countdownAction").right <= rect("#cancelBtn").left
        && rect("#cancelBtn").bottom <= innerHeight && rect("#cancelBtn").right <= innerWidth;
    }), true, "320 x 112 countdown keeps task count and cancel button visible");
    await page.screenshot({ path: path.join(output, "resume-countdown-en.png"), animations: "disabled" });
    await page.keyboard.press("Escape");
    await page.keyboard.press("Escape");
    assert.equal(await page.evaluate(() => window.cancellations), 1);
    await page.evaluate(() => window.refreshCountdown({ ...window.pendingSwitch, provider: "antigravity", manual: false, fallback: false }));
    assert.equal(await page.isVisible("#fallbackInfo"), false);
    assert.deepEqual(errors, []);
  } finally {
    await close();
  }
}

async function run() {

  const output = path.resolve(__dirname, "../output/playwright/panel");
  await fs.mkdir(output, { recursive: true });
  const version = require("../package.json").version;
  const init = '(' + installFixture.toString() + ')(' + JSON.stringify(version) + ');';
  const gravityOnly = process.argv.includes("--gravity-only");
  if (!gravityOnly) {
    await checkBridge(init, output);
    await checkFallbackCountdown(output);
  }
  let {page, errors, close} = await fixture(1040, 720, init);

  const evaluate = code => new Promise((resolve, reject) => {
    const timeout = setTimeout(() => reject(new Error(`Renderer timed out: ${code.slice(0, 160)}`)), 10000);
    page.evaluate(code).then(resolve, error => reject(new Error(`${error.message}\nEvaluation: ${code}\nRenderer: ${errors.join("\n")}`))).finally(() => clearTimeout(timeout));
  });
  const settle = () => evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
  const click = async selector => {
    await evaluate(`(() => { const element = document.querySelector(${JSON.stringify(selector)}); if (!element) throw new Error('Missing control'); element.focus(); element.click(); })()`);
    await settle();
  };
  const verifyProviderSync = async suffix => {
    assert.equal(await evaluate("panelFixture.snapshot.settings.lastProvider"), "gravity");
    for (const provider of ["codex", "gravity"]) {
      await evaluate(`panelFixture.notify({ scope: 'provider', provider: '${provider}' })`);
      await settle();
      assert.equal(await page.getAttribute(`#${provider}${suffix}`, "aria-pressed"), "true");
    }
    assert.deepEqual(await evaluate("panelFixture.calls.filter(c => c[0] === 'provider-select')"), [["provider-select", "gravity"]], "receiving a platform change must not echo a write");
    assert.equal(await evaluate("panelFixture.calls.some(c => ['quota', 'gravity-auth-usage', 'refresh-stale'].includes(c[0]) || (c[0] === 'current-quota' && (c[1]?.online || c[1]?.force)))"), false, "platform changes must use cached or local data only");
  };
  const capture = async name => {
    await evaluate("document.querySelector('#toast')?.classList.remove('show'); Promise.all(document.getAnimations().map(animation => animation.finished.catch(() => {})))");
    await fs.writeFile(path.join(output, `${name}.png`), await page.screenshot());
  };
  try {
    if (!process.argv.includes("--mac-only") && !gravityOnly) {
    await page.goto("https://ui.test/index.html");
    await settle();
    assert.equal(await evaluate("document.querySelectorAll('.account-card').length"), 4);
    assert.equal(await evaluate(`(async () => {
      const button = document.querySelector('[data-account-id=backup] .account-action.primary');
      const card = button.closest('.account-card');
      const previous = codexAuth.getState;
      let reads = 0;
      codexAuth.getState = async () => { reads++; return previous(); };
      await Promise.all(Array.from({length: 40}, () => panelFixture.notify({scope:'accounts'})));
      codexAuth.getState = previous;
      return reads <= 2 && reads > 0 && button.isConnected && card === button.closest('.account-card');
    })()`), true, "bursts coalesce and keep the original account controls");
    assert.equal(await evaluate("document.querySelector('#accountLoginPanel').hidden"), true);
    assert.equal(await evaluate("document.querySelector('[data-account-id=current] .account-action.primary') === null"), true);
    assert.match(await evaluate("document.querySelector('[data-account-id=unknown] .account-quota-preview').textContent"), /--/);
    assert.equal(await evaluate("document.querySelector('[data-account-id=reauth] .account-action.primary').textContent"), "重新登录");
    for (const width of [860, 900, 1040]) {
      await page.setViewportSize({width: width, height: 720}); await settle();
      assert.equal(await evaluate("document.documentElement.scrollWidth > window.innerWidth"), false, `horizontal overflow at ${width}`);
      assert.deepEqual(await evaluate(`Array.from(document.querySelectorAll('.account-card')).filter(card => {
        const main = card.querySelector('.account-main').getBoundingClientRect();
        const quota = card.querySelector('.account-quota-preview').getBoundingClientRect();
        const actions = card.querySelector('.account-actions').getBoundingClientRect();
        return main.right > quota.left || quota.right > actions.left || actions.right > card.getBoundingClientRect().right;
      }).map(card => card.dataset.accountId)`), [], `account columns overlap at ${width}`);
      await capture(`accounts-${width}`);
      await click('[data-account-id="backup"] .account-expand-cue');
      assert.equal(await evaluate("document.documentElement.scrollWidth > window.innerWidth"), false, `expanded overflow at ${width}`);
      await click('[data-account-id="backup"] .account-expand-cue');
    }
    await click('[data-account-id="backup"] .account-expand-cue');
    assert.match(await evaluate("document.querySelector('#quota-details-backup').textContent"), /刷新额度/);
    assert.equal(await evaluate("document.activeElement.classList.contains('account-expand-cue')"), true);
    await click('[data-account-id="backup"] .account-more');
    assert.equal(await evaluate("document.querySelector('#accountMenu').matches(':popover-open')"), true);
    assert.equal(await evaluate("document.activeElement.id"), "accountDetailsBtn");
    assert.equal(await evaluate("document.querySelector('#accountMenu').getBoundingClientRect().bottom <= innerHeight"), true);
    await evaluate("panelFixture.snapshot.accounts[1].quotaSnapshot.session = {...panelFixture.quota.session, usedPercent: 25}; panelFixture.notify({scope: 'quota'})"); await settle();
    assert.equal(await evaluate("document.querySelector('#accountMenu').matches(':popover-open')"), true, "background refresh keeps the open menu");
    assert.equal(await evaluate("document.activeElement.id"), "accountDetailsBtn");
    await page.keyboard.press("Escape");

    await settle();
    assert.equal(await evaluate("document.querySelector('#accountMenu').matches(':popover-open')"), false);
    assert.equal(await evaluate("document.activeElement.classList.contains('account-more')"), true, "Escape restores menu invoker focus");
    assert.match(await evaluate("document.querySelector('[data-account-id=backup] .account-quota-preview').textContent"), /剩余 75%/, "deferred quota renders on menu close");
    await evaluate("panelFixture.notify({scope: 'quota'})"); await settle();
    assert.equal(await evaluate("document.activeElement.classList.contains('account-more')"), true, "background refresh preserves account button focus");
    await click('[data-account-id="backup"] .account-action.primary');
    assert.deepEqual(await evaluate("panelFixture.calls.find(call => call[0] === 'switch')"), ["switch", "backup", { restartCodex: true }]);
    await evaluate("panelFixture.cancelSwitch = true; document.querySelector('#toast').classList.remove('show')");
    await click('[data-account-id="backup"] .account-action.primary');
    assert.equal(await evaluate("document.querySelector('[data-account-id=backup] .account-action.primary').disabled"), false, "cancel restores the switch button");
    assert.equal(await evaluate("document.querySelector('#toast').classList.contains('show')"), false, "cancel does not show a success toast");
    assert.equal(await evaluate("document.querySelectorAll('.account-card').length"), 4, "cancel preserves the account list");
    await evaluate("panelFixture.cancelSwitch = false");
    await click("#resumeTasks");
    assert.match(await page.textContent("#switchEffect"), /30 分钟.*额度不足时继续换号/);
    await click('[data-account-id="backup"] .account-action.primary');
    assert.deepEqual(await evaluate("panelFixture.calls.filter(c => c[0] === 'switch').at(-1)"),
      ["switch", "backup", { restartCodex: true, resumeTasks: true }]);
    assert.equal(await page.isChecked("#resumeTasks"), true, "switching keeps the saved resume choice");
    assert.equal(await page.isChecked("#resumeOnSwitch"), true);
    await evaluate("panelFixture.failSettings = true");
    await click("#resumeTasks");
    assert.equal(await page.isChecked("#resumeTasks"), true, "failed saves restore the saved choice");
    await evaluate("panelFixture.failSettings = false");
    await evaluate("panelFixture.snapshot.autoRecovery = {manual:true,state:'countdown',message:'当前账号额度不足，即将切换到下一个账号。可在倒计时窗口取消。'}; panelFixture.notify({scope:'recovery'})");
    await settle();
    assert.match(await page.textContent("#autoRecoverySummary"), /本次续做.*即将切换/);
    assert.match(await page.textContent("#recoveryNotice"), /下一个账号.*取消/);
    await evaluate(`(() => {
      const { accounts } = panelFixture.snapshot;
      panelFixture.savedQuotas = accounts.map(a => a.quotaSnapshot);
      for (const a of accounts.filter(a => a.quotaSnapshot)) {
        a.quotaSnapshot = { ...a.quotaSnapshot, session: { ...a.quotaSnapshot.session, usedPercent: 100 } };
      }
      panelFixture.snapshot.autoRecovery = {manual:true,state:'attention',message:'当前账号额度不足，未找到已确认可用的备用账号。本次续做已停止，请检查额度。'};
      panelFixture.notify({scope:'recovery'});
    })()`);
    await settle();
    assert.equal(await page.isVisible("#recoveryNotice"), true);
    assert.match(await page.textContent("#recoveryNotice"), /续做已停止/);
    await capture("resume-no-backup");
    await evaluate("panelFixture.snapshot.accounts.forEach((a,i) => a.quotaSnapshot = panelFixture.savedQuotas[i]); panelFixture.snapshot.autoRecovery = {state:'disabled'}; panelFixture.notify({scope:'recovery'})");
    await settle();
    await click('[data-account-id="backup"] .account-more');
    await click('#renameAccountBtn');
    await evaluate("document.querySelector('#renameInput').value = '备用工作账号'");
    await evaluate(`(() => {
      const read = codexAuth.getState;
      const stale = structuredClone(panelFixture.snapshot);
      codexAuth.getState = () => new Promise(resolve => {
        panelFixture.finishRead = () => resolve(stale);
        codexAuth.getState = read;
      });
      panelFixture.pending = panelFixture.notify({scope: 'accounts'});
    })()`);
    await click('#renameOk');
    await evaluate("panelFixture.finishRead(); panelFixture.pending");
    assert.equal(await evaluate("document.querySelector('[data-account-id=backup] .account-name').textContent"), "备用工作账号");
    await click('[data-account-id="current"] .account-more');
    await click('#deleteAccountBtn');
    assert.match(await page.textContent("#confirmBody"), /work@example.com.*关闭 Codex.*auth.json.*不创建新备份.*退出所有设备/s);
    await capture("erase-warning");
    assert.equal(await evaluate("document.activeElement.value"), "cancel");
    await click('#confirmDialog [value="cancel"]');
    assert.equal(await evaluate("panelFixture.calls.some(call => call[0] === 'delete')"), false);
    const openErase = async id => {
      await click('[data-account-id="' + id + '"] .account-more');
      await click("#deleteAccountBtn");
      await click("#confirmOk");
      await page.waitForSelector("#purgeDialog[open]");
      assert.equal(await evaluate("document.activeElement.id"), "purgeCancel");
      assert.equal(await page.isDisabled("#purgeCommit"), true);
      assert.equal(await page.inputValue("#purgeInput"), "");
    };
    await openErase("current");
    await page.fill("#purgeInput", "确认");
    assert.equal(await page.isDisabled("#purgeCommit"), true);
    await capture("erase-confirm");
    await page.keyboard.press("Escape");
    await settle();
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'delete')"), false);
    await openErase("current");
    await page.fill("#purgeInput", "确认清除");
    await click("#purgeCommit");
    assert.deepEqual(await evaluate("panelFixture.calls.filter(c => c[0] === 'delete')"),
      [["delete","current",{active:true,confirmation:"确认清除"}]]);
    assert.match(await page.textContent("#purgeBody"), /已删除当前 auth.json.*3 份.*退出所有设备/s);
    assert.equal(await page.isVisible("#purgeCommit"), false);
    await capture("erase-result");
    await click("#purgeCancel");
    await openErase("backup");
    assert.match(await page.textContent("#purgeBody"), /当前账号的 auth.json 不会被删除/);
    await evaluate("panelFixture.unknown = 1");
    await page.fill("#purgeInput", "确认清除");
    await click("#purgeCommit");
    assert.match(await page.textContent("#purgeTitle"), /无法核实/);
    assert.match(await page.textContent("#purgeBody"), /已保留当前账号/);
    await click("#purgeCancel");
    await openErase("current");
    await evaluate("panelFixture.rejectErase = true");
    await page.fill("#purgeInput", "确认清除");
    await click("#purgeCommit");
    assert.match(await page.textContent("#purgeTitle"), /未完成/);
    assert.match(await page.textContent("#purgeBody"), /登录或账号库已变化/);
    await click("#purgeCancel");
    await click('[data-account-id="reauth"] .account-action.primary');
    assert.match(await page.textContent("#confirmBody"), /不会中断当前 Codex/);
    assert.equal(await page.textContent("#confirmOk"), "重新登录");
    await page.keyboard.press("Escape");
    await settle();
    assert.equal(await evaluate("panelFixture.calls.some(c=>c[0]==='reauth')"),false);
    await click('[data-account-id="current"] .account-more');
    await click('#reauthAccountBtn');
    assert.match(await page.textContent("#confirmBody"), /清除当前 Codex 登录/);
    await click("#confirmOk");
    assert.deepEqual(await evaluate("panelFixture.calls.filter(c=>c[0]==='reauth')"), [["reauth","current"]]);

    await click('#addAccountBtn');
    await evaluate("document.querySelector('#displayNameInput').value = '新备注'");
    await click('#importBtn');
    assert.equal(await evaluate("document.querySelector('#addAccountDialog').open"), false);
    assert.deepEqual(await evaluate("panelFixture.calls.find(call => call[0] === 'save')"), ["save", "新备注"]);
    await click('#addAccountBtn');
    assert.equal(await evaluate("document.querySelector('#manualBrowser').checked"), false);
    await click('#manualBrowser');
    await click('#loginAccountBtn');
    assert.equal(await evaluate("panelFixture.manual"), true);
    assert.equal(await evaluate("document.querySelector('#copyAccountLoginBtn').hidden"), false);
    await evaluate("Object.defineProperty(navigator, 'clipboard', {value: {writeText: async url => {panelFixture.copied = url}}})");
    await click('#copyAccountLoginBtn');
    assert.equal(await evaluate("panelFixture.copied"), "https://auth.openai.com/example");
    await evaluate("navigator.clipboard.write = async ([item]) => { panelFixture.clipboardItem = await (await item.getType('text/plain')).text() }");
    await click('#copyAccountLoginBtn');
    assert.equal(await evaluate("panelFixture.clipboardItem"), "https://auth.openai.com/example");
    await evaluate("navigator.clipboard.write = async () => {throw Error('denied')}");
    await click('#copyAccountLoginBtn');
    assert.equal(await evaluate("document.querySelector('#copyAccountLoginBtn').disabled"), false);
    assert.equal(await evaluate("document.querySelector('#accountLoginPanel').hidden"), false);
    assert.equal(await evaluate("document.querySelector('#addAccountDialog').open"), false);
    assert.equal(await evaluate("panelFixture.snapshot.current.email"), "work@example.com");
    await click('#cancelAccountLoginBtn');
    assert.equal(await evaluate("document.querySelector('#copyAccountLoginBtn').hidden"), true);
    assert.equal(await evaluate("document.querySelector('#accountLoginPanel').hidden"), true);
    await evaluate("panelFixture.snapshot.accountLogin = {state: 'done', message: '账号已添加，可在列表中选择切换；当前 Codex 登录未改变。'}; panelFixture.notify({scope: 'accounts'})");
    assert.equal(await evaluate("document.querySelector('#accountLoginPanel').hidden"), true, "success explanations do not remain on the page");
    await click('[popovertarget="transferMenu"]'); await click('#importCredentialsBtn');
    assert.equal(await evaluate("panelFixture.calls.some(call => call[0] === 'import-file')"), true);
    assert.equal(await evaluate("document.querySelector('#legacyCodexBanner').hidden"), true, "legacy CodexAuth banner stays hidden when no legacy store is present");
    await evaluate("panelFixture.snapshot.legacyCodexAuth = { available: true, count: 3, newCount: 2, hasCurrent: true }; panelFixture.notify({ scope: 'accounts' })");
    await settle();
    assert.equal(await evaluate("document.querySelector('#legacyCodexBanner').hidden"), false, "legacy CodexAuth banner renders when importable accounts are detected");
    assert.equal(await evaluate("document.querySelector('#importCodexAuthBtn').hidden"), false, "More menu exposes local CodexAuth import");
    await capture("codex-legacy-import");
    await evaluate("panelFixture.snapshot.showUpgrade=true; panelFixture.notify({scope:'accounts'})");
    await settle();
    assert.equal(await evaluate("document.querySelector('#upgradeDialog').open"), true);
    assert.equal(await page.textContent("#upgradeStatus"), "发现 3 个 CodexAuth 账号");
    assert.equal(await page.textContent("#upgradeAction"), "一键导入 3 个账号");
    assert.match(await page.textContent("#upgradeDetail"), /预计新增 2 个，保留 1 个。 当前登录保持不变。/);
    await capture("capyswitch-welcome");
    await click("#upgradeLater");
    await settle();
    assert.equal(await evaluate("localStorage.getItem('capyswitch.welcome.0.3')"), "seen");
    await evaluate("panelFixture.partial=true; panelFixture.notify({scope:'accounts'})");
    await settle();
    assert.equal(await evaluate("document.querySelector('#upgradeDialog').open"), false);
    await click("#importCodexAuthBannerBtn");
    await click("#upgradeAction");
    assert.match(await evaluate("document.querySelector('#upgradeError').innerText"), /test-account/);
    assert.equal(await page.textContent("#upgradeStatus"), "共 3 个账号，新增 1 个，保留 1 个，失败 1 个");
    await evaluate("panelFixture.partial=false");
    await click("#upgradeAction");
    assert.equal(await page.textContent("#upgradeStatus"), "共 3 个账号，新增 1 个，保留 2 个，失败 0 个");
    await click("#upgradeLater");
    assert.equal(await evaluate("panelFixture.calls.some(call => call[1] === 'startup-settings')"), true);
    await click("#upgradeStartup");
    await click("#upgradeAction");
    assert.equal(await evaluate("panelFixture.calls.some(call => call[0] === 'import-codexauth')"), true);
    assert.equal(await evaluate("document.querySelector('#legacyCodexBanner').hidden"), true, "legacy CodexAuth banner hides after all accounts are imported");
    assert.equal(await evaluate("document.querySelector('#importCodexAuthBtn').hidden"), false, "More menu retains local CodexAuth import while legacy store exists");
    await evaluate("delete panelFixture.snapshot.legacyCodexAuth; panelFixture.notify({ scope: 'accounts' })");
    await settle();
    await click('[popovertarget="transferMenu"]'); await click('#exportCredentialsBtn');
    await click('#exportScopeDialog [value="current"]');
    assert.equal(await evaluate("document.querySelector('#transferDialog').open"), true);
    await click('#transferCancel');

    await evaluate("panelFixture.notify({ scope: 'open-settings' })");
    await settle();
    assert.equal(await page.isVisible("#settingsDialog"), true);
    assert.equal(await page.textContent("#trayQuotaLabel"), "托盘额度");
    const checkedTrayMode = () => page.locator('input[name="trayQuotaMode"]:checked').inputValue();
    assert.equal(await checkedTrayMode(), "follow");
    await capture("capyswitch-quota-settings");
    for (const mode of ["gravity", "codex", "follow"]) {
      await click(`input[name="trayQuotaMode"][value="${mode}"]`);
      assert.equal(await checkedTrayMode(), mode);
      assert.equal(await evaluate("panelFixture.snapshot.settings.trayQuotaMode"), mode);
    }
    assert.equal(await evaluate("document.querySelector('#tokenKeepAlive').checked"), true);
    await click('#tokenKeepAlive');
    assert.equal(await evaluate("panelFixture.snapshot.settings.tokenKeepAlive"), false);
    await click('#tokenKeepAlive');
    assert.equal(await evaluate("panelFixture.snapshot.settings.tokenKeepAlive"), true);
    assert.equal(await evaluate("document.querySelector('#autoResetOnWeeklyLimit').disabled"), true);
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').disabled"), true);
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').value"), "30");
    await click('#autoSwitchOnLimit');
    assert.equal(await page.isVisible("#recentResumeHelp"), true);
    assert.match(await page.textContent("#recentResumeHelp"), /额度或登录失效.*后台任务.*手动续做.*首条/);
    assert.match(await page.textContent("#switchOnExhaustionHelp"), /重启 Codex.*可能中断/);
    assert.equal(await page.isChecked("#resumeOnSwitch"), true);
    await click("#resumeOnSwitch");
    assert.equal(await page.isChecked("#resumeTasks"), false);
    await click("#resumeOnSwitch");
    await click("#switchOnExhaustion");
    assert.equal(await page.isDisabled("#autoResetOnWeeklyLimit"), true);
    assert.equal(await evaluate("panelFixture.snapshot.settings.switchOnExhaustion"), true);
    await page.fill("#autoSwitchCountdownSeconds", "0");
    await click("#countdownConfirm");
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoSwitchCountdownSeconds"), 0);
    await page.fill("#autoSwitchCountdownSeconds", "5");
    await click("#countdownConfirm");
    await page.locator("#recentResumeHelp").scrollIntoViewIfNeeded();
    await capture("settings-recent");
    await click("#switchOnExhaustion");
    await page.fill("#autoSwitchCountdownSeconds", "30");
    await click("#countdownConfirm");
    assert.equal(await evaluate("document.querySelector('#autoResetOnWeeklyLimit').disabled"), false);
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').disabled"), false);
    await click('#countdownIncrease');
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').value"), "31");
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoSwitchCountdownSeconds"), 30, "stepper changes stay unsaved until confirmed");
    await click('#countdownDecrease');
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').value"), "30");
    assert.equal(await evaluate("document.querySelector('#countdownConfirm').disabled"), true);
    await evaluate("document.querySelector('#autoSwitchCountdownSeconds').focus(); document.querySelector('#autoSwitchCountdownSeconds').value = '45'; document.querySelector('#autoSwitchCountdownSeconds').dispatchEvent(new Event('input', {bubbles: true})); document.querySelector('#autoSwitchCountdownSeconds').blur(); panelFixture.notify({scope: 'accounts'})"); await settle();
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').value"), "45", "background updates preserve an in-progress edit");
    await evaluate("document.querySelector('#autoSwitchCountdownSeconds').dispatchEvent(new Event('change', {bubbles: true}))"); await settle();
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoSwitchCountdownSeconds"), 30, "blur and change never save without confirmation");
    assert.match(await evaluate("document.querySelector('#countdownHelp').textContent"), /未保存.*30/);
    await capture('settings-countdown-pending');
    await click('#countdownConfirm');
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoSwitchCountdownSeconds"), 45);
    assert.equal(await evaluate("document.querySelector('#countdownConfirm').textContent"), "已保存");
    assert.equal(await evaluate("document.querySelector('#countdownConfirm').disabled"), true);
    await capture('settings-countdown-saved');
    await evaluate("panelFixture.failSettings = true; document.querySelector('#autoSwitchCountdownSeconds').value = '60'; document.querySelector('#autoSwitchCountdownSeconds').dispatchEvent(new Event('input', {bubbles: true}))");
    await click('#countdownConfirm');
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').value"), "60", "failed save preserves the draft for retry");
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoSwitchCountdownSeconds"), 45, "failed save preserves the effective duration");
    assert.match(await evaluate("document.querySelector('#countdownHelp').textContent"), /未保存.*45/);
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').disabled"), false);
    await evaluate("panelFixture.failSettings = false");
    const settingsCalls = await evaluate("panelFixture.calls.filter(call => call[0] === 'settings').length");
    for (const invalid of ['', '-1', '301', '1.5']) {
      await evaluate(`document.querySelector('#autoSwitchCountdownSeconds').value = ${JSON.stringify(invalid)}; document.querySelector('#autoSwitchCountdownSeconds').dispatchEvent(new Event('input', {bubbles: true}))`);
      await click('#countdownConfirm');
      assert.equal(await evaluate("panelFixture.snapshot.settings.autoSwitchCountdownSeconds"), 45);
    }
    assert.equal(await evaluate("panelFixture.calls.filter(call => call[0] === 'settings').length"), settingsCalls, "invalid duration never reaches settings persistence");
    for (const [value, control] of [[0, '#countdownDecrease'], [300, '#countdownIncrease']]) {
      await evaluate(`document.querySelector('#autoSwitchCountdownSeconds').value = '${value}'; document.querySelector('#autoSwitchCountdownSeconds').dispatchEvent(new Event('input', {bubbles: true}))`);
      assert.equal(await evaluate(`document.querySelector('${control}').disabled`), true, "stepper stops at the duration boundary");
    }
    await click('[data-close-dialog="settingsDialog"]'); await click('#settingsBtn');
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').value"), "45", "closing settings discards the unconfirmed draft");
    await click('#countdownIncrease');
    await evaluate("document.querySelector('#autoSwitchCountdownSeconds').dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true}))"); await settle();
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoSwitchCountdownSeconds"), 46, "Enter explicitly confirms the draft");
    await click('#countdownDecrease'); await click('#countdownConfirm');
    assert.equal(await evaluate("document.querySelector('#autoRecoverySummary').textContent"), "自动切换：开启");
    await click('#autoResetOnWeeklyLimit');
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoResetOnWeeklyLimit"), true);
    await click("#switchOnExhaustion");
    assert.equal(await page.isChecked("#autoResetOnWeeklyLimit"), false);
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoResetOnWeeklyLimit"), true, "pausing cards preserves saved preference");
    await evaluate("panelFixture.failSettings = true"); await click('#restartAfterSwitch');
    assert.equal(await evaluate("document.querySelector('#restartAfterSwitch').checked"), true);
    assert.equal(await evaluate("document.querySelector('#settingsDialog .dialog-notice').textContent"), "设置保存失败");
    await evaluate("panelFixture.failSettings = false; document.querySelector('#settingsDialog .dialog-notice').hidden = true");
    await capture('settings');
    await click('[data-close-dialog="settingsDialog"]');
    assert.equal(await evaluate("document.activeElement.id"), "settingsBtn");
    await evaluate("panelFixture.snapshot.autoRecovery = {state: 'attention', message: '上次用卡结果未确认'}; panelFixture.notify({scope: 'accounts'})"); await settle();
    assert.equal(await evaluate("document.querySelector('#recoveryNotice').hidden"), false);
    await evaluate("panelFixture.snapshot.platform = 'darwin'; panelFixture.notify({scope: 'accounts'})"); await settle();
    assert.equal(await evaluate("!document.querySelector('#autoSwitchOnLimit').disabled && document.querySelector('#autoResetOnWeeklyLimit').disabled"), true);
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').disabled"), false);
    assert.equal(await evaluate("document.querySelector('#usageTab').checkVisibility()"), true);
    assert.equal(await evaluate("document.querySelector('#widgetBtn').checkVisibility()"), true);
    assert.equal(await evaluate("document.querySelectorAll('.account-quota-preview').length"), 4);
    await evaluate("panelFixture.calls = []");
    await click('#usageTab');
    assert.equal(await evaluate("document.querySelector('#usagePage').classList.contains('active')"), true);
    assert.equal(await evaluate("!!document.querySelector('.local-usage-section')"), false);
    assert.equal(await evaluate("document.querySelector('#sessionPercent').textContent"), "剩余 80%");
    assert.equal(await evaluate("document.querySelector('#allAccountsSection').checkVisibility()"), true);
    assert.equal(await evaluate("panelFixture.calls.some(c => ['dashboard','local-usage'].includes(c[0]))"), false);
    await click('#overviewRefreshBtn');
    assert.equal(await page.locator("#usagePage .quota-refresh").count(), 1);
    assert.equal(await evaluate("panelFixture.calls.filter(c => c[0] === 'quota' && c[1] === 'current').length"), 1);
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'current-quota')"), false);
    await evaluate("panelFixture.notify({scope:'account-quota', id:'current', patch:{quotaSnapshot:{...panelFixture.quota,session:{usedPercent:33,windowMinutes:300}}}})");
    assert.equal(await page.textContent("#sessionPercent"), "剩余 67%");
    assert.equal(await page.textContent("#allAccountsGrid .active .all-account-meter-head strong"), "剩余 67%");
    await capture('mac-quota');
    await evaluate("panelFixture.snapshot.platform = 'win32'; panelFixture.notify({scope: 'accounts'})"); await settle();

    await click('#usageTab');
    assert.equal(await evaluate("document.querySelector('#sessionPercent').textContent"), "剩余 80%");
    await evaluate("panelFixture.calls.length = 0; panelFixture.refreshError = '请稍后重试。'");
    await click('#overviewRefreshBtn');
    assert.match(await page.textContent("#overviewRefreshStatus"), /个失败/);
    assert.equal(await evaluate("document.querySelector('#sessionPercent').textContent"), "剩余 80%");
    await evaluate("panelFixture.refreshError = null; panelFixture.notify({scope:'quota'})");
    assert.equal(await evaluate("panelFixture.calls.filter(c => c[0] === 'current-quota' && c[1]?.online).length"), 0, "batch refresh never issues a second request for the active account");
    assert.equal(await evaluate("!!document.querySelector('#totalTokens')"), false);
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'local-usage')"), false);
    assert.equal(await evaluate(`(async () => {
      const card = document.querySelector('.all-account-card');
      const meter = card.querySelector('.all-account-meter');
      await panelFixture.notify({scope:'quota'});
      return card.isConnected && meter.isConnected;
    })()`), true, "quota updates reuse overview rows and meters");
    assert.equal(await evaluate("panelFixture.timers.size"), 1);
    await evaluate("Object.defineProperty(document,'hidden',{configurable:true,value:true}); document.dispatchEvent(new Event('visibilitychange'))");
    assert.equal(await evaluate("panelFixture.timers.size"), 0, "hide stops dashboard polling");
    await evaluate("delete document.hidden; document.dispatchEvent(new Event('visibilitychange'))");
    assert.equal(await evaluate("panelFixture.timers.size"), 1, "show restarts exactly one timer");
    await capture('usage');
    await click('#settingsBtn');
    await click('input[name="language"][value="en"]');
    assert.equal(await evaluate("panelFixture.snapshot.settings.language"), "en");
    assert.equal(await evaluate("document.documentElement.lang"), "en");
    assert.equal(await evaluate("document.querySelector('#settingsTitle').textContent"), "Settings");
    assert.equal(await evaluate("document.querySelector('label[for=autoSwitchCountdownSeconds]').textContent"), "Switch countdown");
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').value"), "45", "language changes preserve duration");
    assert.equal(await evaluate("document.querySelector('#sessionPercent').textContent"), "Remaining 80%", "language switch preserves known quota");
    assert.equal(await evaluate("document.querySelector('#appVersion').textContent"), `v${require('../package.json').version}`);
    assert.equal(await evaluate("document.querySelector('[data-account-id=backup] .account-name').textContent"), "备用工作账号", "user-provided names are not translated");
    assert.match(await evaluate("document.querySelector('#autoRecoverySummary').textContent"), /^Auto-switch:/);
    await evaluate("document.querySelectorAll('#settingsDialog details').forEach(details => { details.open = true; })"); await settle();
    assert.deepEqual(await evaluate(`(() => {
      const dialog = document.querySelector('#settingsDialog');
      const content = dialog.querySelector('.dialog-content');
      const heading = dialog.querySelector('.dialog-heading');
      const close = dialog.querySelector('[data-close-dialog]');
      const headingTop = heading.getBoundingClientRect().top;
      const closeTop = close.getBoundingClientRect().top;
      content.scrollTop = content.scrollHeight;
      const closeBounds = close.getBoundingClientRect();
      const result = { hidden: getComputedStyle(content).scrollbarWidth === 'none', scrollable: content.scrollTop > 0,
        titleFixed: heading.getBoundingClientRect().top === headingTop,
        closeFixed: closeBounds.top === closeTop,
        closeClickable: close.contains(document.elementFromPoint(closeBounds.x + closeBounds.width / 2, closeBounds.y + closeBounds.height / 2)),
        aboutVisible: dialog.querySelector('.about-actions').getBoundingClientRect().bottom <= content.getBoundingClientRect().bottom };
      return result;
    })()`), { hidden: true, scrollable: true, titleFixed: true, closeFixed: true, closeClickable: true, aboutVisible: true },
      "scrolling settings keeps the header and close button fixed while reaching About");
    await capture('settings-en-scrolled');
    await click('[data-close-dialog="settingsDialog"]');
    assert.equal(await evaluate("document.querySelector('#settingsDialog').open"), false, "close works after scrolling to the bottom");
    await click('#settingsBtn');
    await evaluate("document.querySelectorAll('#settingsDialog details').forEach(details => { details.open = false; }); panelFixture.snapshot.autoRecovery = {state: 'watching'}; panelFixture.notify({scope: 'accounts'})"); await settle();
    await evaluate("document.querySelector('#settingsDialog .dialog-content').scrollTop = 0");
    await evaluate("document.querySelector('input[name=language]:checked').focus()");
    await page.keyboard.press("ArrowLeft");

    await settle();
    assert.equal(await evaluate("document.documentElement.lang"), "zh-CN", "language options support keyboard selection");
    await click('input[name="language"][value="en"]');
    assert.equal(await evaluate("document.querySelector('.language-option.active input').value"), "en");
    await capture('settings-en');
    await evaluate("panelFixture.failSettings = true"); await click('input[name="language"][value="zh-CN"]');
    assert.equal(await evaluate("document.querySelector('input[name=language]:checked').value"), "en", "failed save restores the language selector");
    assert.equal(await evaluate("document.documentElement.lang"), "en", "failed save keeps the current language");
    assert.equal(await evaluate("document.querySelector('#settingsDialog .dialog-notice').textContent"), "Unable to save settings");
    await evaluate("panelFixture.failSettings = false");
    await click('[data-close-dialog="settingsDialog"]');
    await capture('usage-en');
    await click('#accountsTab');
    for (const width of [860, 1040]) {
      await page.setViewportSize({width: width, height: 720}); await settle();
      assert.equal(await evaluate("document.documentElement.scrollWidth > innerWidth"), false, `English overflow at ${width}`);
      assert.deepEqual(await evaluate(`Array.from(document.querySelectorAll('.account-card')).filter(card => {
        const quota = card.querySelector('.account-quota-preview').getBoundingClientRect();
        const actions = card.querySelector('.account-actions').getBoundingClientRect();
        return quota.right > actions.left || actions.right > card.getBoundingClientRect().right;
      }).map(card => card.dataset.accountId)`), [], `English account columns overlap at ${width}`);
      await capture(`accounts-en-${width}`);
    }
    await click('#settingsBtn');
    await click('input[name="language"][value="zh-CN"]');
    assert.equal(await evaluate("document.querySelector('#settingsTitle').textContent"), "设置");
    await click('[data-close-dialog="settingsDialog"]');
    await click('#usageTab');
    await evaluate("panelFixture.failQuota = true; panelFixture.allTotalTokens = 5432"); await click('#overviewRefreshBtn');
    assert.equal(await evaluate("document.querySelector('#sessionPercent').textContent"), "剩余 80%", "quota failure preserves last known quota");
    await evaluate("panelFixture.failQuota = false");
    await evaluate("if (document.getElementById('overviewPrivacyBtn').getAttribute('aria-pressed') !== 'true') document.getElementById('overviewPrivacyBtn').click()");
    for (const count of [100, 500, 1000]) {
      const result = await evaluate('(' + runBatchFixture.toString() + ')(' + count + ')');
      assert.deepEqual(result, { reads: 2, stateReads: 0, updates: count, preserved: true, hidden: true });
      console.log("Batch fixture:", count, "accounts,", result.reads, "overview reads,", result.updates, "live updates");
    }
    await click('#accountsTab');
    await evaluate("panelFixture.snapshot.accounts = []; panelFixture.notify({scope: 'accounts'})"); await settle();
    assert.match(await evaluate("document.querySelector('.empty-state').textContent"), /添加账号/);
    await click('.empty-state button');
    assert.equal(await evaluate("document.querySelector('#addAccountDialog').open"), true);
    await click('[data-close-dialog="addAccountDialog"]');
    await click('#settingsBtn');
    await click('input[name="language"][value="en"]');
    await page.reload(); await settle();
    assert.equal(await evaluate("document.documentElement.lang"), "en", "saved language is restored on a new renderer");
    assert.equal(await evaluate("document.querySelector('input[name=language]:checked').value"), "en");
    assert.equal(await evaluate("document.querySelector('#settingsBtn').textContent"), "Settings");
    await click('#settingsBtn');
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').value"), "45", "saved countdown is restored on a new renderer");
    assert.equal(await page.isChecked("#resumeOnSwitch"), true);
    assert.equal(await page.isChecked("#resumeTasks"), true);
    assert.equal(await page.isChecked("#switchOnExhaustion"), true);
    await evaluate("localStorage.removeItem('fixture.resume'); localStorage.removeItem('fixture.exhaustion')");
    }
    if (page.url() !== "about:blank") await evaluate("localStorage.setItem('fixture.language', 'zh-CN')");
    await page.setViewportSize({ width: 920, height: 620 });
    await page.goto("https://ui.test/index.html");
    assert.equal(await page.title(), "CapySwitch");
    assert.equal(await page.textContent(".topbar h1"), "CapySwitch");
    assert.equal(await page.textContent(".window-titlebar span"), "CapySwitch");
    await settle();
    const waitMotion = () => evaluate(`Promise.all(document.getAnimations()
      .filter(a => a.playState === 'running' && a.effect?.getComputedTiming().iterations !== Infinity)
      .map(a => a.finished.catch(() => {})))`);
    const positions = async selectors => {
      await waitMotion();
      return page.evaluate(list => list.map(selector => {
        const { x, y, width, height } = document.querySelector(selector).getBoundingClientRect();
        return [x, y, width, height].map(Math.round);
      }), selectors);
    };
    const actionPositions = (page, list) => positions([
      "#codexTab", "#gravityTab", "#accountsTab", "#usageTab", "#widgetBtn", "#settingsBtn",
      page + " .account-toolbar .primary-btn",
      list + " .account-card:first-child .account-expand-cue",
      list + " .account-card:first-child .account-more",
      list + " .account-card:nth-child(2) .account-action.primary",
    ]);
    const codexActions = await actionPositions("#accountsPage", "#accountList");
    const [widgetBox, settingsBox, moreBox, addBox] = await positions([
      "#widgetBtn", "#settingsBtn",
      '#accountsPage .toolbar-actions [popovertarget="transferMenu"]', "#addAccountBtn",
    ]);
    assert.deepEqual([widgetBox[0], widgetBox[2]], [moreBox[0], moreBox[2]], "widget button aligns horizontally with More");
    assert.deepEqual([settingsBox[0], settingsBox[2]], [addBox[0], addBox[2]], "settings button aligns horizontally with Add account");
    await page.mouse.move(460, 147);
    await settle();
    assert.equal(await page.locator(".topbar.glass-tracked").count(), 0);
    await capture("capyswitch-codex");
    await evaluate("panelFixture.calls.length = 0");
    await click("#gravityTab");
    assert.equal(await evaluate("document.querySelector('.provider-tabs').dataset.provider"), "gravity");
    assert.equal(await evaluate("getComputedStyle(document.querySelector('#gravityPage')).animationName"), "page-enter");
    await page.emulateMedia({ reducedMotion: "reduce" });
    assert.equal(await evaluate("getComputedStyle(document.querySelector('#gravityPage')).animationName"), "none");
    await page.locator("#gravityTab").hover();
    await page.mouse.down();
    await settle();
    assert.equal(await evaluate("getComputedStyle(document.querySelector('#gravityTab')).transform"), "none");
    await page.mouse.up();
    await click("#settingsBtn");
    assert.equal(await evaluate("getComputedStyle(document.querySelector('#settingsDialog'), '::backdrop').animationName"), "none");
    await page.keyboard.press("Escape");
    await page.emulateMedia({ forcedColors: "active" });
    assert.equal(await evaluate("getComputedStyle(document.querySelector('#gravityTab')).forcedColorAdjust"), "none");
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.provider-tabs'), '::before').display"), "none");
    await page.emulateMedia({ forcedColors: "none" });
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await verifyProviderSync("Tab");
    await waitMotion();
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.page.active')).transform"), "none");
    assert.equal(await evaluate("document.querySelector('#gravityCliBanner').hidden"), false, "missing CLI prompts installation");
    assert.equal(await evaluate("document.querySelector('#gravityCliBanner').getBoundingClientRect().top < document.querySelector('#gravitySharedPane').getBoundingClientRect().top"), true, "missing CLI banner renders prominently above the account list");
    await click("#gravityCliInstallBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["open-link", "antigravity-cli"]);
    await capture("antigravity-cli-missing");
    await click("#gravityAuthAddBtn");
    assert.equal(await evaluate("document.querySelector('#gravityAuthAddCliBox').hidden"), false, "add-account dialog shows install & refresh controls when CLI is missing");
    assert.equal(await evaluate("document.querySelector('#gravityDialogStartLoginBtn').disabled"), true);
    await click("#gravityDialogCliInstallBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["open-link", "antigravity-cli"]);
    await capture("antigravity-add-cli-missing");
    await click('[data-close-dialog="gravityAuthAddDialog"]');
    await click("#usageTab");
    assert.equal(await evaluate("document.querySelector('#gravityUsageCliBanner').hidden"), false, "usage page shows CLI install & refresh banner when CLI is missing");
    await click("#gravityUsageCliInstallBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["open-link", "antigravity-cli"]);
    await click("#accountsTab");
    await click("#gravityAuthAddBtn");
    await evaluate("panelFixture.installCliOnRefresh = true");
    await click("#gravityDialogCliRefreshBtn");
    assert.equal(await evaluate("document.querySelector('#gravityAuthAddCliBox').hidden"), true, "refresh inside add-account dialog hides CLI warning once detected");
    assert.equal(await evaluate("document.querySelector('#gravityDialogStartLoginBtn').disabled"), false, "refresh inside add-account dialog enables sign-in immediately");
    await click('[data-close-dialog="gravityAuthAddDialog"]');
    assert.equal(await evaluate("document.querySelector('#gravityCliBanner').hidden"), true, "refresh hides banner once CLI is detected");
    await click("#gravityUsageBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.find(c => c[0] === 'gravity-auth-usage')"), ["gravity-auth-usage"]);
    await evaluate("document.activeElement.blur()");
    assert.deepEqual(await actionPositions("#gravityPage", "#gravitySharedList"), codexActions);
    assert.deepEqual(await page.locator("#gravitySharedList .account-card:first-child .account-quota-preview strong").allTextContents(), ["剩余 90%", "剩余 97%"]);
    await capture("capyswitch-antigravity");
    for (const scope of ["gravity", "codex", "all"]) {
      await click("#gravityTransferBtn");
      assert.equal(await page.isVisible("#exportCredentialsBtn"), true);
      await click("#exportCredentialsBtn");
      if (scope === "all") await capture("capyswitch-export-options");
      await click('#exportScopeDialog [value="' + scope + '"]');
      await evaluate("document.querySelector('#transferPassword').value = document.querySelector('#transferConfirm').value = 'test-only-demo'");
      await click("#transferSubmit");
      assert.deepEqual(await evaluate("panelFixture.calls.filter(c => c[0] === 'portable-export').at(-1)"), ["portable-export", scope]);
      assert.equal(await evaluate("document.querySelector('#transferPassword').value"), "");
    }
    await evaluate("panelFixture.gravityAuth.desktop.statusUnknown = true; panelFixture.notify({scope:'gravity'})");
    await page.waitForFunction(() => document.querySelector("#gravityPrimaryOpen")?.disabled);
    assert.equal(await page.isVisible("#gravityUsageBtn"), true);
    await evaluate("panelFixture.gravityAuth.desktop.statusUnknown = false");
    await evaluate("panelFixture.gravityAuth.current.error='locked'; panelFixture.gravityAuth.accounts[0].usageError='reauth'; panelFixture.notify({scope:'gravity'})");
    await settle();
    assert.equal(await page.isVisible("#gravityRetryBtn"), true);
    assert.match(await page.textContent("#gravitySharedList"), /需重新登录 · 缓存/);
    await click("#gravityRetryBtn");
    assert.equal(await page.isVisible("#gravityRetryBtn"), false);
    await evaluate("delete panelFixture.gravityAuth.accounts[0].usageError; panelFixture.notify({scope:'gravity'})");
    await settle();
    await click('#gravitySharedList .account-expand-cue');
    assert.equal(await page.locator("#gravitySharedList .account-quota-details:visible .account-quota-metric").count(), 2);
    await click('#gravitySharedList .account-expand-cue');
    await click("#usageTab");
    assert.equal(await page.isVisible("#gravityUsagePage"), true);
    assert.equal(await page.isVisible("#usagePage"), false);
    assert.equal(await page.textContent("#gravitySessionPercent"), "剩余 90%");
    assert.equal(await page.textContent("#gravityWeeklyPercent"), "剩余 97%");
    assert.equal(await page.locator("#gravityAllAccountsGrid .all-account-card").count(), 2);
    assert.equal(await page.locator("#gravityAllAccountsGrid .all-account-card").last().locator(".all-account-meter-head strong").first().textContent(), "--");
    if (await page.getAttribute("#gravityOverviewPrivacyBtn", "aria-pressed") === "true") await click("#gravityOverviewPrivacyBtn");
    await evaluate("document.activeElement.blur()");
    await capture("capyswitch-antigravity-usage");
    const gravityRefresh = await positions(["#gravityOverviewRefreshBtn"]);
    assert.equal(await page.locator("#gravityUsagePage [data-group]").count(), 0);
    assert.doesNotMatch(await page.textContent("#gravityUsagePage"), /Claude|GPT/);
    assert.doesNotMatch(await page.textContent("#gravityPage"), /Claude|GPT/);
    await click("#gravityOverviewPrivacyBtn");
    assert.equal(await page.textContent("#gravityAllAccountsGrid .all-account-head strong"), "账号 1");
    assert.equal(await page.locator("#gravityUsagePage .quota-refresh").count(), 1);
    assert.equal(await page.textContent("#gravityPlanType"), "PRO");
    assert.deepEqual(await page.locator("#gravityAllAccountsGrid .plan-badge").allTextContents(), ["PRO", "ULTRA"]);
    await evaluate("panelFixture.gravityAuth.accounts[1].tier = null; panelFixture.notify({scope: 'gravity'})");
    await settle();
    assert.deepEqual(await page.locator("#gravityAllAccountsGrid .plan-badge").allTextContents(), ["PRO", "--"]);
    for (const [state, label] of [["pending", "查询中…"], ["unavailable", "未获取"], ["upgrade", "需升级"]]) {
      await evaluate(`panelFixture.gravityAuth.accounts[1].planState = '${state}'; panelFixture.notify({scope: 'gravity'})`);
      await settle();
      assert.deepEqual(await page.locator("#gravityAllAccountsGrid .plan-badge").allTextContents(), ["PRO", label]);
      assert.equal(await page.textContent("#gravityPlanType"), "PRO");
    }
    await evaluate("panelFixture.gravityAuth.accounts[1].tier = 'Google AI Ultra'; delete panelFixture.gravityAuth.accounts[1].planState");
    await click("#gravityOverviewRefreshBtn");
    assert.equal(await evaluate("panelFixture.calls.filter(c => c[0] === 'gravity-auth-usage').length"), 3);
    assert.deepEqual(
      await evaluate("panelFixture.calls.filter(c => c[0] === 'gravity-auth-usage').slice(-2)"),
      [["gravity-auth-usage", "ag-1"], ["gravity-auth-usage", "ag-2"]]
    );
    assert.equal(await page.locator("#gravityAllAccountsGrid .all-account-card").last().locator(".all-account-meter-head strong").first().textContent(), "剩余 80%");
    assert.equal(await evaluate("panelFixture.calls.some(c => ['gravity-auth-switch', 'current-quota'].includes(c[0]))"), false);
    await evaluate(`(() => {
      const auth = panelFixture.gravityAuth;
      window.savedAuth = structuredClone(auth);
      auth.current = { signedIn:true, email:"external@example.test" };
      auth.activeAccountId = null;
      auth.accounts.forEach(a => a.isActive = false);
      panelFixture.notify({scope:"gravity"});
    })()`);
    await settle();
    await click("#gravityOverviewRefreshBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.filter(c => c[0] === 'gravity-auth-usage').slice(-3)"),
      [["gravity-auth-usage"], ["gravity-auth-usage", "ag-1"], ["gravity-auth-usage", "ag-2"]]);
    assert.match(await page.textContent("#gravityOverviewRefreshStatus"), /3\/3/);
    assert.equal(await page.textContent("#gravitySessionPercent"), "剩余 90%");
    await evaluate("panelFixture.gravityAuth.current.email='different@example.test'; panelFixture.notify({scope:'gravity'})");
    await settle();
    assert.equal(await page.textContent("#gravitySessionPercent"), "--");
    await evaluate("panelFixture.gravityAuth.accounts = []; panelFixture.notify({scope:'gravity'})");
    await settle();
    await evaluate("window.savedUsage=codexAuth.gravityAuthUsage; codexAuth.gravityAuthUsage=async()=>({usage:savedAuth.accounts[0].usage,accountId:null})");
    await click("#gravityOverviewRefreshBtn");
    assert.equal(await page.textContent("#gravitySessionPercent"), "剩余 90%");
    await evaluate("codexAuth.gravityAuthUsage=window.savedUsage; panelFixture.gravityAuth=window.savedAuth; panelFixture.notify({scope:'gravity'})");
    await settle();
    await click("#codexTab");
    assert.equal(await page.isVisible("#usagePage"), true);
    assert.equal(await page.textContent("#sessionPercent"), "剩余 80%");
    assert.equal(await page.textContent("#allAccountsGrid .all-account-head strong"), "账号 1");
    await click("#overviewPrivacyBtn");
    await evaluate("document.activeElement.blur()");
    assert.deepEqual(await positions(["#overviewRefreshBtn"]), gravityRefresh);
    await capture("capyswitch-codex-usage");
    await evaluate("window.beforeQuota = codexAuth.getAllAccountsQuota; codexAuth.getAllAccountsQuota = () => new Promise(resolve => window.finishQuota = resolve)");
    await click("#usageTab");
    await click("#gravityTab");
    await evaluate("window.finishQuota(panelFixture.snapshot); codexAuth.getAllAccountsQuota = window.beforeQuota");
    await settle();
    assert.equal(await page.textContent("#gravitySessionPercent"), "剩余 90%");
    assert.equal(await page.isVisible("#gravityUsagePage"), true);
    assert.equal(await page.textContent("#gravityAllAccountsGrid .all-account-head strong"), "主号");
    await click("#accountsTab");
    await click("#gravityAuthAddBtn");
    await page.fill("#gravityAuthLabelInput", "粘贴码新号");
    await click("#gravityDialogStartLoginBtn");
    await page.waitForSelector("#gravityLoginPanel:not([hidden])");
    await capture("antigravity-paste-login");
    await click("#gravityLoginOpenBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["gravity-auth-login-open"]);
    await page.fill("#gravityLoginCodeInput", "4/0AeanS0MockAuthCode");
    await evaluate(`(() => {
      window.origGravitySubmit = codexAuth.gravityAuthLoginSubmit;
      codexAuth.gravityAuthLoginSubmit = async pasted => {
        panelFixture.calls.push(["gravity-auth-login-submit", pasted]);
        panelFixture.gravityAuth.login = {
          flowId: 1,
          state: "verifying",
          url: null,
          message: "正在校验授权码并读取账号信息…",
          error: null,
          canCancel: true,
          canOpen: false,
        };
        return structuredClone(panelFixture.gravityAuth.login);
      };
    })()`);
    await click("#gravityLoginSubmitBtn");
    assert.equal(await evaluate("document.querySelector('#gravityLoginSubmitBtn').disabled"), true, "verifying state keeps submit button disabled after withAction");
    assert.equal(await page.textContent("#gravityLoginSubmitBtn"), "校验中");
    await evaluate(`(() => {
      codexAuth.gravityAuthLoginSubmit = window.origGravitySubmit;
      panelFixture.gravityAuth.accounts.push({
        id: "ag-3",
        displayName: "粘贴码新号",
        email: "new@example.com",
        tier: "Pro",
        isActive: false,
        usage: null,
      });
      panelFixture.gravityAuth.login = {
        flowId: 1,
        state: "done",
        url: null,
        message: "已保存新账号；当前 Antigravity 登录未改变，可在列表中一键切换。",
        error: null,
        canCancel: false,
        canOpen: false,
      };
      return panelFixture.notify({ scope: "gravity" });
    })()`);
    await settle();
    assert.equal(await evaluate("document.querySelector('#gravityLoginPanel').hidden"), true, "completed login closes paste panel");
    assert.equal(await page.locator("#gravitySharedList .account-card").count(), 3);
    await evaluate("panelFixture.gravityAuth.accounts[1].usage = {buckets: panelFixture.gravityAuth.accounts[0].usage.buckets.slice(2)}");
    await click('[data-gravity-auth-id="ag-2"] .account-action.primary');
    assert.deepEqual(await evaluate("panelFixture.calls.find(c => c[0] === 'gravity-auth-switch')"), ["gravity-auth-switch", "ag-2", true]);
    assert.equal(await page.textContent("#gravityPrimaryOpen"), "重启 Antigravity");
    await evaluate("document.activeElement.blur()");
    await capture("antigravity-shared");
    await click("#gravityPrimaryOpen");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["gravity-restart"]);
    await click("#settingsBtn");
    assert.equal(await page.textContent("#restartBtn"), "重启 Agent");
    assert.equal(await page.textContent("#restartAfterSwitchLabel"), "切换后重启 Agent");
    await evaluate("panelFixture.calls.length = 0");
    await click("#restartBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["gravity-restart"], "settings Restart Agent restarts Antigravity on Antigravity tab");
    await click("#restartAfterSwitch");
    await click('[data-close-dialog="settingsDialog"]');
    assert.match(await page.textContent("#gravitySharedHint"), /手动重启 Antigravity/);
    await click('[data-gravity-auth-id="ag-1"] .account-action.primary');
    assert.deepEqual(await evaluate("panelFixture.calls.filter(c => c[0] === 'gravity-auth-switch').at(-1)"), ["gravity-auth-switch", "ag-1", false], "Antigravity switch respects restartAfterSwitch=false");
    await click("#settingsBtn");
    await click("#restartAfterSwitch");
    await click('[data-close-dialog="settingsDialog"]');
    await click('[data-gravity-auth-id="ag-2"] .account-action.primary');
    assert.equal(await page.locator("#gravityModeSpaces, #gravitySpacesPane, #gravityMenu, #gravityDialog, #gravityHandoffDialog, .gravity-mode-bar").count(), 0);
    assert.equal(await page.isVisible("#gravitySharedList"), true);
    await click("#usageTab");
    assert.equal(await page.textContent("#gravitySessionPercent"), "--", "switch clears the previous account's quota");
    await click("#accountsTab");
    await click("#codexTab");
    assert.equal(await page.isVisible("#accountsPage"), true);
    assert.equal(await page.locator("#accountList .account-card").count(), 4);
    await page.goto("https://ui.test/widget.html");
    await page.setViewportSize({width: 304, height: 470});
    assert.equal(await page.title(), "CapySwitch");
    assert.match(await page.textContent(".brand-version"), /^CapySwitch /);
    await settle();
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'resize-widget')"), false);
    assert.equal(await evaluate("accountList.scrollHeight > accountList.clientHeight"), true);
    await evaluate("panelFixture.gravityAuth.cli.supportsUsage = true; panelFixture.gravityAuth.desktop.running = true; panelFixture.calls.length = 0");
    await click("#restartBtn");
    assert.equal(await page.textContent("#restartBtn"), "确认重启");
    await click("#gravityQuick");
    assert.equal(await page.getAttribute("#gravityQuick", "aria-pressed"), "true");
    assert.equal(await page.isVisible("#accountList"), false);
    assert.equal(await page.textContent("#currentIdentity"), "personal@example.com");
    assert.equal(await page.textContent("#sessionPercent"), "剩余 90%");
    assert.equal(await page.textContent("#weeklyPercent"), "剩余 97%");
    assert.equal(await page.textContent("#resetCreditsInfo"), "Gemini · PRO");
    assert.equal(await page.textContent("#gravityQuickList .gravity-row-plan"), "PRO");
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.quota-card')).animationName"), "gravity-in");
    await page.emulateMedia({ reducedMotion: "reduce" });
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.quota-card')).animationName"), "none");
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await page.setViewportSize({ width: 288, height: 475 });
    await evaluate("panelFixture.gravityAuth.cli.installed = true; panelFixture.notify({scope:'gravity'})");
    await settle();
    assert.deepEqual(await page.locator("#gravityQuickList .gravity-row-plan").allTextContents(), ["PRO", "ULTRA"]);
    assert.equal(await evaluate("document.documentElement.scrollWidth > innerWidth"), false);
    await evaluate("document.activeElement.blur()");
    await capture("antigravity-widget-plans");
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.accounts')).transform"), "none");
    await evaluate("panelFixture.gravityAuth.accounts[0].tier='Gemini Enterprise'; panelFixture.notify({scope:'gravity'})");
    await settle();
    assert.equal(await page.textContent("#resetCreditsInfo"), "Gemini · ENTERPRISE");
    await evaluate("panelFixture.gravityAuth.accounts[0].tier='  '; panelFixture.gravityAuth.current.tier='  '; panelFixture.notify({scope:'gravity'})");
    await settle();
    assert.equal(await page.textContent("#resetCreditsInfo"), "Gemini");
    await page.emulateMedia({ forcedColors: "active" });
    assert.equal(await evaluate("getComputedStyle(document.querySelector('#gravityQuick')).forcedColorAdjust"), "none");
    assert.equal(await evaluate("getComputedStyle(document.querySelector('#widgetProviders'), '::before').display"), "none");
    await page.emulateMedia({ forcedColors: "none" });
    await evaluate("panelFixture.gravityAuth.accounts[0].tier=panelFixture.gravityAuth.current.tier='Google AI Pro'");
    await page.setViewportSize({width: 304, height: 470});
    await evaluate("panelFixture.gravityAuth.cli.installed = false; panelFixture.notify({scope:'gravity'})");
    await settle();
    assert.equal(await page.textContent("#restartBtn"), "重启 Antigravity");
    assert.equal(await evaluate("panelFixture.calls.some(c => ['gravity-auth-switch','switch','restart','gravity-restart','gravity-auth-usage'].includes(c[0]))"), false);
    await click("#mainBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["main", "gravity"]);
    await verifyProviderSync("Quick");
    const codexReads = await evaluate("panelFixture.calls.filter(c => c[0] === 'current-quota').length");
    await evaluate(`window.originalManual = codexAuth.gravityAuthUsage;
      codexAuth.gravityAuthUsage = async (...args) => {
        const result = await originalManual(...args);
        panelFixture.notify({scope:"gravity"});
        return result;
      }`);
    await click("#refreshBtn");
    assert.equal(await page.textContent("#toast"), "Antigravity 额度已刷新");
    assert.equal(await evaluate("panelFixture.calls.filter(c => c[0] === 'gravity-auth-usage').length"), 1);
    assert.equal(await evaluate("panelFixture.calls.filter(c => c[0] === 'current-quota').length"), codexReads, "refreshing Antigravity must not read Codex quota");
    await click("#restartBtn");
    assert.equal(await page.textContent("#restartBtn"), "确认重启");
    await click("#restartBtn");
    assert.equal(await evaluate("panelFixture.calls.filter(c => c[0] === 'gravity-restart').length"), 1);
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'restart')"), false);
    await click('#gravityQuickList [data-gravity-auth-id="ag-2"] button');
    assert.deepEqual(await evaluate("panelFixture.calls.filter(c => c[0] === 'gravity-auth-switch').at(-1)"), ["gravity-auth-switch", "ag-2", true]);
    assert.equal(await page.textContent('#gravityQuickList [data-gravity-auth-id="ag-2"] button'), "当前");
    await evaluate("document.activeElement.blur()");
    assert.equal(await page.locator("#gravityQuickList [data-gravity-id]").count(), 0);
    assert.equal(await page.textContent("#currentIdentity"), "studio@example.com");
    assert.equal(await page.textContent("#sessionPercent"), "--");
    await capture("antigravity-widget");
    await evaluate(`(() => {
      window.origGravityUsage = codexAuth.gravityAuthUsage;
      codexAuth.gravityAuthUsage = () => new Promise(resolve => { window.finishGravityUsage = resolve; });
    })()`);
    await click("#refreshBtn");
    await click("#codexQuick");
    await click("#gravityQuick");
    assert.equal(await page.textContent("#currentIdentity"), "studio@example.com", "switching back during in-flight usage refresh renders immediately");
    assert.equal(await evaluate("document.querySelector('#refreshBtn').disabled"), true, "in-flight usage refresh keeps refresh button disabled");
    await evaluate("window.finishGravityUsage({ usage: panelFixture.gravityAuth.accounts[0].usage }); codexAuth.gravityAuthUsage = window.origGravityUsage");
    await settle();
    await evaluate("window.dispatchEvent(new StorageEvent('storage', { key: 'codexauth.language', newValue: 'en' }))");
    await settle();
    assert.equal(await page.getAttribute("#pinBtn", "title"), "Pin on top and lock position");
    await evaluate("window.dispatchEvent(new StorageEvent('storage', { key: 'codexauth.language', newValue: 'zh-CN' }))");
    await settle();
    assert.equal(await page.getAttribute("#pinBtn", "title"), "钉住：置顶并锁定位置");
    await evaluate("window.savedAuth = codexAuth.gravityAuthState; codexAuth.gravityAuthState = () => new Promise(done => window.lateAuth = done); panelFixture.notify({scope:'gravity'})");
    await click("#codexQuick");
    await evaluate("lateAuth(panelFixture.gravityAuth); codexAuth.gravityAuthState = window.savedAuth");
    await settle();
    assert.equal(await page.textContent("#currentIdentity"), "work@example.com");
    assert.equal(await page.textContent("#sessionPercent"), "剩余 80%");
    assert.equal(await page.textContent("#restartBtn"), "重启 Codex");
    assert.equal(await page.isVisible("#accountList"), true);
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'resize-widget')"), false, "provider switches must preserve the user's window size");
    await evaluate("panelFixture.gravityAuth.accounts = []; panelFixture.gravityAuth.desktop.installed = false");
    await click("#gravityQuick");
    assert.equal(await page.textContent("#gravityQuickList .empty"), "未找到 Antigravity 桌面版。");
    await evaluate("panelFixture.gravityAuth.desktop.installed = true");
    await click("#codexQuick");
    if (gravityOnly) {
      await click("#gravityQuick");
      assert.deepEqual(await page.locator("#gravityQuickList [data-gravity-id]").evaluateAll(rows => rows.map(row => row.dataset.gravityId)), ["primary"]);
      assert.deepEqual(errors, []);
      console.log("Shared sign-in, switch, quota, restart and widget checks passed. No isolated windows.");
      return;
    }
    assert.deepEqual(errors, [], "renderer errors");
    await close();
    ({page, errors, close} = await fixture(1040, 720, `(${installFixture.toString()})(${JSON.stringify(require('../package.json').version)}, "darwin");
      panelFixture.snapshot.settings.language = "zh-CN";
      window.macIntervals = [];
      const originalInterval = window.setInterval;
      window.setInterval = (callback, delay) => { macIntervals.push({callback, delay}); return originalInterval(callback, delay); };
      for (const method of ["resizeWidget", "getWidgetTopmost", "widgetPointerEnter", "widgetPointerLeave", "startWidgetResize", "getAllUsage"]) {
        codexAuth[method] = async () => { throw new Error("Unexpected desktop/usage call: " + method); };
      }`));
    await page.goto("https://ui.test/index.html");
    await settle();
    await page.setViewportSize({width: 860, height: 620});
    assert.equal(await page.isVisible(".window-titlebar"), false, "macOS keeps the system title bar");
    assert.equal(await page.isVisible(".topbar h1"), false, "the main panel has no duplicate title");
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.provider-tabs')).width"), "308px");
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.topbar')).display"), "grid");
    await click("#widgetBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["show-widget"]);
    await capture("mac-flat-main");
    await evaluate("panelFixture.originalAccounts = panelFixture.snapshot.accounts;");
    const showAccounts = async (count) => {
      await evaluate(`panelFixture.snapshot.accounts = Array.from({length: ${count}}, (_, i) => ({
        ...panelFixture.originalAccounts[i % panelFixture.originalAccounts.length], id: 'layout-' + i, isActive: i === 0,
      })); panelFixture.notify({ scope: 'accounts' });`);
      await settle();
    };
    for (const [tab, list, summary] of [
      ['#accountsTab', '#accountList', '.current-account-bar'],
      ['#usageTab', '#allAccountsGrid', '.quota-grid'],
    ]) {
      await click(tab);
      await evaluate("Promise.all(document.getAnimations().map(animation => animation.finished.catch(() => {})))");
      const layout = () => evaluate(`(() => {
        const list = document.querySelector('${list}');
        return {
          topbarY: document.querySelector('.topbar').getBoundingClientRect().top,
          summaryY: document.querySelector('${summary}').getBoundingClientRect().top,
          pageOverflow: document.documentElement.scrollHeight - innerHeight,
          height: list.clientHeight, contentHeight: list.scrollHeight, scrollTop: list.scrollTop,
        };
      })()`);
      await showAccounts(3);
      const short = await layout();
      assert.equal(short.height, short.contentHeight, `${tab}: three accounts fit naturally`);
      await showAccounts(24);
      const before = await layout();
      assert.ok(before.height > short.height && before.height < before.contentHeight, `${tab}: many accounts fill the available height and scroll`);
      if (tab === '#accountsTab') await click('[data-account-id=layout-0] .account-more');
      await evaluate(`document.querySelector('${list}').scrollTop = document.querySelector('${list}').scrollHeight`);
      await settle();
      const after = await layout();
      assert.ok(after.scrollTop > 0, `${tab}: can reach the last row`);
      assert.equal(after.pageOverflow, 0, `${tab}: the document does not scroll`);
      assert.equal(after.topbarY, before.topbarY, `${tab}: tabs stay in place`);
      assert.equal(after.summaryY, before.summaryY, `${tab}: summary stays in place`);
      assert.equal(await evaluate("document.querySelector('#accountMenu').matches(':popover-open')"), false);
    }
    await evaluate("panelFixture.snapshot.accounts = panelFixture.originalAccounts; panelFixture.notify({ scope: 'accounts' });");
    await click('#accountsTab');
    await click("#autoRecoverySummary");
    assert.equal(await evaluate("document.querySelector('#settingsDialog').open"), true);
    assert.equal(await evaluate("document.querySelector('#autoSwitchOnLimit').checkVisibility()"), true);
    assert.equal(await page.isVisible("#recentResumeHelp"), false);
    await click("#autoSwitchOnLimit");
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoSwitchOnLimit"), true);
    assert.equal(await evaluate("document.querySelector('#autoSwitchCountdownSeconds').disabled"), false);
    await click("#autoSwitchOnLimit");
    assert.equal(await evaluate("panelFixture.snapshot.settings.autoSwitchOnLimit"), false);
    await click('[data-close-dialog="settingsDialog"]');
    assert.equal(await evaluate("document.querySelector('#codexTab').checkVisibility()"), true, "macOS topbar shows Codex provider button");
    assert.equal(await evaluate("document.querySelector('#gravityTab').checkVisibility()"), true, "macOS topbar shows Antigravity provider button");
    assert.equal(await evaluate("document.documentElement.scrollWidth > innerWidth"), false, "macOS topbar with provider switcher does not overflow at 860px");
    await click("#gravityTab");
    assert.equal(await evaluate("panelFixture.snapshot.settings.lastProvider"), "gravity");
    assert.equal(await page.textContent("#trayQuotaLabel"), "菜单栏额度");
    assert.equal(await page.isVisible("#gravityPage"), true, "macOS switches to Antigravity accounts page");
    assert.equal(await evaluate("document.querySelector('#gravityCliBanner').hidden"), false, "macOS shows missing CLI banner");
    await click("#gravityCliInstallBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["open-link", "antigravity-cli"], "macOS opens official CLI install docs");
    assert.equal(await page.locator("#gravitySharedList .account-card").count(), 2);
    assert.equal(await evaluate("document.documentElement.scrollWidth > innerWidth"), false, "macOS Antigravity page does not overflow");
    await capture("mac-antigravity");
    await click("#usageTab");
    assert.equal(await page.isVisible("#gravityUsagePage"), true, "macOS switches to Antigravity quota page");
    assert.equal(await evaluate("document.querySelector('#gravityUsageCliBanner').hidden"), false, "macOS usage page shows missing CLI banner");
    assert.equal(await page.textContent("#gravitySessionPercent"), "剩余 90%");
    await click("#codexTab");
    await click("#accountsTab");
    await page.goto("https://ui.test/widget.html");
    await page.setViewportSize({width: 288, height: 560});
    await settle();
    assert.equal(await evaluate("document.body.classList.contains('mac-tray-panel')"), true);
    assert.equal(await evaluate("document.body.classList.contains('dual-widget')"), true, "macOS and Windows share the flat widget layout");
    assert.equal(await evaluate("document.querySelector('#widgetProviders').hidden"), false, "macOS menu bar panel shows provider switcher");
    assert.equal(await evaluate("document.querySelectorAll('.account-row').length"), 4);
    assert.equal(await evaluate("document.querySelector('#sessionPercent').textContent"), "剩余 80%");
    assert.equal(await evaluate("document.querySelector('#weeklyPercent').textContent"), "剩余 60%");
    assert.equal(await evaluate("document.querySelector('[data-account-id=current] [data-action=switch]').disabled"), true);
    assert.equal(await evaluate("document.querySelector('#pinBtn').checkVisibility()"), false);
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.widget-head')).webkitAppRegion"), "no-drag");
    // CI macOS hosts can enable reduced transparency. Exercise both supported
    // appearances explicitly rather than assuming the host's accessibility mode.
    const cdp = await page.context().newCDPSession(page);
    const media = async reduced => cdp.send("Emulation.setEmulatedMedia", {
      features: [{ name: "prefers-reduced-transparency", value: reduced ? "reduce" : "no-preference" },
        { name: "prefers-contrast", value: "no-preference" }, { name: "forced-colors", value: "none" }],
    });
    await media(false); await settle();
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.quota-card')).backgroundImage"), "none");
    assert.equal(await page.inputValue("#opacityRange"), "98");
    for (const selector of [".accounts", ".quota-card"]) {
      assert.deepEqual(await page.locator(selector).evaluate(el => {
        const style = getComputedStyle(el);
        return [style.borderRadius, style.boxShadow, style.backgroundColor];
      }), ["0px", "none", "rgba(0, 0, 0, 0)"]);
    }
    await media(true); await settle();
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.quota-card')).backgroundImage"), "none");
    await media(false); await settle();
    assert.equal(await evaluate("document.documentElement.scrollWidth > innerWidth"), false);
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.widget')).boxShadow"), "none");
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.accounts')).paddingLeft"), "0px");
    assert.deepEqual(await evaluate(`Array.from(document.querySelectorAll('.account-row')).filter(row => {
      const label = row.querySelector('.account-label').getBoundingClientRect();
      const actions = row.querySelector('.account-row-actions').getBoundingClientRect();
      return label.right > actions.left || actions.right > row.getBoundingClientRect().right;
    }).map(row => row.dataset.accountId)`), [], "compact account actions do not overlap long names");
    await click('#refreshBtn');
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'current-quota' && c[1]?.force)"), true);
    await evaluate(`(() => {
      const backup = panelFixture.snapshot.accounts.find(account => account.id === 'backup');
      backup.quotaSnapshot.resetCredits = { availableCount: 1, checkedAt: new Date(Date.now() - 86400000).toISOString(), source: 'online-account' };
      codexAuth.checkAccountQuota = async id => {
        panelFixture.calls.push(['quota', id]);
        backup.quotaSnapshot.resetCredits = { availableCount: 0, checkedAt: new Date().toISOString(), source: 'online-account' };
        return { refreshed: true, reason: '已刷新' };
      };
      panelFixture.notify({scope: 'accounts'});
    })()`);
    await settle();
    await click('[data-account-id=backup]');
    assert.match(await evaluate("document.querySelector('.account-quota-popover').textContent"), /剩余 80%/);
    assert.equal(await evaluate("document.querySelector('.account-quota-popover .account-reset-credits').textContent"), "重置待刷新");
    assert.equal(await evaluate("document.querySelector('.account-quota-popover .account-reset-credits').title"), "重置待刷新");
    const resetLabels = await evaluate(`(() => {
      const fresh = { availableCount: 1, checkedAt: new Date().toISOString(), source: "online-account" };
      return [
        null,
        { ...fresh, availableCount: 0, checkedAt: new Date(Date.now() - 301000).toISOString() },
        { ...fresh, source: "account-cache" },
        { ...fresh, credits: [{ status: "available", expiresAt: Date.now() / 1000 - 1 }] },
        fresh,
      ].map(reset => CodexQuotaUI.resetCreditsLabel(reset, { compact: true }));
    })()`);
    assert.deepEqual(resetLabels, ["重置待刷新", "重置待刷新", "重置待刷新", "重置待刷新", "重置 1 次"]);
    await click('.account-quota-popover [data-action=refresh-quota]');
    assert.deepEqual(await evaluate("panelFixture.calls.find(c => c[0] === 'quota')"), ["quota", "backup"]);
    assert.equal(await evaluate("document.querySelector('.account-quota-popover .account-reset-credits').textContent"), "重置 0 次");
    await evaluate("window.dispatchEvent(new KeyboardEvent('keydown', {key:'Escape'}))"); await settle();
    await click('[data-account-id=backup] [data-action=switch]');
    assert.deepEqual(await evaluate("panelFixture.calls.find(c => c[0] === 'switch')"), ['switch', 'backup', {restartCodex: true}]);
    await evaluate("codexAuth.checkForUpdates = async () => { throw new Error('offline') }");
    await click("#checkUpdatesBtn");
    assert.equal(await page.textContent("#toast"), "检查失败，可点击重试");
    await click('[data-account-id=current] [data-action=reauth]');
    assert.equal(await page.textContent('[data-account-id=current] [data-action=reauth]'), "确认重登");
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'reauth')"), false);
    await click('[data-account-id=current] [data-action=reauth]');
    assert.equal(await evaluate("panelFixture.calls.filter(c => c[0] === 'reauth' && c[1] === 'current').length"), 1);
    await click('[data-account-id=reauth] [data-action=reauth]');
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'reauth' && c[1] === 'reauth')"), true);
    await click('#settingsBtn');
    assert.equal(await evaluate("document.querySelector('#settingsPanel').hidden"), false);
    assert.equal(await evaluate("document.querySelector('#settingsPanel input[type=checkbox]')"), null);
    await click('#settingsBtn');
    await click('#mainBtn');
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'main')"), true);
    await evaluate("window.dispatchEvent(new KeyboardEvent('keydown', {key:'Escape'}))"); await settle();
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'hide')"), true);
    assert.equal(await evaluate("macIntervals.some(timer => timer.delay === 60000)"), false, "macOS receives the main process tick");
    assert.equal(await evaluate("macIntervals.some(timer => timer.delay === 5000)"), false);
    const callsBeforeHidden = await evaluate("panelFixture.calls.length");
    await evaluate("Object.defineProperty(document, 'hidden', {configurable:true, value:true}); document.dispatchEvent(new Event('visibilitychange')); panelFixture.notify({scope:'quota'})");
    await settle();
    assert.equal(await evaluate("panelFixture.calls.length"), callsBeforeHidden, "hidden menu panel does not poll quota");
    assert.equal(await evaluate("panelFixture.timers.size"), 0, "hidden menu panel removes its refresh timer entirely");
    await evaluate("delete document.hidden");
    const heights = [];
    await evaluate("panelFixture.allAccounts = structuredClone(panelFixture.snapshot.accounts)");
    for (const count of [0, 1, 3, 12]) {
      await evaluate(`panelFixture.snapshot.accounts = Array.from({length:${count}}, (_, i) => ({...panelFixture.allAccounts[i % 4], id:'sized-'+i})); panelFixture.notify({scope:'accounts'})`);
      await settle();
      const desiredHeight = await evaluate("panelFixture.panelHeight");
      heights.push(desiredHeight);
      await page.setViewportSize({width: 288, height: Math.min(600, desiredHeight)}); await settle();
      if (count === 3) {
        assert.ok(await evaluate(`(() => {
          const row = document.querySelector('.account-row:last-child').getBoundingClientRect();
          return innerHeight - row.bottom < 32;
        })()`), "three accounts have no empty lower block");
        await capture('mac-menu-bar-3-accounts');
      }
      if (count === 12) assert.equal(await evaluate("document.querySelector('#accountList').scrollHeight > document.querySelector('#accountList').clientHeight"), true);
    }
    assert.ok(heights[1] <= heights[2] - 90 && heights[2] < heights[3], "height follows visible row count");
    await evaluate("panelFixture.snapshot.accounts = panelFixture.allAccounts.slice(0,3); panelFixture.notify({scope:'accounts'})"); await settle();
    await page.setViewportSize({width: 288, height: await evaluate("panelFixture.panelHeight")}); await settle();
    await capture('mac-menu-bar');
    await evaluate("panelFixture.calls.length = 0");
    await click("#gravityQuick");
    assert.equal(await page.getAttribute("#gravityQuick", "aria-pressed"), "true");
    assert.equal(await evaluate("panelFixture.snapshot.settings.lastProvider"), "gravity");
    assert.equal(await page.isVisible("#gravityQuickList"), true, "macOS menu bar panel switches to Antigravity quick list");
    assert.equal(await evaluate("document.querySelector('#gravityWidgetCliBanner').hidden"), false, "macOS menu bar panel shows CLI install banner when agy is missing");
    await click("#gravityWidgetCliInstallBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["open-link", "antigravity-cli"], "macOS menu bar panel opens CLI install docs");
    await page.setViewportSize({width: 288, height: await evaluate("panelFixture.panelHeight")}); await settle();
    assert.equal(await evaluate("document.documentElement.scrollWidth > innerWidth"), false, "macOS Antigravity menu bar panel with CLI banner does not overflow");
    await capture("mac-menu-bar-antigravity-cli-missing");
    await evaluate("panelFixture.installCliOnRefresh = true");
    await click("#gravityWidgetCliRefreshBtn");
    assert.equal(await evaluate("document.querySelector('#gravityWidgetCliBanner').hidden"), true, "macOS menu bar panel hides CLI banner after re-detecting agy");
    assert.equal(await page.textContent("#currentIdentity"), "personal@example.com");
    assert.equal(await page.textContent("#sessionPercent"), "剩余 90%");
    assert.equal(await page.textContent("#weeklyPercent"), "剩余 97%");
    assert.equal(await page.textContent("#restartBtn"), "打开 Antigravity");
    await page.setViewportSize({width: 288, height: await evaluate("panelFixture.panelHeight")}); await settle();
    assert.equal(await evaluate("document.documentElement.scrollWidth > innerWidth"), false, "macOS Antigravity menu bar panel does not overflow");
    await capture("mac-menu-bar-antigravity");
    await click("#mainBtn");
    assert.deepEqual(await evaluate("panelFixture.calls.at(-1)"), ["main", "gravity"], "macOS menu bar panel passes gravity provider to main window");
    await click("#codexQuick");
    assert.equal(await page.isVisible("#accountList"), true, "macOS menu bar panel returns cleanly to Codex");
    await evaluate("document.body.classList.add('panel-closing')");
    await evaluate("Promise.all(document.getAnimations().map(animation => animation.finished.catch(() => {})))");
    assert.equal(await evaluate("getComputedStyle(document.body).opacity"), "0");
    await cdp.send("Emulation.setEmulatedMedia", {features:[{name:"prefers-reduced-motion",value:"reduce"}]});
    assert.equal(await evaluate("getComputedStyle(document.body).transform"), "none");
    await cdp.detach();
    // The login setting remains available only in the main window; normal
    // status has no explanatory paragraph, while actionable errors stay visible.
    await page.goto("https://ui.test/index.html"); await settle();
    await click('#settingsBtn');
    assert.equal(await evaluate("document.querySelector('#loginItemStatus').hidden"), true);
    assert.equal(await evaluate("document.querySelector('#restartAfterSwitchLabel').textContent"), "切换后重启");
    await click('#launchAtLogin');
    assert.equal(await evaluate("panelFixture.calls.some(c => c[0] === 'settings' && c[1].launchAtLogin === true)"), true);
    await evaluate("panelFixture.failSettings = true"); await click('#launchAtLogin');
    assert.equal(await evaluate("document.querySelector('#launchAtLogin').checked"), true);
    assert.equal(await evaluate("document.querySelector('#loginItemStatus').hidden"), false);
    assert.deepEqual(errors, [], "renderer errors");
    console.log("Panel validation passed: requested layouts/interactions, shared flat desktop widget, quota cards/details, switch/reauth, manual refresh, anchored controls and no hidden quota polling. Mock APIs only.");
    console.log(`Screenshots: ${output}`);
  } finally {
    await close();
  }
}

run().catch(error => { console.error(error); process.exitCode = 1; });
