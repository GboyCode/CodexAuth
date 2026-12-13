import { api, node, t } from "../shared/ui.mjs";
import { els, showToast } from "./context.mjs";

function formatShortUsage(usage) {
  const buckets = Array.isArray(usage?.buckets) ? usage.buckets : [];
  const g5 = buckets.find(b => b.id === "gemini-5h");
  const gw = buckets.find(b => b.id === "gemini-weekly");
  const parts = [];
  if (g5 && typeof g5.remainingPercent === "number") parts.push(t("5h {0}%", Math.round(g5.remainingPercent)));
  if (gw && typeof gw.remainingPercent === "number") parts.push(t("周 {0}%", Math.round(gw.remainingPercent)));
  return parts.join(" · ");
}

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
      const [auth, spaces] = await Promise.all([
        api.gravityAuthState ? api.gravityAuthState(false).catch(() => null) : Promise.resolve(null),
        api.gravityList(true),
      ]);
      if (revision !== request) return;
      const rows = [];

      if (auth?.accounts?.length) {
        for (const account of auth.accounts) {
          const row = node("div", "account-row");
          row.dataset.gravityAuthId = account.id;
          const label = node("div", "account-label");
          const name = node("strong");
          name.textContent = account.displayName || account.email || "Antigravity";
          const sub = node("small");
          const usageText = formatShortUsage(account.usage);
          sub.textContent = usageText || account.email || "Antigravity";
          label.append(name, sub);
          const btn = node("button", account.isActive ? "" : "primary");
          btn.textContent = account.isActive ? t("当前") : t("切换");
          btn.disabled = Boolean(account.isActive);
          btn.onclick = async () => {
            btn.disabled = true;
            btn.textContent = t("切换中");
            try {
              await api.gravityAuthSwitch(account.id, true);
              showToast(t("已切换 Antigravity 账号并重启客户端"));
              await refresh();
            } catch (err) {
              showToast(err.message);
              btn.disabled = false;
              btn.textContent = t("切换");
            }
          };
          row.append(label, btn);
          rows.push(row);
        }
      }

      const spaceItems = (spaces?.accounts || []).filter(a => !a.archived && (!auth?.accounts?.length || a.id !== "primary"));
      for (const account of spaceItems) {
        const row = node("div", "account-row");
        row.dataset.gravityId = account.id;
        const label = node("div", "account-label");
        const name = node("strong");
        name.textContent = account.name;
        const email = node("small");
        email.textContent = account.email || t("独立窗口");
        label.append(name, email);
        const open = node("button", "primary");
        open.textContent = t("打开");
        open.disabled = !spaces.installed;
        open.onclick = async () => {
          open.disabled = true;
          try { await api.gravityOpen(account.id); }
          catch (err) { showToast(err.message); }
          finally { open.disabled = false; }
        };
        row.append(label, open);
        rows.push(row);
      }

      list.replaceChildren(...rows);
      if (!spaces.installed && !auth?.accounts?.length) showToast(t("未找到 Antigravity 桌面版。"));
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
