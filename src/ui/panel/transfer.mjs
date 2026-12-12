import { api, t } from "../shared/ui.mjs";
import { els } from "./context.mjs";
import { showToast, withAction } from "./feedback.mjs";

export function wireTransfer(render) {
  let transferMode = "export";
  let transferBusy = false;
  let importSelection = null;

  async function startCredentialImport() {
    await withAction(els.importCredentialsBtn, t("选择文件中"), async () => {
      const selection = await api.selectPortable();
      if (selection.canceled) return;
      importSelection = selection;
      openCredentialTransfer("import");
    });
  }

  function openCredentialTransfer(mode) {
    transferMode = mode;
    const exporting = mode === "export" || mode === "export-all";
    const all = mode === "export-all";
    els.transferForm.reset();
    els.transferError.textContent = "";
    els.transferTitle.textContent = all ? t("导出全部账号") : exporting ? t("导出当前账号") : t("导入账号凭证");
    els.transferDescription.textContent = all
      ? t("为全部已保存账号和当前登录各导出一份加密文件，共用本次迁移密码。")
      : exporting
      ? t("导出当前登录的加密凭证。在另一台电脑导入时，需要相同的迁移密码。")
      : t("已选择 {0} 个凭证文件。输入这批文件共用的迁移密码即可批量导入；不同密码的文件请分批选择。", importSelection.count);
    els.transferDescription.title = exporting ? "" : importSelection.names.join("\n");
    els.transferConfirmGroup.hidden = !exporting;
    els.transferConfirm.required = exporting;
    els.transferSubmit.textContent = all ? t("选择保存文件夹") : exporting ? t("选择保存位置") : t("导入所选账号");
    els.transferDialog.showModal();
    els.transferPassword.focus();
  }

  async function submitCredentialTransfer(event) {
    event.preventDefault();
    if (transferBusy || !els.transferForm.reportValidity()) return;
    const exporting = transferMode === "export" || transferMode === "export-all";
    if (exporting && els.transferPassword.value !== els.transferConfirm.value) {
      els.transferError.textContent = t("两次输入的迁移密码不一致。");
      return;
    }
    transferBusy = true;
    els.transferError.textContent = "";
    els.transferSubmit.disabled = true;
    els.transferCancel.disabled = true;
    let password = els.transferPassword.value;
    els.transferPassword.value = "";
    els.transferConfirm.value = "";
    try {
      const result = exporting ? await api.exportPortable(password, transferMode === "export-all" ? "all" : "current") : await api.importPortable(password, importSelection.selectionId);
      if (!result.canceled) {
        if (result.snapshot) render(result.snapshot);
        els.transferDialog.close();
        showToast(transferMode === "export-all" ? t("已导出 {0} 个账号的加密凭证", result.count)
          : exporting ? t("加密凭证已导出，可在另一台电脑导入")
          : t("已导入 {0} 个账号{1}，在列表点击“切换”即可使用", result.importedCount, result.skippedCount ? t("，{0} 个当前账号保留本机凭证", result.skippedCount) : ""));
      }
    } catch (error) { els.transferError.textContent = error.message; }
    finally {
      password = "";
      transferBusy = false;
      els.transferSubmit.disabled = false;
      els.transferCancel.disabled = false;
    }
  }

  els.exportCredentialsBtn.addEventListener("click", () => {
    els.transferMenu.hidePopover();
    els.exportScopeDialog.returnValue = "";
    els.exportScopeDialog.showModal();
  });
  els.exportScopeDialog.addEventListener("close", () => {
    if (els.exportScopeDialog.returnValue === "current") openCredentialTransfer("export");
    else if (els.exportScopeDialog.returnValue === "all") openCredentialTransfer("export-all");
  });
  els.importCredentialsBtn.addEventListener("click", () => { els.transferMenu.hidePopover(); startCredentialImport(); });
  els.transferForm.addEventListener("submit", submitCredentialTransfer);
  els.transferCancel.addEventListener("click", () => els.transferDialog.close());
  els.transferDialog.addEventListener("cancel", (event) => { if (transferBusy) event.preventDefault(); });
  els.transferDialog.addEventListener("close", () => {
    els.transferForm.reset(); els.transferError.textContent = "";
    if (importSelection) { api.cancelPortable(importSelection.selectionId).catch(() => {}); importSelection = null; }
  });
}
