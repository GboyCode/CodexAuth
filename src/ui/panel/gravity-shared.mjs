import { api, createAccountList, node, setText, t } from "../shared/ui.mjs";
import { createQuotaPreview, gravityUsageStatus, geminiQuota } from "../shared/meters.mjs";
import { state } from "./context.mjs";
import { createGravityUsage, renderGeminiDetails } from "./gravity-usage.mjs";
import { formatDate, showToast, withAction } from "./feedback.mjs";

const el = suffix => document.getElementById("gravity" + suffix);

function positionPopover(menu, trigger) {
  if (!menu || !trigger) return;
  const rect = trigger.getBoundingClientRect();
  requestAnimationFrame(() => {
    const width = menu.offsetWidth || 170;
    const height = menu.offsetHeight || 160;
    menu.style.left = `${Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8))}px`;
    menu.style.top = `${Math.max(8, Math.min(rect.bottom + 6, window.innerHeight - height - 8))}px`;
  });
}

export function createGravityShared() {
  const quotaView = createGravityUsage(refresh);
  let snapshot = null;
  let revision = 0;
  let selectedId = null;
  let expandedId = null;
  let lastLoginState = "idle";
  let lastLoginFlowId = 0;
  let lastNotifiedDoneFlow = 0;
  let renamingAccount = null;
  let deletingAccount = null;

  function sharedCard(id) {
    const element = node("article", "account-card gravity-shared-card");
    element.dataset.gravityAuthId = id;

    const main = node("div", "account-main");
    const line = node("div", "account-name-line");
    const name = node("h3", "account-name");
    const activePill = node("span", "active-pill");
    const checked = node("span");
    const meta = node("div", "account-meta");
    const email = node("span");
    line.append(name, activePill);
    meta.append(email, checked);
    main.append(line, meta);

    const preview = createQuotaPreview();
    const actions = node("div", "account-actions");
    const switchBtn = node("button", "account-action primary");
    const more = node("button", "account-action account-more");
    more.setAttribute("popovertarget", "gravityAuthMenu");
    more.onclick = () => {
      selectedId = id;
      syncMenuState();
      positionPopover(el("AuthMenu"), more);
    };
    const toggle = node("button", "account-expand-cue");
    const details = node("div", "account-quota-details");
    details.id = "gravity-details-" + id;
    toggle.setAttribute("aria-controls", details.id);
    toggle.onclick = () => {
      expandedId = expandedId === id ? null : id;
      updateCards(snapshot.accounts);
    };
    actions.append(switchBtn, toggle, more);
    element.append(main, preview.element, actions, details);

    return {
      element,
      update(account) {
        const busyLogin = ["starting", "waiting", "verifying"].includes(snapshot?.login?.state);
        setText(name, account.displayName || account.email || "Antigravity");
        name.title = account.displayName || "";
        setText(activePill, t("当前"));
        activePill.hidden = !account.isActive;
        setText(email, [account.email !== account.displayName && account.email, account.tier].filter(Boolean).join(" · "));
        email.title = email.textContent;
        email.hidden = !email.textContent;
        const status = gravityUsageStatus(account);
        setText(checked, status || (account.usage?.checkedAt ? t("最近查询 {0}", formatDate(account.usage.checkedAt)) : t("暂无数据")));
        checked.title = account.usage?.checkedAt ? t("最近查询 {0}", formatDate(account.usage.checkedAt)) : "";
        const expanded = expandedId === id;
        element.classList.toggle("expanded", expanded);
        setText(toggle, expanded ? t("收起") : t("详情"));
        toggle.setAttribute("aria-expanded", String(expanded));
        toggle.setAttribute("aria-label", t("{0}：{1}详情", name.textContent, expanded ? t("收起") : t("查看")));
        details.hidden = !expanded;
        const quota = geminiQuota(account.usage);
        preview.update(quota);
        if (expanded) renderGeminiDetails(details, quota);

        switchBtn.hidden = Boolean(account.isActive);
        if (!switchBtn.hasAttribute("aria-busy")) {
          setText(switchBtn, t("切换"));
          switchBtn.disabled = busyLogin;
        }
        switchBtn.onclick = () => switchAccount(account, switchBtn);

        setText(more, t("更多"));
        more.setAttribute("aria-label", t("{0}：更多操作", account.displayName || account.email || "Antigravity"));
      },
    };
  }

  const updateCards = createAccountList(el("SharedList"), sharedCard);

  function syncMenuState() {
    const account = snapshot?.accounts?.find(a => a.id === selectedId);
    const cli = snapshot?.cli;
    const busyLogin = ["starting", "waiting", "verifying"].includes(snapshot?.login?.state);
    el("AuthMenuUsage").disabled = !account || !cli?.installed || !cli?.supportsUsage || Boolean(snapshot?.usageBusy) || quotaView.isBusy() || busyLogin;
    el("AuthMenuReauth").disabled = !cli?.installed || busyLogin;
    el("AuthMenuDelete").disabled = busyLogin;
  }

  function paintCliBanner(cli) {
    const banner = el("CliBanner");
    if (!cli || (cli.installed && cli.supportsUsage)) {
      banner.hidden = true;
      return;
    }
    banner.hidden = false;
    if (!cli.installed) {
      setText(el("CliTitle"), t("未检测到官方 Antigravity CLI (agy)"));
      setText(el("CliDesc"), t("粘贴授权码绑定多账号与读取剩余额度均依赖官方 agy CLI。安装完成后点击右侧刷新即可启用。"));
      setText(el("CliInstallBtn"), t("前往官方下载安装 ↗"));
    } else {
      setText(el("CliTitle"), t("Antigravity CLI 版本过旧"));
      setText(el("CliDesc"), t("当前 CLI 版本（{0}）暂不支持额度查询，建议升级到 1.1.11 及以上后刷新状态。", cli.version || t("版本未知")));
      setText(el("CliInstallBtn"), t("查看官方安装文档 ↗"));
    }
  }

  function paintLoginPanel(login) {
    const panel = el("LoginPanel");
    const state = login?.state || "idle";
    const flowId = login?.flowId || 0;

    if (state === "done" && flowId && flowId !== lastNotifiedDoneFlow) {
      lastNotifiedDoneFlow = flowId;
      if (login.message) showToast(login.message);
    }

    const show = ["starting", "waiting", "verifying", "error", "expired"].includes(state);
    panel.hidden = !show;
    if (!show) {
      lastLoginState = state;
      lastLoginFlowId = flowId;
      return;
    }

    const isError = state === "error" || state === "expired";
    panel.classList.toggle("is-error", isError);
    setText(el("LoginStatus"), t(login.message || login.error || "正在准备登录…"));
    el("LoginCancelBtn").hidden = !login.canCancel;

    const showForm = state === "waiting" || state === "verifying";
    el("LoginForm").hidden = !showForm;
    el("LoginHelper").hidden = !(state === "waiting" && login.url);
    const input = el("LoginCodeInput");
    const submitBtn = el("LoginSubmitBtn");
    const verifying = state === "verifying";
    input.disabled = verifying;
    submitBtn.disabled = verifying || !input.value.trim();
    setText(submitBtn, verifying ? t("校验中") : t("确认提交"));

    if (state === "waiting" && (lastLoginState !== "waiting" || lastLoginFlowId !== flowId)) {
      input.value = "";
      submitBtn.disabled = true;
      setTimeout(() => input.focus(), 0);
    }

    lastLoginState = state;
    lastLoginFlowId = flowId;
  }

  function syncAddDialogCli() {
    const cliInstalled = Boolean(snapshot?.cli?.installed);
    el("DialogSaveCurrentBtn").hidden = !Boolean(snapshot?.current?.signedIn);
    el("DialogStartLoginBtn").disabled = !cliInstalled;
    el("AuthAddCliBox").hidden = cliInstalled;
  }

  function paint() {
    if (!snapshot) return;
    const { cli, desktop, current, accounts, login, usageBusy } = snapshot;
    const active = accounts.find(a => a.isActive);
    const busyLogin = ["starting", "waiting", "verifying"].includes(login?.state);

    const heroTitle = active?.displayName
      || current?.email
      || (current?.signedIn ? t("已登录（未保存）") : t("未检测到 Antigravity 登录"));
    setText(el("CurrentIdentity"), heroTitle);
    el("CurrentIdentity").title = heroTitle;

    const metaParts = [];
    if (active?.email && active.email !== active.displayName) metaParts.push(active.email);
    if (active?.tier || current?.tier) metaParts.push(active?.tier || current?.tier);
    if (cli?.installed) metaParts.push(cli.version ? `agy v${cli.version}` : "agy");
    if (desktop?.installed) metaParts.push(desktop.running ? t("桌面端运行中") : t("桌面端未运行"));
    else metaParts.push(t("未安装桌面端"));
    setText(el("CurrentMeta"), metaParts.join(" · "));

    const usageBtn = el("UsageBtn");
    usageBtn.hidden = !(cli?.installed && cli?.supportsUsage);
    if (!usageBtn.hasAttribute("aria-busy")) {
      usageBtn.disabled = !current?.signedIn || Boolean(usageBusy) || quotaView.isBusy() || busyLogin;
      setText(usageBtn, usageBusy ? t("刷新中") : t("刷新额度"));
    }

    const primaryBtn = el("PrimaryOpen");
    if (!primaryBtn.hasAttribute("aria-busy")) {
      primaryBtn.disabled = !desktop?.installed || busyLogin;
      setText(primaryBtn, desktop?.running ? t("重启 Antigravity") : t("打开 Antigravity"));
    }

    paintCliBanner(cli);
    paintLoginPanel(login);

    setText(el("SharedCount"), String(accounts.length));
    const canSaveCurrent = Boolean(current?.signedIn && !current?.matchedAccountId && !busyLogin);
    el("SaveCurrentBtn").hidden = !canSaveCurrent;
    el("RetryBtn").hidden = !current?.error || !api.gravityAuthRetry;
    el("RetryBtn").disabled = busyLogin || Boolean(usageBusy);
    el("AuthAddBtn").disabled = busyLogin;

    const restartOnSwitch = state.snapshot?.settings?.restartAfterSwitch !== false;
    const hint = current?.error ? t(current.error)
      : !cli?.installed ? t("请先安装官方 Antigravity CLI。")
      : accounts.length ? (restartOnSwitch
        ? t("切换账号会更新本机 Antigravity 登录并重启桌面端，保留共享的项目列表与对话目录。")
        : t("切换账号会更新本机 Antigravity 登录；需手动重启 Antigravity 桌面端生效。"))
      : current?.signedIn ? t("检测到当前本机已登录，可先保存当前账号，再通过粘贴授权码添加更多账号。")
      : t("点击「添加账号」，在浏览器完成 Google 登录并粘贴授权码即可绑定。");
    setText(el("SharedHint"), hint);

    quotaView.paint(snapshot);
    updateCards(accounts);
    el("SharedEmpty").hidden = accounts.length > 0;
    if (el("AuthAddDialog")?.open) syncAddDialogCli();
  }

  async function refresh(forceCli = false, announceCli = false, checkLogin = false) {
    if (!api.gravityAuthState) return null;
    const current = ++revision;
    try {
      const next = await api.gravityAuthState(forceCli, checkLogin);
      if (current !== revision) return snapshot;
      snapshot = next;
      paint();
      if (announceCli) {
        if (next.cli?.installed) {
          showToast(next.cli.version
            ? t("已检测到 Antigravity CLI v{0}", next.cli.version)
            : t("已检测到 Antigravity CLI"));
        } else {
          showToast(t("仍未检测到 agy CLI，请确认已完成安装"));
        }
      }
      return next;
    } catch (error) {
      showToast(error.message);
      return null;
    }
  }

  async function switchAccount(account, button) {
    const restart = state.snapshot?.settings?.restartAfterSwitch !== false;
    await withAction(button, t("切换中"), async () => {
      const next = await api.gravityAuthSwitch(account.id, restart);
      snapshot = next;
      showToast(restart && next.desktop?.installed
        ? t("已切换 Antigravity 账号并重启客户端")
        : t("已切换 Antigravity 账号"));
    });
    paint();
  }

  async function startLogin(label, targetId) {
    if (!snapshot?.cli?.installed) {
      await refresh(true);
      if (!snapshot?.cli?.installed) {
        showToast(t("请先安装官方 Antigravity CLI (agy)"));
        el("CliInstallBtn")?.focus();
        return;
      }
    }
    const flow = await api.gravityAuthLoginStart(label || null, targetId || null);
    if (snapshot) {
      snapshot.login = flow;
      paint();
    } else {
      await refresh(false);
    }
  }

  function wire() {
    el("CliInstallBtn").onclick = () => api.openAppLink("antigravity-cli").catch(e => showToast(e.message));
    el("CliRefreshBtn").onclick = () => withAction(el("CliRefreshBtn"), t("检测中"), () => refresh(true, true));

    el("UsageBtn").onclick = async () => {
      await quotaView.refreshUsage(el("UsageBtn"));
      paint();
    };

    el("RetryBtn").onclick = () => withAction(el("RetryBtn"), t("检测中"), async () => {
      snapshot = await api.gravityAuthRetry();
      paint();
      showToast(snapshot.current?.error ? t(snapshot.current.error) : t("已刷新本地数据"));
    });

    el("SaveCurrentBtn").onclick = () => withAction(el("SaveCurrentBtn"), t("保存中"), async () => {
      snapshot = await api.gravityAuthSaveCurrent(null);
      paint();
      showToast(t("已保存当前 Antigravity 登录"));
    });

    el("AuthAddBtn").onclick = () => {
      el("AuthLabelInput").value = "";
      syncAddDialogCli();
      el("AuthAddDialog").showModal();
      el("AuthLabelInput").focus();
    };
    el("DialogCliInstallBtn").onclick = () => api.openAppLink("antigravity-cli").catch(e => showToast(e.message));
    el("DialogCliRefreshBtn").onclick = () => withAction(el("DialogCliRefreshBtn"), t("检测中"), () => refresh(true, true));

    el("DialogSaveCurrentBtn").onclick = () => withAction(el("DialogSaveCurrentBtn"), t("保存中"), async () => {
      const label = el("AuthLabelInput").value.trim() || null;
      snapshot = await api.gravityAuthSaveCurrent(label);
      el("AuthAddDialog").close();
      paint();
      showToast(t("已保存当前 Antigravity 登录"));
    });

    el("DialogStartLoginBtn").onclick = () => withAction(el("DialogStartLoginBtn"), t("启动中"), async () => {
      const label = el("AuthLabelInput").value.trim() || null;
      el("AuthAddDialog").close();
      await startLogin(label, null);
    });

    el("EmptyAddBtn").onclick = () => el("AuthAddBtn").click();

    el("LoginCodeInput").oninput = () => {
      const verifying = snapshot?.login?.state === "verifying";
      el("LoginSubmitBtn").disabled = verifying || !el("LoginCodeInput").value.trim();
    };
    el("LoginCodeInput").onkeydown = event => {
      if (event.key === "Escape") {
        event.preventDefault();
        el("LoginCancelBtn").click();
      }
    };
    el("LoginForm").onsubmit = async event => {
      event.preventDefault();
      const pasted = el("LoginCodeInput").value.trim();
      if (!pasted || el("LoginSubmitBtn").disabled) return;
      await withAction(el("LoginSubmitBtn"), t("校验中"), async () => {
        const flow = await api.gravityAuthLoginSubmit(pasted);
        if (flow?.state === "done") {
          await refresh(false);
        } else if (snapshot) {
          snapshot.login = flow;
        }
      });
      paint();
    };
    el("LoginCancelBtn").onclick = async () => {
      await withAction(el("LoginCancelBtn"), t("取消中"), async () => {
        const flow = await api.gravityAuthLoginCancel();
        if (snapshot) snapshot.login = flow;
      });
      paint();
    };
    el("LoginOpenBtn").onclick = () => api.gravityAuthLoginOpen().catch(e => showToast(e.message));
    el("LoginCopyUrlBtn").onclick = async () => {
      const url = snapshot?.login?.url;
      if (!url) return;
      try {
        await navigator.clipboard.writeText(url);
        showToast(t("已复制 Google 登录链接"));
      } catch {
        showToast(t("复制失败，请点击「打开登录页」"));
      }
    };

    el("SharedList").onscroll = () => {
      if (el("AuthMenu").matches(":popover-open")) el("AuthMenu").hidePopover();
    };

    el("AuthMenuUsage").onclick = async () => {
      el("AuthMenu").hidePopover();
      const account = snapshot?.accounts?.find(a => a.id === selectedId);
      if (!account) return;
      if (account.isActive) {
        await quotaView.refreshUsage(el("UsageBtn"));
      } else {
        const trigger = el("SharedList")?.querySelector(`[data-gravity-auth-id="${CSS.escape(account.id)}"] .account-more`);
        await quotaView.refreshAccountUsage(account, trigger);
      }
      paint();
    };
    el("AuthMenuRename").onclick = () => {
      el("AuthMenu").hidePopover();
      const account = snapshot?.accounts?.find(a => a.id === selectedId);
      if (!account) return;
      renamingAccount = account;
      el("AuthRenameInput").value = account.displayName || "";
      el("AuthRenameDialog").showModal();
      el("AuthRenameInput").select();
    };
    el("AuthRenameForm").onsubmit = event => {
      event.preventDefault();
      const nextName = el("AuthRenameInput").value.trim();
      if (!nextName || !renamingAccount) return el("AuthRenameInput").focus();
      const id = renamingAccount.id;
      withAction(el("AuthRenameOk"), t("保存中"), async () => {
        snapshot = await api.gravityAuthRename(id, nextName);
        renamingAccount = null;
        el("AuthRenameDialog").close();
        paint();
        showToast(t("已重命名"));
      });
    };
    el("AuthMenuReauth").onclick = () => {
      el("AuthMenu").hidePopover();
      const account = snapshot?.accounts?.find(a => a.id === selectedId);
      if (!account) return;
      startLogin(account.displayName, account.id).catch(e => showToast(e.message));
    };
    el("AuthMenuDelete").onclick = () => {
      el("AuthMenu").hidePopover();
      const account = snapshot?.accounts?.find(a => a.id === selectedId);
      if (!account) return;
      deletingAccount = account;
      setText(el("AuthDeleteBody"), account.isActive
        ? t("从本地账号库移除 {0}？当前已登录的 Antigravity 不会被退出，但之后切换回该账号需重新登录。", account.displayName)
        : t("从本地账号库移除 {0}？再次使用该账号需重新通过授权码登录。", account.displayName));
      el("AuthDeleteDialog").showModal();
    };
    el("AuthDeleteOk").onclick = () => {
      if (!deletingAccount) return;
      const id = deletingAccount.id;
      withAction(el("AuthDeleteOk"), t("删除中"), async () => {
        snapshot = await api.gravityAuthDelete(id);
        deletingAccount = null;
        el("AuthDeleteDialog").close();
        paint();
        showToast(t("已删除本地账号"));
      });
    };
  }

  return {
    refresh,
    wire,
    getSnapshot: () => snapshot,
    repaintUsage: quotaView.repaint,
    paint,
  };
}
