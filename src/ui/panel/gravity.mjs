import { api, t } from "../shared/ui.mjs";
import { state } from "./context.mjs";
import { showToast, withAction } from "./feedback.mjs";
import { createGravityShared } from "./gravity-shared.mjs";

let shared;

export async function refreshGravity(forceCli = false, checkLogin = true) {
  if (!["gravity", "gravityUsage"].includes(state.activePage) || document.hidden) return;
  if (state.activePage === "gravityUsage") shared?.repaintUsage();
  await shared?.refresh(forceCli, false, checkLogin);
}

export function wireGravity() {
  if (!api.gravityAuthState) return;
  shared = createGravityShared();
  shared.wire();
  const primary = document.getElementById("gravityPrimaryOpen");
  primary.onclick = async () => {
    const restart = shared.getSnapshot()?.desktop?.running && api.gravityRestart;
    await withAction(primary, restart ? t("重启中") : t("打开中"), async () => {
      if (restart) {
        await api.gravityRestart();
        showToast(t("已重启 Antigravity"));
      } else {
        await api.gravityOpen("primary");
      }
      setTimeout(() => refreshGravity(), 1400);
    });
    shared.paint();
  };
  const refreshOnReturn = () => {
    const cli = shared.getSnapshot()?.cli;
    refreshGravity(Boolean(cli && (!cli.installed || !cli.supportsUsage)));
  };
  window.addEventListener("focus", refreshOnReturn);
  document.addEventListener("visibilitychange", refreshOnReturn);
  document.addEventListener("languagechange", () => refreshGravity());
  document.addEventListener("settingschange", () => shared?.paint());
}
