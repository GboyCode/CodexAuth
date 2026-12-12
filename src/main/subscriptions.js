const { accountSubscription } = require("../subscription");
const { createSubscriptionReader } = require("../subscription-client");
const { normalizePlanType } = require("../quota/token-math");
const platform = require("./config");
const identities = require("./identity");
const notifications = require("./notifications");
const runtime = require("./runtime");
const indexStore = require("./account-store");
const vault = require("./vault");

let subscriptionReader = null;
let subscriptionTimer = null;

async function readSubscriptionCredentials(id) {
  const account = (await indexStore.readIndex()).accounts.find((item) => item.id === id);
  if (!account) return null;
  const current = await vault.readCurrentAuth().catch(() => null);
  const active = current && identities.identityKey(current.identity) === identities.identityKey(account.identity);
  const content = active ? current.content : await vault.loadAccountAuth(id);
  const auth = identities.validateAuthJson(content);
  if (identities.identityKey(auth.identity) !== identities.identityKey(account.identity)) throw new Error("账号身份已改变。");
  return { content, identity: auth.identity };
}

function getSubscriptions() {
  if (subscriptionReader) return subscriptionReader;
  subscriptionReader = createSubscriptionReader({
    getAccount: async (id) => (await indexStore.readIndex()).accounts.find((account) => account.id === id),
    listAccounts: async () => (await indexStore.readIndex()).accounts,
    readCredentials: readSubscriptionCredentials,
    saveResult: async (id, expected, subscription, status) => {
      // Reads do not rotate credentials; discard a response if credentials or
      // identity changed while it was in flight. Never write back auth.json.
      const fresh = await readSubscriptionCredentials(id).catch(() => null);
      if (expected && (!fresh || fresh.content !== expected.content)) return;
      const changed = await indexStore.mutateIndex(async (index) => {
        const account = index.accounts.find((item) => item.id === id);
        if (!account || (expected && (identities.identityKey(account.identity) !== identities.identityKey(expected.identity)
          || normalizePlanType(account.identity?.planType) !== normalizePlanType(expected.identity.planType)))
          || Date.parse(account.subscriptionStatus?.checkedAt) > Date.parse(status.checkedAt)) return { write: false, value: false };
        if (subscription) account.subscription = subscription;
        account.subscriptionStatus = status;
        return { value: { subscription: accountSubscription(account) } };
      });
      if (changed) notifications.broadcastStateChanged({ scope: "account-quota", id, patch: changed });
    },
  });
  return subscriptionReader;
}

function startSubscriptionPolling() {
  if (platform.isMac) return;
  if (subscriptionTimer) return;
  const poll = () => { if (!runtime.isQuitting) getSubscriptions().checkAll().catch(() => {}); };
  subscriptionTimer = setInterval(poll, 3600000);
  subscriptionTimer.unref?.();
  poll();
}

function dispose() {
  subscriptionReader?.stop();
  if (subscriptionTimer) clearInterval(subscriptionTimer);
}

module.exports = {
  getSubscriptions,
  startSubscriptionPolling,
  dispose,
};
