import { api, createAccountList, node, setText, t } from "../shared/ui.mjs";
import { formatDate, showToast, withAction } from "./feedback.mjs";

const el = suffix => document.getElementById("gravity" + suffix);
let threads = [];
let installed = false;
let revision = 0;

function openPrimary(button, title) {
  return withAction(button, t("打开中"), async () => {
    if (title) {
      try {
        await navigator.clipboard.writeText(title);
        showToast(t("已复制标题，请在 Antigravity 中搜索原对话。"));
      } catch {
        showToast(t("无法复制标题，请在客户端手动搜索。"));
        return;
      }
    }
    await api.gravityOpen("primary");
  });
}

function threadCard() {
  const element = node("article", "account-card");
  const main = node("div", "account-main");
  const name = node("h3", "account-name");
  const meta = node("div", "account-meta");
  const details = node("span");
  const actions = node("div", "account-actions");
  const open = node("button", "account-action primary");
  open.type = "button";
  meta.append(details);
  main.append(name, meta);
  actions.append(open);
  element.append(main, actions);
  return { element, update(thread) {
    const title = thread.title?.trim();
    name.title = name.textContent = title || t("未命名对话");
    const folders = thread.folders?.join(" · ") || t("无关联项目目录");
    details.title = details.textContent = [folders, thread.updated && formatDate(thread.updated)].filter(Boolean).join(" · ");
    open.disabled = !installed || !title || !thread.idle;
    setText(open, thread.idle ? t("复制标题并打开") : t("暂不可续接"));
    open.onclick = () => openPrimary(open, title);
  }};
}

const render = createAccountList(el("WorkspaceList"), threadCard);
function filter() {
  const query = el("WorkspaceSearch").value.trim().toLowerCase();
  const visible = threads.filter(row => [row.title, ...row.folders].some(v => v.toLowerCase().includes(query)));
  setText(el("WorkspaceCount"), String(visible.length));
  el("WorkspaceEmpty").hidden = visible.length > 0;
  setText(el("WorkspaceEmpty"), query ? t("没有匹配的对话。") : t("未读取到本机对话。"));
  render(visible);
}

export async function refreshWorkspace() {
  const current = ++revision;
  const [app, rows] = await Promise.allSettled([api.gravityList(), api.gravityThreads("primary")]);
  if (current !== revision) return;
  installed = Boolean(app.value?.installed);
  el("PrimaryOpen").disabled = !installed;
  setText(el("CurrentIdentity"), app.value?.accounts[0]?.email || t("请在官方客户端确认账号"));
  setText(el("CurrentMeta"), installed ? t("所有使用此窗口的账号都可能看到本机历史。") : t("未找到 Antigravity 桌面版。"));
  threads = rows.value || [];
  filter();
  if (rows.status === "rejected") setText(el("WorkspaceEmpty"), rows.reason.message);
  if (app.status === "rejected") showToast(app.reason.message);
}

export function wireWorkspace() {
  el("SharedPane").hidden = true;
  el("Workspace").hidden = false;
  const label = el("Page").querySelector(".current-account-identity .label");
  label.dataset.i18n = "上次登录";
  setText(label, t("上次登录"));
  el("PrimaryOpen").disabled = true;
  el("PrimaryOpen").onclick = () => openPrimary(el("PrimaryOpen"));
  el("WorkspaceSearch").oninput = filter;
  el("WorkspaceRefresh").onclick = () => withAction(el("WorkspaceRefresh"), t("读取中"), refreshWorkspace);
}
