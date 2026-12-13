import { api, node, setText, t } from "../shared/ui.mjs";
import { formatDate, showToast, withAction } from "./feedback.mjs";

const el = suffix => document.getElementById("gravity" + suffix);

function folderBasename(path) {
  const parts = String(path || "").split(/[\\/]+/).filter(Boolean);
  return parts.at(-1) || path;
}

function accountOptionLabel(account) {
  return account.email ? `${account.name} (${account.email})` : account.name;
}

function formatHandoffText(preview) {
  const title = preview.thread?.title?.trim() || t("未命名对话");
  const folders = Array.isArray(preview.thread?.folders) ? preview.thread.folders.filter(Boolean) : [];
  const lines = [
    t("[交接上下文 · 请继续当前项目任务]"),
    t("原对话标题：{0}", title),
  ];
  if (folders.length) lines.push(t("项目目录：{0}", folders.join(", ")));
  lines.push("", t("最近对话记录："));
  for (const message of preview.messages || []) {
    const speaker = message.role === "user" ? t("[用户]") : t("[助手]");
    lines.push(`${speaker}\n${message.text}`);
  }
  lines.push("", t("请结合以上历史上下文和项目目录中的最新代码，继续接下来的工作："));
  return lines.join("\n");
}

async function copyText(field) {
  const value = field.value;
  if (!value.trim()) return false;
  try {
    await navigator.clipboard.writeText(value);
    return true;
  } catch {
    field.focus();
    field.select();
    return false;
  }
}

export function createGravityHandoff({ getSnapshot, onOpened }) {
  let threads = [];
  let threadRevision = 0;
  let previewRevision = 0;
  let selectedThreadId = null;
  let currentPreview = null;

  function activeAccounts() {
    const accounts = getSnapshot()?.accounts || [];
    return accounts.filter(account => !account.archived);
  }

  function fillSelect(select, accounts, preferredId) {
    const current = preferredId ?? select.value;
    select.replaceChildren(...accounts.map(account => {
      const option = document.createElement("option");
      option.value = account.id;
      option.textContent = accountOptionLabel(account);
      return option;
    }));
    if (accounts.some(account => account.id === current)) select.value = current;
    else if (accounts.length) select.value = accounts[0].id;
  }

  function syncTargets(sourceId) {
    const accounts = activeAccounts();
    const fallback = accounts.find(account => account.id !== sourceId)?.id || accounts[0]?.id;
    const currentTarget = el("HandoffTarget").value;
    const preferred = currentTarget && currentTarget !== sourceId && accounts.some(a => a.id === currentTarget)
      ? currentTarget : fallback;
    fillSelect(el("HandoffTarget"), accounts, preferred);
    updateActionButtons();
  }

  function updateActionButtons() {
    const hasText = Boolean(el("HandoffText").value.trim());
    const installed = Boolean(getSnapshot()?.installed);
    const hasTarget = Boolean(el("HandoffTarget").value);
    el("CopyHandoff").disabled = !hasText;
    el("CopyAndOpen").disabled = !hasText || !installed || !hasTarget;
  }

  function resetPreview(message) {
    previewRevision++;
    selectedThreadId = null;
    currentPreview = null;
    el("PreviewEmpty").hidden = false;
    setText(el("PreviewEmpty"), message || t("选择一条已空闲的对话，预览可带入新账号的纯文本上下文。"));
    el("PreviewPanel").hidden = true;
    el("PreviewNotices").hidden = true;
    el("PreviewNotices").replaceChildren();
    el("HandoffText").value = "";
    updateActionButtons();
  }

  function clearNotice() {
    const notice = el("HandoffDialog").querySelector(".dialog-notice");
    if (notice) notice.hidden = true;
  }

  function paintPreview(preview) {
    clearNotice();
    currentPreview = preview;
    const title = preview.thread?.title?.trim() || t("未命名对话");
    const folders = Array.isArray(preview.thread?.folders) ? preview.thread.folders.filter(Boolean) : [];
    const folderSummary = folders.length ? folders.map(folderBasename).join(" · ") : t("无关联项目目录");
    const count = Array.isArray(preview.messages) ? preview.messages.length : 0;
    setText(el("PreviewTitle"), title);
    el("PreviewTitle").title = title;
    setText(el("PreviewMeta"), t("{0} · {1} 条消息", folderSummary, count));
    el("PreviewMeta").title = folders.join("\n") || folderSummary;
    const notices = [];
    if (preview.masked) notices.push(t("已自动隐藏疑似敏感信息。"));
    if (preview.truncated) notices.push(t("较早消息或超长片段已省略，仅保留最近上下文。"));
    el("PreviewNotices").hidden = notices.length === 0;
    el("PreviewNotices").replaceChildren(...notices.map(message => {
      const badge = node("span", "handoff-notice-pill");
      setText(badge, message);
      return badge;
    }));
    el("HandoffText").value = formatHandoffText(preview);
    el("PreviewEmpty").hidden = true;
    el("PreviewPanel").hidden = false;
    updateActionButtons();
  }

  async function selectThread(thread) {
    if (!thread.idle) {
      resetPreview(t("请先等待原对话停止运行。"));
      showToast(t("请先等待原对话停止运行。"));
      return;
    }
    selectedThreadId = thread.id;
    paintThreads();
    const sourceId = el("HandoffSource").value;
    const current = ++previewRevision;
    el("PreviewEmpty").hidden = false;
    setText(el("PreviewEmpty"), t("正在读取对话预览…"));
    el("PreviewPanel").hidden = true;
    try {
      const preview = await api.gravityPreview(sourceId, thread.id);
      if (current !== previewRevision) return;
      paintPreview(preview);
    } catch (error) {
      if (current !== previewRevision) return;
      resetPreview(error.message);
      showToast(error.message);
    }
  }

  function paintThreads() {
    const query = el("HandoffFilter").value.trim().toLowerCase();
    const list = el("ThreadList");
    const filtered = !query ? threads : threads.filter(thread => {
      const hay = [thread.title || "", ...(thread.folders || [])].join("\n").toLowerCase();
      return hay.includes(query);
    });
    if (!filtered.length) {
      list.replaceChildren();
      el("ThreadStatus").hidden = false;
      setText(el("ThreadStatus"), threads.length ? t("没有匹配的对话。") : t("该账号暂无可读取的本地对话。"));
      return;
    }
    el("ThreadStatus").hidden = true;
    const items = filtered.map(thread => {
      const button = node("button", "handoff-thread");
      button.type = "button";
      button.dataset.threadId = thread.id;
      button.setAttribute("aria-pressed", String(thread.id === selectedThreadId));
      if (thread.id === selectedThreadId) button.classList.add("selected");
      if (!thread.idle) button.classList.add("busy");
      const head = node("div", "handoff-thread-head");
      const title = node("strong", "handoff-thread-title");
      const titleText = thread.title?.trim() || t("未命名对话");
      setText(title, titleText);
      title.title = titleText;
      head.append(title);
      if (!thread.idle) {
        const pill = node("span", "active-pill");
        setText(pill, t("运行中"));
        head.append(pill);
      }
      const meta = node("div", "handoff-thread-meta");
      const folders = Array.isArray(thread.folders) ? thread.folders.filter(Boolean) : [];
      const folderEl = node("span", "handoff-thread-folder");
      const folderText = folders.length ? folders.map(folderBasename).join(" · ") : t("无关联项目目录");
      setText(folderEl, folderText);
      folderEl.title = folders.join("\n") || folderText;
      const details = node("span", "handoff-thread-stats");
      const parts = [t("{0} 步", thread.steps ?? 0)];
      if (thread.updated) parts.push(formatDate(thread.updated));
      setText(details, parts.join(" · "));
      meta.append(folderEl, details);
      button.append(head, meta);
      button.onclick = () => selectThread(thread);
      return button;
    });
    list.replaceChildren(...items);
  }

  async function loadThreads() {
    clearNotice();
    const sourceId = el("HandoffSource").value;
    if (!sourceId) return;
    const current = ++threadRevision;
    threads = [];
    el("ThreadList").replaceChildren();
    el("ThreadStatus").hidden = false;
    setText(el("ThreadStatus"), t("读取中"));
    resetPreview();
    try {
      const items = await api.gravityThreads(sourceId);
      if (current !== threadRevision) return;
      threads = Array.isArray(items) ? items : [];
      paintThreads();
    } catch (error) {
      if (current !== threadRevision) return;
      el("ThreadStatus").hidden = false;
      setText(el("ThreadStatus"), error.message);
      showToast(error.message);
    }
  }

  function open(preferredSourceId = "primary") {
    const accounts = activeAccounts();
    if (!accounts.length) return;
    fillSelect(el("HandoffSource"), accounts, preferredSourceId);
    syncTargets(el("HandoffSource").value);
    el("HandoffFilter").value = "";
    el("HandoffDialog").showModal();
    loadThreads();
  }

  function wire() {
    el("HandoffSource").onchange = () => {
      syncTargets(el("HandoffSource").value);
      loadThreads();
    };
    el("HandoffTarget").onchange = updateActionButtons;
    el("HandoffFilter").oninput = paintThreads;
    el("HandoffText").oninput = updateActionButtons;
    el("HandoffRefresh").onclick = () => withAction(el("HandoffRefresh"), t("读取中"), loadThreads);
    el("CopyHandoff").onclick = async () => {
      const copied = await copyText(el("HandoffText"));
      showToast(copied ? t("已复制交接上下文，请粘贴到目标窗口继续") : t("已选中交接上下文，请按 Ctrl+C 复制"));
    };
    el("CopyAndOpen").onclick = async () => {
      const targetId = el("HandoffTarget").value;
      if (!targetId) return;
      await withAction(el("CopyAndOpen"), t("打开中"), async () => {
        const copied = await copyText(el("HandoffText"));
        await api.gravityOpen(targetId);
        el("HandoffDialog").close();
        onOpened?.();
        showToast(copied
          ? t("已复制交接上下文并打开目标账号，请在新窗口中粘贴继续")
          : t("已打开目标账号，请复制交接上下文并粘贴继续"));
      });
    };
    document.addEventListener("languagechange", () => {
      if (!el("HandoffDialog").open) return;
      const source = el("HandoffSource").value;
      const target = el("HandoffTarget").value;
      const accounts = activeAccounts();
      fillSelect(el("HandoffSource"), accounts, source);
      fillSelect(el("HandoffTarget"), accounts, target);
      paintThreads();
      if (currentPreview) paintPreview(currentPreview);
      else setText(el("PreviewEmpty"), t("选择一条已空闲的对话，预览可带入新账号的纯文本上下文。"));
    });
  }

  return { open, wire };
}
