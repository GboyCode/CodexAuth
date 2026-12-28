(() => {
  const report = (ok, detail) =>
    window.__TAURI_INTERNALS__.invoke("bridge", { op: "test:result", args: [ok, detail] });
  const sleep = () => new Promise((r) => setTimeout(r, 100));
  window.addEventListener("error", (e) => report(false, e.message));
  window.addEventListener("unhandledrejection", (e) => report(false, String(e.reason)));
  window.addEventListener("load", async () => {
    try {
      // Check the packaged WebView, including icons in initially hidden dialogs.
      // Images loaded on demand, such as the feedback QR code, have no src yet.
      for (const image of document.querySelectorAll("img[src]")) {
        if (!image.naturalWidth || !image.naturalHeight)
          throw Error(`Failed to load bundled image: ${image.getAttribute("src")}`);
      }
      if (location.pathname.endsWith("/message-dialog.html")) {
        for (let i = 0; i < 60 && !document.querySelector("#actions button.primary-btn"); i++) await sleep();
        document.querySelector("#actions button.primary-btn").click();
        return;
      }
      const s = await window.codexAuth.getState();
      if (s.accounts.length) throw Error("Unexpected non-empty test profile");
      for (let i = 0; i < 100 && !document.querySelector("#accountList")?.childElementCount; i++) await sleep();
      if (!document.querySelector("#accountList")?.childElementCount) throw Error("Account list did not render");
      const tab = document.querySelector("#usageTab");
      if (tab) {
        if (s.settings.trayQuotaMode !== "follow" || s.settings.lastProvider !== "codex")
          throw Error("Unexpected default quota display");
        for (const trayQuotaMode of ["gravity", "codex", "follow"]) {
          const updated = await window.codexAuth.updateSettings({ trayQuotaMode });
          if (updated.settings.trayQuotaMode !== trayQuotaMode || updated.settings.lastProvider !== "codex")
            throw Error("Quota display setting was not applied independently of the panel");
        }
        const controls = document.querySelectorAll(".window-controls button:not([hidden])");
        const width = document.querySelector(".window-titlebar").offsetWidth;
        if (window.codexAuth.platform === "win32" ? controls.length !== 3 || width + 138 !== innerWidth : width)
          throw Error("Unexpected main title bar");
        tab.click();
        for (let i = 0; i < 60 && document.querySelector("#quotaSource").textContent === "--"; i++) await sleep();
        if (
          tab.getAttribute("aria-selected") !== "true" ||
          document.querySelector("#quotaSource").textContent === "--"
        )
          throw Error("Usage view did not render");
      }
      if (location.pathname.endsWith("/widget.html") && window.codexAuth.platform === "darwin") {
        if (innerWidth !== 288) throw Error("Unexpected macOS widget width");
        await window.codexAuth.fitMacPanel(450);
        await sleep();
        if (innerWidth !== 288) throw Error("macOS widget width changed on content fit");
      }
      if (location.pathname.endsWith("/widget.html") && window.codexAuth.platform === "win32") {
        const api = window.codexAuth;
        await api.startWidgetResize("nw");
        await api.setWidgetTopmost(true);
        if (!(await api.getWidgetTopmost()).pinned || (await api.startWidgetResize("nw")).ok ||
            (await api.updateWidgetResize()).ok || (await api.collapseWidgetDock()).ok)
          throw Error("Pinned widget accepted movement");
        await api.setWidgetTopmost(false);
        if (!(await api.startWidgetResize("nw")).ok) throw Error("Unpin did not restore resizing");
        await api.endWidgetResize();
      }
      await report(true);
    } catch (e) {
      await report(false, String(e));
    }
  });
})();
