import { api, node, t } from "../shared/ui.mjs";
import { els, showToast } from "./context.mjs";

export function wireGravityQuick() {
  if (api.platform !== "win32" || !api.gravityList) return;
  const toggle = document.getElementById("gravityQuick");
  const list = document.getElementById("gravityQuickList");
  const title = toggle.previousElementSibling;
  let active = false;
  let request = 0;
  async function refresh() {
    if (!active || document.hidden) return;
    const revision = ++request;
    try {
      const data = await api.gravityList(true);
      if (revision !== request) return;
      const rows = data.accounts.filter(a => !a.archived).map(account => {
        const row = node("div", "account-row");
        const label = node("div", "account-label");
        const name = node("strong");
        name.textContent = account.name;
        const email = node("small");
        email.textContent = account.email || "Antigravity";
        label.append(name, email);
        const open = node("button", "primary");
        open.textContent = t("打开");
        open.disabled = !data.installed;
        open.onclick = async () => {
          open.disabled = true;
          try { await api.gravityOpen(account.id); }
          catch (err) { showToast(err.message); }
          finally { open.disabled = false; }
        };
        row.append(label, open);
        return row;
      });
      list.replaceChildren(...rows);
      if (!data.installed) showToast(t("未找到 Antigravity 桌面版。"));
    } catch (err) { showToast(err.message); }
  }
  toggle.hidden = false;
  toggle.onclick = () => {
    active = !active;
    toggle.textContent = active ? "Codex" : "Antigravity";
    toggle.setAttribute("aria-pressed", String(active));
    title.dataset.i18n = active ? "Antigravity" : "快速切换";
    title.textContent = active ? "Antigravity" : t("快速切换");
    els.accountList.hidden = active;
    list.hidden = !active;
    refresh();
  };
  api.onStateChanged(payload => { if (payload?.scope === "gravity") refresh(); });
  document.addEventListener("visibilitychange", refresh);
  document.addEventListener("languagechange", refresh);
  els.refreshBtn.addEventListener("click", event => {
    if (active) { event.stopImmediatePropagation(); refresh(); }
  });
}
