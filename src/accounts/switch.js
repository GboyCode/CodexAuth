const path = require("node:path");
const { optionalText } = require("./transaction");
const { projectStateForSwitch } = require("../codex-project-state");

async function prepareProjectChanges(home, source, target, backup) {
  const name = ".codex-global-state.json";
  const file = path.join(home, name);
  const before = await optionalText(file);
  if (before === null) return [];
  const after = projectStateForSwitch(before, source, target);
  if (after === null) return [];
  await backup(before);
  return [
    { name: name + ".bak", before: await optionalText(file + ".bak"), after },
    { name, before, after },
  ];
}

// The desktop may rotate the source credential on exit. Persist that exact snapshot
// before changing anything in CODEX_HOME. Only a missing/legacy login can be skipped.
async function snapshotSource(index, { file, validate, key, save, mark, backup }) {
  const content = await optionalText(file);
  if (content === null) return { content, identity: null };
  let auth;
  try { auth = validate(content); } catch { /* Legacy or signed-out desktop. */ }
  const identity = auth?.identity ?? null;
  const id = identity && key(identity);
  const matched = id && index.accounts.find(item => key(item.identity ?? {}) === id);
  if (matched) {
    const encrypted = await save(matched.id, content);
    mark(matched, { ...auth, content });
    await backup(content, "before-switch", { encrypted });
  } else {
    await backup(content, "unmatched-before-switch");
  }
  return { content, identity, matchedId: matched?.id };
}

module.exports = { prepareProjectChanges, snapshotSource };
