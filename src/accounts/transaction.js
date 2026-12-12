const fs = require("node:fs/promises");
const path = require("node:path");
const crypto = require("node:crypto");

const digest = text => crypto.createHash("sha256").update(text).digest("hex");
async function optionalText(file) {
  try { return await fs.readFile(file, "utf8"); }
  catch (error) { if (error.code === "ENOENT") return null; throw error; }
}

const project = ".codex-global-state.json";
const allowed = new Set([project, project + ".bak", "auth.json", "installation_id"]);
const failure = () => Object.assign(new Error("账号切换未完整恢复。请关闭 Codex，检查存储权限和文件变更后重新打开 CodexAuth。已保留加密恢复记录。"), { code: "SWITCH_RECOVERY" });

// The index rename commits the transaction. Never put plaintext credentials in the journal.
function createSwitchTransaction({ home, journal, encrypt, decrypt, write, stopped, readCommit }) {
  async function recover({ acceptExternal } = {}) {
    const raw = await optionalText(journal);
    if (raw === null) return;
    try {
      const saved = JSON.parse(await decrypt(raw));
      if (saved.home !== home || !saved.id || saved.version !== 1) throw failure();
      if (await readCommit() !== saved.id) {
        let checked = false;
        const conflicts = [];
        for (const { name, before, afterHash } of saved.entries.reverse()) {
          if (!allowed.has(name)) throw failure();
          const file = path.join(home, name);
          const current = await optionalText(file);
          if (current === before) continue;
          if (current === null || digest(current) !== afterHash) {
            conflicts.push(name);
            continue;
          }
          if (!checked) { await stopped(); checked = true; }
          if (await optionalText(file) !== current) throw failure();
          if (before === null) await fs.rm(file, { force: true });
          else await write(file, before);
        }
        if (conflicts.length) {
          if (!await acceptExternal?.(conflicts)) throw failure();
          await fs.rename(journal, path.join(path.dirname(journal), "switch-conflict-" + crypto.randomUUID() + ".encrypted"));
          return;
        }
      }
      await fs.rm(journal, { force: true });
    } catch (cause) {
      throw Object.assign(failure(), { cause });
    }
  }

  async function apply(index, changes, check) {
    const id = crypto.randomUUID();
    const entries = changes.map(({ name, before, after }) => {
      if (!allowed.has(name)) throw new Error("Unexpected switch file");
      return { name, before, afterHash: digest(after) };
    });
    const encrypted = await encrypt(JSON.stringify({ version: 1, home, id, entries }));
    await stopped();
    for (const { name, before } of entries) {
      if (await optionalText(path.join(home, name)) !== before) throw new Error("切换期间文件已变更，已停止切换。");
    }
    check();
    await write(journal, encrypted);
    await stopped();
    for (const { name, before, after, replace } of changes) {
      const file = path.join(home, name);
      if (await optionalText(file) !== before) throw new Error("切换期间文件已变更，已停止切换。");
      check();
      await (replace ? replace(after) : write(file, after));
    }
    for (const { name, after } of changes) {
      if (await optionalText(path.join(home, name)) !== after) throw new Error("切换期间文件已变更，已停止切换。");
    }
    check();
    index.switchCommit = id;
  }

  // A successful index write already establishes the commit. Avoid decrypting a
  // potentially large project backup again in the normal path.
  async function finish() {
    try { await fs.rm(journal, { force: true }); }
    catch (cause) {
      throw Object.assign(new Error("账号已切换，但未能清理恢复记录。请检查存储权限后重新打开 CodexAuth。"), { switched: true, cause });
    }
  }
  return { apply, recover, finish };
}

module.exports = { createSwitchTransaction, optionalText };
