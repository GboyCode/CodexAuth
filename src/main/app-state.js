const { app } = require("electron");
const fs = require("node:fs/promises");
const { fileCredentialStoreConfig } = require("../codex-config");
const { diagnosticReport } = require("../diagnostics");
const { credentialProtectionLabel, platformDisplayName } = require("../platform-support");
const platform = require("./config");
const storage = require("./files");
const identities = require("./identity");
const locations = require("./paths");
const preferences = require("./preferences");
const presenter = require("./account-views");
const runtime = require("./runtime");
const indexStore = require("./account-store");
const commands = require("./commands");
const vault = require("./vault");

let detectedCodexVersion = null;

async function localDiagnostics(index, current) {
  if (!detectedCodexVersion) {
    detectedCodexVersion = (async () => {
      try {
        if (platform.isWindows) {
          const output = await commands.runPowerShell("$p = Get-AppxPackage -Name 'OpenAI.Codex' -ErrorAction SilentlyContinue | Sort-Object Version -Descending | Select-Object -First 1; if ($p) { $p.Version.ToString() }");
          return String(output).trim().slice(0,80) || null;
        }
      } catch { /* version detection is optional */ }
      return null;
    })();
  }
  const config=await fs.readFile(locations.codexConfigPath(),"utf8").catch(()=>"");
  const matching=index.accounts.find((a)=>a.authFingerprint===current?.fingerprint);
  return {version:app.getVersion(),codexVersion:await detectedCodexVersion,
    fileCredentials:!fileCredentialStoreConfig(config).changed,
    authRecognized:!!current?.exists&&!current?.error, authSynchronized:!!current?.fingerprint && !!matching,
    accountCount:index.accounts.length, recovery:index.recovery??null, mode:"quota-snapshots"};
}

async function currentState() {
  await storage.ensureStoreDirs();
  await indexStore.waitForIndexMutations();
  const index = await indexStore.readIndex();
  let current = null;
  let currentIdentityKey = null;
  try {
    const auth = await vault.readCurrentAuth();
    currentIdentityKey = identities.identityKey(auth.identity);
    current = {
      path: auth.path,
      exists: true,
      email: auth.identity.email,
      userId: auth.identity.userId,
      subject: auth.identity.subject,
      fingerprint: identities.fingerprint(auth.content),
      ...identities.authTokenStatus(auth.parsed),
    };
  } catch (error) {
    current = {
      path: locations.authPath(),
      exists: await storage.pathExists(locations.authPath()),
      error: error.message,
    };
  }

  const schedule = runtime.autoQuotaRefresher?.getStatus();
  const slots = new Map(runtime.autoQuotaRefresher?.getSchedule().map(slot => [slot.accountId, slot.dueAt]));
  const report = diagnosticReport({ version: app.getVersion(), platform: process.platform, accounts: index.accounts,
    settings: index.settings, schedule, recovery: runtime.autoRecovery?.getStatus(), keepAliveAt: runtime.lastKeepAliveAt });
  return {
    version: app.getVersion(),
    diagnostics: { ...await localDiagnostics(index, current), report },
    platform: process.platform,
    platformName: platformDisplayName(),
    credentialProtection: credentialProtectionLabel(),
    codexDir: locations.codexDir(),
    authPath: locations.authPath(),
    storeRoot: locations.storeRoot(),
    settings: preferences.normalizeSettingsForState(index.settings),
    autoRecovery: runtime.autoRecovery?.getStatus() ?? { state: "disabled", message: "未开启自动切换与续任务。" },
    accountLogin: runtime.accountLogin?.getState() ?? { state: "idle", message: "在官方页面登录，完成后自动添加；当前 Codex 登录保持不变。" },
    current,
    accounts: index.accounts.map(account => ({
      ...presenter.normalizePublicAccount(account, index.activeAccountId, currentIdentityKey),
      nextQuotaCheck: slots.get(account.id) ?? null,
    })),
  };
}

module.exports = {
  currentState,
};
