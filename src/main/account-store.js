const { createAccountStore, createIndexIO } = require("../accounts/store");
const platform = require("./config");
const storage = require("./files");
const locations = require("./paths");
const preferences = require("./preferences");
const runtime = require("./runtime");

const accountStore = createAccountStore({
  read: () => readIndex(),
  write: index => writeIndex(index),
  onChange: index => runtime.autoQuotaRefresher?.accountsChanged(index),
});

let accountOperationQueue = Promise.resolve();

const indexIO = createIndexIO({
  version: platform.STORE_VERSION, normalizeSettings: preferences.normalizeSettings,
  read: () => storage.readJson(locations.indexPath(), {}),
  write: index => storage.writeJsonAtomic(locations.indexPath(), index),
});

function readIndex() { return indexIO.read(); }

function writeIndex(index) { return indexIO.write(index); }

function waitForIndexMutations() {
  return accountStore.idle();
}

function mutateIndex(mutator, transaction) {
  return accountStore.mutate(mutator, transaction);
}

async function runAccountOperation(task) {
  const previous = accountOperationQueue;
  let release;
  accountOperationQueue = new Promise((resolve) => {
    release = resolve;
  });
  await previous.catch(() => {});
  try {
    await runtime.onlineAccounts?.flushPending();
    return await task();
  } finally {
    release();
  }
}

module.exports = {
  readIndex,
  waitForIndexMutations,
  mutateIndex,
  runAccountOperation,
};
