(() => {
  const report = (ok, detail) =>
    window.__TAURI_INTERNALS__.invoke("bridge", { op: "test:result", args: [ok, detail] });
  const sleep = () => new Promise((r) => setTimeout(r, 100));
  window.addEventListener("error", (e) => report(false, e.message));
  window.addEventListener("unhandledrejection", (e) => report(false, String(e.reason)));
  window.addEventListener("load", async () => {
    try {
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
        tab.click();
        for (let i = 0; i < 60 && document.querySelector("#quotaSource").textContent === "--"; i++) await sleep();
        if (
          tab.getAttribute("aria-selected") !== "true" ||
          document.querySelector("#quotaSource").textContent === "--"
        )
          throw Error("Usage view did not render");
      }
      await report(true);
    } catch (e) {
      await report(false, String(e));
    }
  });
})();
