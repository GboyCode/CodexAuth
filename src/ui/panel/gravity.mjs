import { api, t } from "../shared/ui.mjs";
import { state } from "./context.mjs";
import { showToast, withAction } from "./feedback.mjs";
import { refreshWorkspace, wireWorkspace } from "./gravity-workspace.mjs";
import { createGravityShared } from "./gravity-shared.mjs";

let shared;

export async function refreshGravity(forceCli = false) {
  if (!["gravity", "gravityUsage"].includes(state.activePage) || document.hidden) return;
  if (api.workspaceOnly) return refreshWorkspace();
  if (state.activePage === "gravityUsage") shared?.repaintUsage();
  await shared?.refresh(forceCli);
}

export function wireGravity() {
  if (api.platform !== "win32") return;
  if (api.workspaceOnly) {
    wireWorkspace();
  } else {
    shared = createGravityShared();
    shared.wire();
    const primary = document.getElementById("gravityPrimaryOpen");
    primary.onclick = () => {
      const restart = shared.getSnapshot()?.desktop?.running && api.gravityRestart;
      return withAction(primary, restart ? t("重启中") : t("打开中"), async () => {
        if (restart) {
          await api.gravityRestart();
          showToast(t("已重启 Antigravity"));
        } else {
          await api.gravityOpen("primary");
        }
        setTimeout(() => refreshGravity(), 1400);
      });
    };
  }
  window.addEventListener("focus", () => refreshGravity());
  document.addEventListener("visibilitychange", () => refreshGravity());
  document.addEventListener("languagechange", () => refreshGravity());
}
