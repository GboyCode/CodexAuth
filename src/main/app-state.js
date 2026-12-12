const { app } = require("electron");
const fs = require("node:fs/promises");
const { fileCredentialStoreConfig } = require("../codex-config");
const { diagnosticReport } = require("../diagnostics");
const { credentialProtectionLabel, platformDisplayName } = require("../platform-support");
const platform = require("./config");
const locations = require("./paths");
const preferences = require("./preferences");
const presenter = require("./account-views");
const runtime = require("./runtime");
const commands = require("./commands");
const source = require("./view-source");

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

async function currentState({ compact = false, currentOnly = false } = {}) {
  const { index, current: identity, currentIdentityKey } = await source.readViewSource();
  const { exists, email, userId, subject, error } = identity;
  const current = { exists, email, userId, subject, error };
  if (currentOnly) {
    const account = source.findCurrentAccount(index, currentIdentityKey);
    return { current, accounts: account ? [presenter.normalizePublicAccount(account, index.activeAccountId, currentIdentityKey)] : [] };
  }
  const settings = preferences.normalizeSettingsForState(index.settings);
  const accounts = index.accounts.map(account => {
    const view = presenter.normalizePublicAccount(account, index.activeAccountId, currentIdentityKey);
    if (!compact) view.nextQuotaCheck = runtime.autoQuotaRefresher?.nextCheck(account.id) ?? null;
    return view;
  });
  if (compact) return { current, accounts, settings };

  const schedule = runtime.autoQuotaRefresher?.getStatus();
  const report = diagnosticReport({ version: app.getVersion(), platform: process.platform, accounts: index.accounts,
    settings: index.settings, schedule, recovery: runtime.autoRecovery?.getStatus(), keepAliveAt: runtime.lastKeepAliveAt });
  return {
    version: app.getVersion(),
    diagnostics: { ...await localDiagnostics(index, identity), report },
    platform: process.platform,
    platformName: platformDisplayName(),
    credentialProtection: credentialProtectionLabel(),
    codexDir: locations.codexDir(),
    authPath: locations.authPath(),
    storeRoot: locations.storeRoot(),
    settings,
    autoRecovery: runtime.autoRecovery?.getStatus() ?? { state: "disabled", message: "未开启自动切换与续任务。" },
    accountLogin: runtime.accountLogin?.getState() ?? { state: "idle", message: "在官方页面登录，完成后自动添加；当前 Codex 登录保持不变。" },
    current,
    accounts,
  };
}

module.exports = {
  currentState,
};
