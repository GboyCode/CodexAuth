const indexStore = require("./account-store");
const vault = require("./vault");
const identities = require("./identity");
const storage = require("./files");
const locations = require("./paths");

let activeRead = null;

// Share only overlapping display reads behind the same mutation barrier.
// Login, switching and credential renewal always perform their own checks.
function readViewSource() {
  const barrier = indexStore.waitForIndexMutations();
  if (activeRead && activeRead.barrier === barrier) return activeRead.promise;
  const job = { barrier };
  job.promise = Promise.resolve(barrier).then(async () => {
    const [index, current] = await Promise.all([indexStore.readIndex(), currentIdentity()]);
    return { index, current, currentIdentityKey: current.exists && !current.error ? identities.identityKey(current) : null };
  }).finally(() => {
    if (activeRead === job) activeRead = null;
  });
  activeRead = job;
  return job.promise;
}

async function currentIdentity() {
  try {
    const auth = await vault.readCurrentAuth();
    const { email, userId, subject } = auth.identity;
    return {
      exists: true, email, userId, subject,
      fingerprint: auth.content ? identities.fingerprint(auth.content) : null,
    };
  } catch (error) {
    const path = locations.authPath();
    return { exists: await storage.pathExists(path), error: error.message };
  }
}

function findCurrentAccount(index, currentIdentityKey) {
  return currentIdentityKey
    ? index.accounts.find(item => identities.identityKey(item.identity ?? {}) === currentIdentityKey)
    : null;
}

module.exports = { readViewSource, findCurrentAccount };
