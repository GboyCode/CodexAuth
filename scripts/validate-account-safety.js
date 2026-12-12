// Fake credentials and process/desktop adapters only. Never accesses live accounts.
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const os = require("node:os");
const path = require("node:path");
const vm = require("node:vm");
const { createRequire } = require("node:module");
const { createAutoRecovery } = require("../src/auto-recovery");
const { createDesktopBridge, pipeRequest } = require("../src/codex-desktop-bridge");
const { encryptPortableCredentials } = require("../src/portable-credentials");
const { rendererOwner, ACCOUNT_STATE_KEY } = require("../src/codex-project-state");
const clone = (value) => JSON.parse(JSON.stringify(value));
const NOW = 1800000000000;
function auth(person, date = "2026-09-22T00:00:00Z", revision = "new") {
  const claims = { sub: `fake-${person}`, email: `${person}@example.test`, "https://api.openai.com/auth": { chatgpt_account_id: "shared-workspace", chatgpt_user_id: `person-${person}` } };
  return JSON.stringify({ auth_mode: "chatgpt", last_refresh: date, tokens: {
    access_token: `FAKE-access-${person}-${revision}`, refresh_token: `FAKE-refresh-${person}-${revision}`,
    id_token: `e30.${Buffer.from(JSON.stringify(claims)).toString("base64url")}.FAKE`,
  } });
}

async function storage() {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "codexauth-safety-"));
  try {
    const home = path.join(root, "home"); await fs.mkdir(home);
    const filename = path.resolve(__dirname, "../src/main.js"), realRequire = createRequire(filename);
    const selectedFile = path.join(root, "transfer.codexauth");
    const prompts = []; let confirm = 1;
    let allowEncodingProbe = false;
    let onlineRequests = 0;
    const onlineModule = realRequire("./quota/online-accounts");
    const sandbox = vm.createContext({ require: (name) => name === "electron" ? {
      app: { requestSingleInstanceLock: () => false, quit() {}, on() {}, getPath: () => root },
      BrowserWindow: { fromWebContents: () => ({}) },
      dialog: { showOpenDialog: async () => ({ canceled: false, filePaths: [selectedFile] }) },
    } : name === "node:child_process" ? { spawn(...args) {
      if (!allowEncodingProbe) throw new Error("No real process execution in this test");
      return require("node:child_process").spawn(...args);
    } }
      : name === "./quota/online-accounts" ? { ...onlineModule, createOnlineAccounts: (deps) => onlineModule.createOnlineAccounts({ ...deps,
        now: () => NOW,
        request: async (url) => {
          onlineRequests++;
          return url === onlineModule.TOKEN_URL ? { status: 200, data: { access_token: "FAKE-renewed-access", refresh_token: "FAKE-renewed-refresh" } }
            : { status: 200, data: { account_id: "shared-workspace", plan_type: "plus", rate_limit: { allowed: true,
              primary_window: { used_percent: 20, limit_window_seconds: 18000, reset_at: NOW / 1000 + 7200 } } } };
        } }) } : realRequire(name),
      __dirname: path.dirname(filename), process: { ...process, env: { ...process.env, CODEX_HOME: home } },
      Buffer, console, setTimeout, clearTimeout, setInterval, clearInterval });
    require("./main-fixture").loadMain(sandbox);
    sandbox.showAppMessageBox = async (_win, options) => { prompts.push(options); return { response: confirm }; };
    sandbox.protectText = async (text) => `VAULT:${Buffer.from(text).toString("base64")}`;
    sandbox.unprotectText = async (text) => Buffer.from(text.trim().slice(6), "base64").toString();
    sandbox.currentState = async () => ({ accounts: (await sandbox.readIndex()).accounts });
    sandbox.scheduleReauthCheck = () => {};
    // Capture platform scripts without executing them. Windows parser validation
    // below is syntax-only; it never invokes a process-management statement.
    if (process.platform === "win32") {
      allowEncodingProbe = true;
      assert.equal(await sandbox.runPowerShell("[Console]::Write('中文路径：用户')"), "中文路径：用户");
      await assert.rejects(sandbox.runPowerShell("[Console]::Error.Write('进程冲突：请重试'); exit 1"), /进程冲突：请重试/);
      allowEncodingProbe = false;
      const scripts = [];
      sandbox.runPowerShell = async (script) => { scripts.push(script); return "[]"; };
      await sandbox.restartCodexApp();
      assert.equal(scripts.length, 4);
      assert.doesNotMatch(scripts[0], /Stop-Process/, "check conflicts before closing the desktop");
      assert.match(scripts[1], /Stop-Process/);
      assert.match(scripts[1], /WaitForExit/);
      assert.match(scripts[2], /conflicts/);
      assert.match(scripts[3], /Start-Process/);
      const scriptPath = path.join(root, "process-scripts.json");
      await fs.writeFile(scriptPath, JSON.stringify(scripts));
      const { execFileSync } = require("node:child_process");
      execFileSync("powershell.exe", ["-NoProfile", "-Command", "$ErrorActionPreference='Stop'; foreach ($script in (Get-Content -Raw -Encoding UTF8 -LiteralPath $env:CODEXAUTH_TEST_SCRIPTS | ConvertFrom-Json)) { $tokens=$null; $errors=$null; $null=[System.Management.Automation.Language.Parser]::ParseInput($script,[ref]$tokens,[ref]$errors); if ($errors.Count) { throw ($errors | ForEach-Object { $_.ErrorId + ':' + $_.Extent.StartLineNumber }) } }"],
        { windowsHide: true, env: { ...process.env, CODEXAUTH_TEST_SCRIPTS: scriptPath }, stdio: "pipe" });

      const conflict = [{ id: 36644, name: "codex.exe", path: "C:\\Users\\fixture\\.codex\\packages\\app-server-daemon\\bin\\codex.exe", startedAt: "638950000000000000" }];
      let mutations = 0, notices = 0;
      sandbox.runPowerShell = async script => {
        if (/Stop-Process|\$live.Kill\(/.test(script)) mutations++;
        return JSON.stringify(conflict);
      };
      await assert.rejects(sandbox.stopCodexApp(), error => error.code === "CODEX_PROCESS_CONFLICT" && /36644/.test(error.message));
      assert.equal(mutations, 0, "automatic recovery never terminates independent clients or closes the desktop on a known conflict");
      assert.equal(await sandbox.stopCodexApp({ confirmConflicts: async () => { notices++; return false; } }), false);
      assert.equal(mutations, 0); assert.equal(notices, 1);
      let reads = 0;
      sandbox.runPowerShell = async script => {
        if (/Stop-Process|\$live.Kill\(/.test(script)) mutations++;
        reads++;
        return reads === 1 ? JSON.stringify(conflict) : "[]";
      };
      await sandbox.stopCodexApp({ confirmConflicts: async () => true });
      assert.equal(mutations, 2, "explicit confirmation permits the selected conflicts to stop before desktop restart");
      mutations = 0; reads = 0;
      sandbox.runPowerShell = async script => {
        reads++;
        // The final script reports a new conflict without executing its stop branch.
        return reads === 1 ? "[]" : JSON.stringify(conflict);
      };
      await assert.rejects(sandbox.stopCodexApp(), error => error.code === "CODEX_PROCESS_CONFLICT");
      assert.equal(reads, 2, "a newly arriving conflict aborts before the post-exit check");
      sandbox.runPowerShell = async () => "invalid output";
      await assert.rejects(sandbox.stopCodexApp(), error => error.code === "CODEX_PROCESS_CHECK");

      const realSwitch = sandbox.switchAccount;
      sandbox.broadcastStateChanged = () => {};
      sandbox.switchAccount = async (_id, options) => {
        assert.equal(await options.confirmConflicts(conflict), false);
        return { canceled: true };
      };
      confirm = 0;
      const canceledSwitch = await sandbox.switchAccountFromUi({ sender: {} }, "target", { restartCodex: true, confirmConflicts: true });
      assert.equal(canceledSwitch.canceled, true);
      assert.equal(prompts.at(-1).defaultId, 0); assert.equal(prompts.at(-1).cancelId, 0);
      assert.match(prompts.at(-1).detail, /36644/);
      sandbox.switchAccount = async () => { throw sandbox.codexProcessConflict(conflict); };
      assert.equal((await sandbox.switchAccountFromUi({ sender: {} }, "target", {})).canceled, true);
      assert.doesNotMatch(prompts.at(-1).message, /Error invoking remote method|CategoryInfo|\uFFFD/);
      sandbox.switchAccount = realSwitch;
      sandbox.runPowerShell = async () => "[]";
      confirm = 1;
    }
    await sandbox.ensureStoreDirs();
    const authFile = path.join(home, "auth.json"), installationFile = path.join(home, "installation_id");
    const aOld = auth("a", "2026-09-01T00:00:00Z", "old"), aNew = auth("a"), bNew = auth("b");
    const records = {};
    for (const [id, content] of [["a", aOld], ["b", bNew]]) {
      records[id] = sandbox.createAccountRecord({ ...sandbox.validateAuthJson(content), content }, id, new Date(NOW).toISOString());
      await sandbox.saveAccountAuth(records[id].id, content);
    }
    assert.ok(sandbox.normalizeInstallationId(records.a.installationId), "new account gets valid installationId");
    assert.ok(sandbox.normalizeInstallationId(records.b.installationId), "second account gets valid installationId");
    assert.notEqual(records.a.installationId, records.b.installationId, "accounts get distinct installationIds");
    assert.equal(sandbox.shouldSyncAuthFile("installation_id"), false);
    assert.equal(sandbox.shouldSyncAuthFile(".installation_id.tmp-123"), false);
    // Simulate upgrading legacy accounts without installationId: active account adopts disk ID, backup gets a unique one.
    const legacyDiskId = "11111111-2222-4333-8444-555555555555";
    delete records.a.installationId;
    delete records.b.installationId;
    await sandbox.writeIndex({ accounts: Object.values(records), activeAccountId: records.a.id, settings: {} });
    await fs.writeFile(authFile, aOld);
    await fs.writeFile(installationFile, legacyDiskId);
    await sandbox.hydrateStoredAccountMetadata();
    const hydrated = await sandbox.readIndex();
    const hydratedA = hydrated.accounts.find((item) => item.id === records.a.id);
    const hydratedB = hydrated.accounts.find((item) => item.id === records.b.id);
    assert.equal(hydratedA.installationId, legacyDiskId, "active legacy account adopts current installation_id");
    assert.ok(sandbox.normalizeInstallationId(hydratedB.installationId), "backup legacy account receives valid installationId");
    assert.notEqual(hydratedB.installationId, legacyDiskId, "backup installationId must differ from active disk ID");
    records.a.installationId = hydratedA.installationId;
    records.b.installationId = hydratedB.installationId;
    let running = true, starts = 0;
    sandbox.stopCodexApp = async () => {
      assert.equal(await fs.readFile(authFile, "utf8"), aOld, "destination must not be written while old desktop is alive");
      await fs.writeFile(authFile, aNew); // Last refresh immediately before process exit.
      running = false;
    };
    sandbox.assertCodexStopped = async () => { if (running) throw new Error("client still running"); };
    sandbox.startCodexApp = async () => {
      starts++; assert.equal(await fs.readFile(authFile, "utf8"), bNew);
      assert.equal(await fs.readFile(installationFile, "utf8"), records.b.installationId, "switch updates installation_id before restart");
      assert.equal(await sandbox.loadAccountAuth(records.a.id), aNew, "save final old credential after exit");
    };
    const normalStop = sandbox.stopCodexApp;
    sandbox.stopCodexApp = async () => false;
    assert.equal((await sandbox.switchAccount(records.b.id, { restartCodex: true })).canceled, true);
    assert.equal(await fs.readFile(authFile, "utf8"), aOld, "canceling the conflict dialog preserves credentials");
    assert.equal(await fs.readFile(installationFile, "utf8"), legacyDiskId, "canceling preserves installation_id");
    assert.equal(starts, 0, "canceling does not restart the desktop");
    sandbox.stopCodexApp = normalStop;
    const projectStatePath = path.join(home, ".codex-global-state.json");
    const projectState = { "local-projects": { p1: { id: "p1", name: "fixture", rootPaths: [home] } },
      "electron-persisted-atom-state": {}, [ACCOUNT_STATE_KEY]: { owner: rendererOwner(records.a.identity), inactive: {} } };
    await fs.writeFile(projectStatePath, JSON.stringify(projectState));
    running = false;
    const save = sandbox.saveAccountAuth;
    sandbox.saveAccountAuth = async () => { throw new Error("vault full"); };
    await assert.rejects(sandbox.switchAccount(records.b.id), /vault full/);
    assert.equal(await fs.readFile(authFile, "utf8"), aOld);
    sandbox.saveAccountAuth = save;
    const originalWrite = sandbox.writeIndex;
    sandbox.writeIndex = async () => { throw new Error("index write failed"); };
    await fs.writeFile(projectStatePath + ".bak", "original");
    await assert.rejects(sandbox.switchAccount(records.b.id), /index write failed/);
    assert.equal(await fs.readFile(projectStatePath, "utf8"), JSON.stringify(projectState));
    assert.equal(await fs.readFile(projectStatePath + ".bak", "utf8"), "original");
    await fs.rm(authFile);
    await fs.rm(installationFile);
    await assert.rejects(sandbox.switchAccount(records.b.id), /index write failed/);
    await assert.rejects(fs.stat(authFile), { code: "ENOENT" });
    await assert.rejects(fs.stat(installationFile), { code: "ENOENT" });
    await fs.writeFile(authFile, aOld);
    await fs.writeFile(installationFile, legacyDiskId);
    sandbox.writeIndex = originalWrite;
    running = true;
    await sandbox.switchAccount(records.b.id, { restartCodex: true });
    assert.equal(starts, 1); assert.equal((await sandbox.readIndex()).activeAccountId, records.b.id);
    assert.equal(await fs.readFile(authFile, "utf8"), bNew);
    assert.equal(await fs.readFile(installationFile, "utf8"), records.b.installationId, "target installation_id written atomically");
    const preparedState = JSON.parse(await fs.readFile(projectStatePath, "utf8"));
    assert.equal(preparedState[ACCOUNT_STATE_KEY].inactive[rendererOwner(records.b.identity)].globals["local-projects"].p1.name, "fixture");
    const projectBackups = (await fs.readdir(sandbox.backupsDir())).filter(name => name.startsWith("codex-project-state-"));
    assert.equal(projectBackups.length, 2);
    assert.ok((await fs.readFile(path.join(sandbox.backupsDir(), projectBackups[0]), "utf8")).startsWith("VAULT:"), "project snapshots use encrypted storage");
    await fs.rm(projectStatePath);
    // Rollback restores both auth.json and installation_id if index persistence fails after file swap.
    const realWriteIndex = sandbox.writeIndex;
    sandbox.writeIndex = async () => { throw new Error("index write failed"); };
    await assert.rejects(sandbox.switchAccount(records.a.id, { restartCodex: false }), /index write failed/);
    assert.equal(await fs.readFile(authFile, "utf8"), bNew, "failed switch rolls back auth.json");
    assert.equal(await fs.readFile(installationFile, "utf8"), records.b.installationId, "failed switch rolls back installation_id");
    sandbox.writeIndex = realWriteIndex;
    // Round-trip back to A restores A's original installation_id, then switch back to B for downstream tests.
    await sandbox.switchAccount(records.a.id, { restartCodex: false });
    assert.equal(await fs.readFile(installationFile, "utf8"), legacyDiskId, "switching back restores A's original installation_id");
    await sandbox.switchAccount(records.b.id, { restartCodex: false });
    assert.equal(await fs.readFile(installationFile, "utf8"), records.b.installationId);
    running = true;
    await assert.rejects(sandbox.switchAccount(records.a.id, { restartCodex: false }), /still running/);
    assert.equal(await fs.readFile(authFile, "utf8"), bNew, "no-restart mode cannot write under a running client");
    sandbox.stopCodexApp = async () => { throw new Error("stop failed"); };
    await assert.rejects(sandbox.switchAccount(records.a.id, { restartCodex: true }), /stop failed/);
    assert.equal(await fs.readFile(authFile, "utf8"), bNew);
    // Detect a second client appearing during the backup, before auth replacement.
    running = false;
    const backup = sandbox.backupCurrentAuth;
    sandbox.backupCurrentAuth = async (...args) => { await backup(...args); running = true; };
    await assert.rejects(sandbox.switchAccount(records.a.id, { restartCodex: false }), /still running/);
    assert.equal(await fs.readFile(authFile, "utf8"), bNew);
    sandbox.backupCurrentAuth = backup; running = false;
    sandbox.backupCurrentAuth = async () => { throw new Error("backup failed"); };
    await assert.rejects(sandbox.switchAccount(records.a.id, { restartCodex: false }), /backup failed/);
    assert.equal(await fs.readFile(authFile, "utf8"), bNew);
    sandbox.backupCurrentAuth = backup;
    // Unsafe project metadata prevents credential replacement as well.
    await fs.writeFile(projectStatePath, "broken project state");
    await assert.rejects(sandbox.switchAccount(records.a.id, { restartCodex: false }), /项目状态/);
    assert.equal(await fs.readFile(authFile, "utf8"), bNew);
    await fs.rm(projectStatePath);
    // A corrupt or mismatched saved account must not even close the desktop.
    await sandbox.saveAccountAuth(records.a.id, bNew);
    await assert.rejects(sandbox.switchAccount(records.a.id, { restartCodex: true }), /凭证与账号不一致/);
    await sandbox.saveAccountAuth(records.a.id, aNew);

    // Old, missing-date and equal-date/conflicting-token imports keep reauth status.
    await fs.writeFile(authFile, aNew);
    const password = "fixture-password-123";
    for (const date of ["2026-09-01T00:00:00Z", null, "2026-09-22T00:00:00Z"]) {
      await sandbox.saveAccountAuth(records.b.id, bNew);
      const index = await sandbox.readIndex(), record = index.accounts.find((item) => item.id === records.b.id);
      record.needsReauth = true; record.reauthReason = "existing login error";
      await sandbox.writeIndex(index);
      const old = auth("b", date, "old");
      await fs.writeFile(selectedFile, await encryptPortableCredentials({ auth: old, displayName: "b" }, password));
      const selection = await sandbox.selectPortableCredentials();
      confirm = 0;
      assert.equal((await sandbox.importPortableCredentials(password, selection.selectionId)).canceled, true);
      assert.equal(await sandbox.loadAccountAuth(record.id), bNew, "cancel retains newer credential");
      confirm = 1;
      await sandbox.importPortableCredentials(password, selection.selectionId);
      assert.match(prompts.at(-1).detail, /较旧或无法确认/);
      assert.equal((await sandbox.readIndex()).accounts.find((item) => item.id === record.id).needsReauth, true);
      await sandbox.hydrateStoredAccountMetadata();
      assert.equal((await sandbox.readIndex()).accounts.find((item) => item.id === record.id).needsReauth, true, "restart metadata read cannot clear marker");
      await fs.writeFile(authFile, old);
      await sandbox.syncCurrentAuthToStoredAccount();
      assert.equal((await sandbox.readIndex()).accounts.find((item) => item.id === record.id).needsReauth, true, "unchanged active file is not proof of login");
      await fs.writeFile(authFile, aNew);
    }
    // Newer files also cannot silently clear a known invalid-login marker.
    await fs.writeFile(selectedFile, await encryptPortableCredentials({ auth: auth("b", "2026-09-23T00:00:00Z", "latest"), displayName: "b" }, password));
    const selection = await sandbox.selectPortableCredentials();
    await sandbox.importPortableCredentials(password, selection.selectionId);
    assert.equal((await sandbox.readIndex()).accounts.find((item) => item.id === records.b.id).needsReauth, true);
    await fs.writeFile(authFile, auth("b", "2026-09-24T00:00:00Z", "official-new-login"));
    await sandbox.syncCurrentAuthToStoredAccount();
    assert.equal((await sandbox.readIndex()).accounts.find((item) => item.id === records.b.id).needsReauth, undefined, "a refreshed live token can clear marker");

    // Backup re-login uses isolated browser login without stopping Codex or touching auth.json.
    let stops = 0, isolatedStarts = [];
    sandbox.stopCodexApp = async () => { stops++; assert.ok(await fs.stat(authFile)); running = false; };
    sandbox.startCodexApp = async () => { await assert.rejects(fs.stat(authFile), { code: "ENOENT" }); };
    const origGetAccountLogin = sandbox.getAccountLogin;
    let fakeLoginBusy = false;
    sandbox.getAccountLogin = () => ({
      isBusy: () => fakeLoginBusy,
      getState: () => ({ state: fakeLoginBusy ? "starting" : "idle" }),
      start: (label, options) => { fakeLoginBusy = true; isolatedStarts.push({ label, options }); return { state: "starting" }; },
    });
    const activeBeforeBackupReauth = await fs.readFile(authFile, "utf8");
    await sandbox.startAccountReauth(records.a.id);
    assert.equal(stops, 0, "backup reauth must not stop active Codex");
    assert.equal(isolatedStarts.length, 1);
    assert.equal(isolatedStarts[0].options.reauthAccountId, records.a.id);
    assert.equal(await fs.readFile(authFile, "utf8"), activeBeforeBackupReauth, "backup reauth leaves active auth.json intact");
    await assert.rejects(sandbox.startAccountReauth(records.a.id), /已有正在进行的官方登录/);
    fakeLoginBusy = false;
    sandbox.getAccountLogin = origGetAccountLogin;

    // Active re-login and active-account deletion share the stop-before-auth-write rule.
    await sandbox.startAccountReauth(records.b.id);
    assert.equal(stops, 1);
    await fs.writeFile(authFile, bNew);
    await sandbox.deleteAccount(records.b.id);
    assert.equal(stops, 2);
    assert.equal((await sandbox.readIndex()).accounts.some((item) => item.id === records.b.id), false);

    // Recovery must share the real account-operation queue with manual mutations.
    let release; const gate = new Promise((resolve) => { release = resolve; });
    const order = [];
    const first = sandbox.runAccountOperation(async () => { order.push("check"); await gate; order.push("send"); });
    const second = sandbox.runAccountOperation(async () => { order.push("switch"); });
    await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(order, ["check"]); release(); await Promise.all([first, second]);
    assert.deepEqual(order, ["check", "send", "switch"]);

    // Exercise the real encrypted-storage adapter and account queue, without a
    // real service, app restart, or access to the user's account directory.
    await sandbox.saveAccountAuth(records.a.id, aNew);
    await sandbox.saveAccountAuth(records.b.id, bNew);
    await sandbox.writeIndex({ accounts: Object.values(records), activeAccountId: records.b.id, settings: {} });
    await fs.writeFile(authFile, bNew);
    sandbox.broadcastStateChanged = () => {};
    const online = sandbox.getOnlineAccounts();
    assert.equal((await online.check(records.a.id)).available, true);
    assert.equal(onlineRequests, 2, "renewal is persisted before querying standby quota");
    assert.equal(await fs.readFile(authFile, "utf8"), bNew, "standby renewal leaves the live auth file untouched");
    const saved = (await sandbox.readIndex()).accounts.find((item) => item.id === records.a.id);
    assert.equal(saved.quotaSnapshot.source, "online-account");
    assert.equal(saved.quotaSnapshot.authFingerprint, saved.authFingerprint);
    assert.equal(saved.quotaSnapshot.identityKey, sandbox.identityKey(saved.identity));
    assert.equal(JSON.parse(await sandbox.loadAccountAuth(saved.id)).tokens.refresh_token, "FAKE-renewed-refresh");
    assert.equal((await fs.readFile(sandbox.accountBlobPath(saved.id), "utf8")).includes("FAKE-renewed"), false);
    assert.equal(sandbox.normalizePublicAccount(saved, records.b.id, null).quotaSnapshot.authFingerprint, undefined);
    await sandbox.cleanupMismatchedQuotaSnapshots();
    assert.ok((await sandbox.readIndex()).accounts.find((item) => item.id === saved.id).quotaSnapshot,
      "restart cleanup preserves a correctly scoped online snapshot");
    await online.check(records.b.id);
    assert.equal(onlineRequests, 2, "active-account credentials are owned by Codex");
    // A failed encrypted write blocks queued account changes until the rotated
    // token can be saved. No operation can overwrite it with an older snapshot.
    const persist = sandbox.saveAccountAuth;
    await sandbox.saveAccountAuth(saved.id, aNew);
    sandbox.saveAccountAuth = async () => { throw new Error("disk full"); };
    assert.equal((await online.check(saved.id, { force: true })).available, null);
    let mutated = false;
    await assert.rejects(sandbox.runAccountOperation(async () => { mutated = true; }), /disk full/);
    assert.equal(mutated, false);
    sandbox.saveAccountAuth = persist;
    await sandbox.runAccountOperation(async () => { mutated = true; });
    assert.equal(mutated, true);
    assert.equal(JSON.parse(await sandbox.loadAccountAuth(saved.id)).tokens.refresh_token, "FAKE-renewed-refresh");
    await online.shutdown();
  } finally {
    assert.equal(path.dirname(path.resolve(root)), path.resolve(os.tmpdir()));
    assert.ok(path.basename(root).startsWith("codexauth-safety-"));
    await fs.rm(root, { recursive: true, force: true });
  }
}

async function recovery(stage) {
  let active = "a", stored = null, sends = 0, resumes = 0, locked = false, controller;
  const accounts = ["a", "b", "c"].map((id) => ({ id, identity: { userId: "shared-workspace", subject: `person-${id}` }, quotaSnapshot: {
    schemaVersion: 2, source: "local", checkedAt: new Date(NOW).toISOString(),
    session: { usedPercent: id === "a" ? 100 : 20, resetsAt: NOW / 1000 + 7200 }, weekly: { usedPercent: 20, resetsAt: NOW / 1000 + 86400 },
  } }));
  const result = { thread: { id: "task", kind: "codex", hostId: "local", status: { type: "systemError" } },
    turns: [{ id: "failure", status: "failed", completedAt: NOW / 1000, error: { codexErrorInfo: "usageLimitExceeded" } }] };
  if (stage === "goal") result.goal = { threadId: "task", goalId: "g", objectiveHash: "g", status: "usageLimited", tokenBudget: 10000, tokensUsed: 20, timeUsedSeconds: 10, createdAt: NOW - 60000, updatedAt: NOW };
  const bridge = {
    reset() {}, listThreads: async () => ({ threads: [{ ...result.thread, updatedAt: NOW / 1000 }] }),
    readThread: async () => clone(result), listGoals: async () => result.goal ? [result.goal] : [],
    readUsage: async () => {
      assert.equal(locked, true);
      // Source-account inspection precedes switching; inject races only during
      // the target-account check immediately before continuation.
      if (active === "a") return { accountId: "shared-workspace", ordinaryUsageAllowed: false };
      if (stage === "usage") active = "c"; // Same workspace, different person.
      if (stage === "manual") controller.invalidate();
      return { accountId: "shared-workspace", ordinaryUsageAllowed: true };
    },
    resumeGoal: async (_id, _goal, allowed) => {
      assert.equal(locked, true); active = "c";
      assert.equal(await allowed(), false); resumes++;
    },
    continueThread: async (_id, _prompt, beforeSend) => {
      assert.equal(locked, true);
      if (stage === "dispatch") active = "c";
      await beforeSend(); sends++;
    },
  };
  const deps = { now: () => NOW, bridge, getAnchor: async () => "task", getAccounts: async () => ({ accounts, activeAccountId: active }),
    checkCandidate: async () => ({ available: true }),
    loadJournal: async () => stored, saveJournal: async (value) => { stored = clone(value); },
    beforeSwitch: async () => "elapsed", switchAccount: async (id) => { active = id; },
    runAccountOperation: async (task) => { assert.equal(locked, false); locked = true; try { return await task(); } finally { locked = false; } },
  };
  controller = createAutoRecovery(deps); controller.configure(true, NOW - 1000);
  await controller.tick(); assert.equal(active, "b");
  await controller.tick();
  assert.equal(sends, stage === "normal" ? 1 : 0, stage);
  if (stage === "goal") assert.equal(resumes, 1);
  if (stage !== "normal") {
    assert.equal(stored.pending, null, "changed account retires the batch");
    active = "b"; await controller.tick(); assert.equal(sends, 0, "returning to B never replays cancelled work");
  }
}

async function dispatchGuard() {
  let allowed = true, requests = 0;
  const bridge = createDesktopBridge({ platform: "win32", env: {}, listPipes: async () => ["codex-browser-use-00000000-0000-0000-0000-000000000001"],
    request: async (_pipe, method) => {
      if (method === "tools/list") {
        allowed = false;
        return { tools: ["read_thread", "list_threads", "get_usage_limits", "send_message_to_thread"].map((name) => ({ name, namespace: "codex_app" })) };
      }
      requests++; throw new Error("should not dispatch");
    } });
  await assert.rejects(bridge.continueThread("task", "continue", async () => { if (!allowed) throw new Error("account changed"); }), /account changed/);
  assert.equal(requests, 0, "recheck after endpoint discovery");
  const net = require("node:net");
  const endpoint = process.platform === "win32" ? `\\\\.\\pipe\\codexauth-safety-${process.pid}` : path.join(os.tmpdir(), `codexauth-safety-${process.pid}.sock`);
  let bytes = 0;
  const server = net.createServer((socket) => { socket.on("data", (data) => { bytes += data.length; }); socket.on("error", () => {}); });
  await new Promise((resolve) => server.listen(endpoint, resolve));
  try {
    await assert.rejects(pipeRequest(endpoint, "tools/call", {}, 1000, async () => { throw new Error("changed at connect"); }));
    assert.equal(bytes, 0, "socket sends no bytes when identity check fails at connection time");
  } finally { await new Promise((resolve) => server.close(resolve)); }
}

(async () => {
  await storage();
  for (const stage of ["normal", "usage", "goal", "manual", "dispatch"]) await recovery(stage);
  await dispatchGuard();
  console.log("Account safety passed: stop-before-write, final snapshot, running-client refusal, guarded continuation, shared-workspace identities, import rollback warnings and persistent reauth markers.");
})().catch((error) => { console.error(error); process.exitCode = 1; });
