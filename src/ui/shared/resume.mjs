import { api } from "./ui.mjs";

// Each renderer shares a single saved preference. Pending recovery jobs
// remain one-shot and are never re-created from this flag at startup.
const inputs = [...document.querySelectorAll("#resumeTasks, #resumeOnSwitch")];
let saving = false;
export function renderResume(snapshot) {
  if (!saving) {
    for (const input of inputs) input.checked = snapshot?.settings?.resumeOnSwitch === true;
  }
}

export function wireResume(render, showError) {
  for (const input of inputs) {
    input.addEventListener("change", async () => {
      if (saving) return;
      const checked = input.checked;
      saving = true;
      for (const option of inputs) {
        option.disabled = true;
        option.checked = checked;
      }
      try {
        const snapshot = await api.saveResumePreference(checked);
        saving = false;
        render(snapshot);
      } catch (error) {
        for (const option of inputs) option.checked = !checked;
        showError(error.message);
      } finally {
        saving = false;
        for (const option of inputs) option.disabled = false;
      }
    });
  }
}
