// Serialize read-modify-write operations, including recovery before the next reader.
function createAccountStore({ read, write, onChange }) {
  let queue = Promise.resolve();
  let recoveryRequired = false;
  function mutate(action, transaction) {
    const operation = queue.then(async () => {
      if (recoveryRequired) throw new Error("请重新打开 CodexAuth 完成账号恢复。");
      const index = await read();
      let result;
      let committed = false;
      try {
        result = await action(index) ?? {};
        if (result.write !== false) {
          await write(index);
          committed = true;
        }
      } finally {
        if (transaction) {
          try { await (committed ? transaction.finish() : transaction.recover()); }
          catch (error) { recoveryRequired = true; throw error; }
        }
      }
      if (result.write !== false) onChange(index);
      return result.value;
    });
    queue = operation.catch(() => {});
    return operation;
  }
  return { mutate, idle: () => queue };
}

function createIndexIO({ version, read, write, normalizeSettings }) {
  function normalize(data) {
    return {
      version,
      switchCommit: data.switchCommit ?? null,
      activeAccountId: data.activeAccountId ?? null,
      accounts: Array.isArray(data.accounts) ? data.accounts : [],
      deletedIdentityKeys: Array.isArray(data.deletedIdentityKeys) ? data.deletedIdentityKeys : [],
      settings: normalizeSettings(data.settings),
      recovery: data.recovery ?? null,
    };
  }
  return {
    read: async () => normalize(await read()),
    write: index => write(normalize(index)),
  };
}

module.exports = { createAccountStore, createIndexIO };
