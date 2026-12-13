import { api, createAccountList, node, setText, t } from "../shared/ui.mjs";
import { state } from "./context.mjs";
import { showToast, withAction } from "./feedback.mjs";
import { createGravityHandoff } from "./gravity-handoff.mjs";

const el = suffix => document.getElementById("gravity" + suffix);
let archived = false;
let selected;
let editing;
let revision = 0;
let snapshot;
let handoff;

function card(id) {
  const element = node("article", "account-card");
  element.dataset.gravityId = id;
  const main = node("div", "account-main");
  const line = node("div", "account-name-line");
  const name = node("h3", "account-name");
  const pill = node("span", "active-pill");
  const meta = node("div", "account-meta");
  const email = node("span");
  const actions = node("div", "account-actions");
  const open = node("button", "account-action primary");
  const more = node("button", "account-action account-more");
  more.setAttribute("popovertarget", "gravityMenu");
  more.onclick = () => { selected = id; };
  line.append(name, pill);
  meta.append(email);
  main.append(line, meta);
  actions.append(open, more);
  element.append(main, actions);
  return { element, update(account) {
    setText(name, account.name);
    name.title = account.name;
    setText(pill, t("运行中"));
    pill.hidden = !account.running;
    setText(email, account.email ? t("上次登录 · {0}", account.email) : t("在官方窗口完成登录"));
    email.title = email.textContent;
    more.hidden = account.archived;
    setText(more, t("更多"));
    more.setAttribute("aria-label", t("{0}：更多操作", account.name));
    if (!open.disabled) setText(open, account.archived ? t("恢复") : account.running ? t("切换") : t("打开"));
    open.onclick = async () => {
      if (!account.archived) return launch(id, open);
      await withAction(open, t("保存中"), async () => {
        await api.gravityRestore(id);
        archived = false;
      });
      await refreshGravity();
    };
  }};
}

const updateCards = createAccountList(el("List"), card);
function paint() {
  if (!snapshot) return;
  const [primary, ...accounts] = snapshot.accounts;
  const hasArchive = accounts.some(a => a.archived);
  if (!hasArchive) archived = false;
  const filtered = accounts.filter(a => Boolean(a.archived) === archived);
  setText(el("Primary"), primary.email || t("主账号"));
  el("PrimaryOpen").disabled = !snapshot.installed;
  el("Handoff").disabled = !snapshot.accounts.some(a => !a.archived);
  el("Add").disabled = !snapshot.installed;
  el("ArchiveView").hidden = !hasArchive;
  setText(el("ArchiveView"), archived ? t("返回账号") : t("已归档"));
  setText(el("Title"), archived ? t("已归档") : t("独立账号"));
  setText(el("Count"), String(filtered.length));
  setText(el("Hint"), !snapshot.installed ? t("未找到 Antigravity 桌面版。")
    : archived ? t("归档保留登录文件和聊天记录，恢复后即可再次打开。")
    : filtered.length ? t("每个账号使用独立窗口。切换时，其他窗口会继续运行。")
    : t("添加第二个 Google 账号，保留主账号的登录和对话。"));
  updateCards(filtered);
}

export async function refreshGravity() {
  if (state.activePage !== "gravity" || document.hidden) return;
  const current = ++revision;
  try {
    const next = await api.gravityList();
    if (current !== revision) return;
    snapshot = next;
    paint();
  } catch (err) {
    showToast(err.message);
  }
}

async function launch(id, button) {
  await withAction(button, t("打开中"), async () => {
    await api.gravityOpen(id);
    setTimeout(refreshGravity, 1400);
  });
  paint();
}

function edit(account) {
  editing = account;
  setText(el("DialogTitle"), account ? t("重命名账号") : t("添加 Antigravity 账号"));
  setText(el("Ok"), account ? t("保存") : t("登录新账号"));
  el("Notice").hidden = Boolean(account);
  el("Name").value = account?.name || "";
  el("Dialog").showModal();
  el("Name").select();
}

export function wireGravity() {
  if (api.platform !== "win32") return;
  handoff = createGravityHandoff({
    getSnapshot: () => snapshot,
    onOpened: () => setTimeout(refreshGravity, 1400),
  });
  handoff.wire();
  el("PrimaryOpen").onclick = () => launch("primary", el("PrimaryOpen"));
  el("Handoff").onclick = () => handoff.open("primary");
  el("Add").onclick = () => edit(null);
  el("ArchiveView").onclick = () => { archived = !archived; paint(); };
  el("MenuHandoff").onclick = () => {
    el("Menu").hidePopover();
    handoff.open(selected);
  };
  el("Rename").onclick = () => {
    el("Menu").hidePopover();
    edit(snapshot.accounts.find(a => a.id === selected));
  };
  el("Archive").onclick = () => {
    el("Menu").hidePopover();
    withAction(el("Archive"), t("保存中"), async () => {
      await api.gravityArchive(selected);
      await refreshGravity();
      showToast(t("已归档，登录和对话已保留"));
    });
  };
  el("List").onscroll = () => {
    if (el("Menu").matches(":popover-open")) el("Menu").hidePopover();
  };
  el("Form").onsubmit = event => {
    event.preventDefault();
    const name = el("Name").value.trim();
    if (!name) return el("Name").focus();
    if (el("Ok").disabled) return;
    const account = editing;
    withAction(el("Ok"), t("保存中"), async () => {
      const id = account ? await api.gravityRename(account.id, name) : await api.gravityCreate(null, name);
      el("Dialog").close();
      archived = false;
      await refreshGravity();
      if (!account) {
        await api.gravityOpen(id);
        setTimeout(refreshGravity, 1400);
      }
    });
  };
  window.addEventListener("focus", refreshGravity);
  document.addEventListener("visibilitychange", refreshGravity);
  document.addEventListener("languagechange", refreshGravity);
}
