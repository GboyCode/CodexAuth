import { patchAccount, renderAccounts } from "./panel/accounts.mjs";
import { wireAccountActions } from "./panel/actions.mjs";
import { els, state } from "./panel/context.mjs";
import { loadDashboard, syncDashboardPoll, wireDashboard } from "./panel/dashboard.mjs";
import { showToast, wireFeedback } from "./panel/feedback.mjs";
import { refreshGravity, wireGravity } from "./panel/gravity.mjs";
import { renderAccountLogin, wireLogin } from "./panel/login.mjs";
import { paintOverview, patchOverview, wireOverview } from "./panel/overview.mjs";
import { renderSettings, wireSettings } from "./panel/settings.mjs";
import { renderStatus, wireStatus } from "./panel/status.mjs";
import { renderLegacyImport, wireTransfer } from "./panel/transfer.mjs";
import { createRefreshQueue, readAccountSnapshot, rememberAccountPatch } from "./shared/refresh.mjs";
import { api, t } from "./shared/ui.mjs";

document.documentElement.classList.toggle("custom-titlebar", api.platform === "win32");
document.documentElement.classList.toggle("mac-platform", api.platform === "darwin");

let revision = 0;

function render(snapshot) {
  revision++;
  const languageChanged = window.CodexI18n.setLanguage(snapshot?.settings?.language);
  renderAccountLogin(snapshot.accountLogin);
  state.snapshot = snapshot;
  document.documentElement.classList.toggle("mac-platform", (snapshot.platform || api.platform) === "darwin");
  renderSettings(snapshot);
  renderStatus(snapshot);
  renderAccounts(snapshot);
  renderLegacyImport(snapshot);
  if (languageChanged) {
    paintOverview();
  }
}

// A response started before an action completed must not undo that action.
const readState = createRefreshQueue(async () => {
  const started = revision;
  const snapshot = await readAccountSnapshot(api.getState);
  if (started !== revision) return;
  render(snapshot);
  if (state.activePage === "usage") await loadDashboard();
});

async function refresh(silent = false) {
  await readState();
  if (!silent) showToast(t("已刷新"));
}

function report(error) {
  showToast(error.message);
}

wireSettings(render);
wireStatus();
wireGravity();
const syncProvider = wireDashboard(refreshGravity);
wireOverview();
wireLogin(render);
wireTransfer(render);
wireAccountActions({ render, refresh });
wireFeedback();

document.querySelectorAll("[data-close-dialog]").forEach((button) => {
  button.addEventListener("click", () => document.getElementById(button.dataset.closeDialog).close());
});
els.widgetBtn.addEventListener("click", () => api.showWidget().catch(report));

api.onStateChanged(payload => {
  if (payload?.scope === "provider" && api.gravityAuthState) {
    syncProvider(payload.provider);
    return;
  }
  if (payload?.scope === "open-settings") {
    if (!els.settingsDialog.open) els.settingsBtn.click();
    return;
  }
  if (payload?.scope === "gravity") return refreshGravity(false, false);
  if (document.hidden) {
    state.dirtyOnVisible = true;
    return;
  }
  if (payload?.scope === "account-quota") {
    rememberAccountPatch(payload);
    patchAccount(payload);
    patchOverview(payload);
    return;
  }
  if (payload?.scope === "quota" && state.activePage === "usage") {
    return loadDashboard().catch(report);
  }
  return refresh(true).catch(report);
});

document.addEventListener("visibilitychange", () => {
  syncDashboardPoll();
  if (document.hidden) return;
  if (state.dirtyOnVisible) {
    state.dirtyOnVisible = false;
    refresh(true).catch(report);
  } else if (state.activePage === "usage") {
    loadDashboard().catch(report);
  }
});

refresh(true).catch(report);
