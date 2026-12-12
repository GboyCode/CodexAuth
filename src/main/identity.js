const crypto = require("node:crypto");
const fs = require("node:fs/promises");
const { subscriptionFromClaims, mergeSubscriptionClaims } = require("../subscription");
const { normalizePlanType } = require("../quota/token-math");
const locations = require("./paths");

const INSTALLATION_ID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function normalizeInstallationId(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim().toLowerCase();
  return INSTALLATION_ID_RE.test(trimmed) ? trimmed : null;
}

async function readCodexInstallationId() {
  try {
    return normalizeInstallationId(await fs.readFile(locations.installationIdPath(), "utf8"));
  } catch {
    return null;
  }
}

function uniqueInstallationId(used) {
  let candidate;
  do {
    candidate = crypto.randomUUID().toLowerCase();
  } while (used.has(candidate));
  used.add(candidate);
  return candidate;
}

function ensureUniqueAccountInstallationIds(index, activeKey = null, diskInstallationId = null) {
  let changed = false;
  const accounts = Array.isArray(index?.accounts) ? index.accounts : [];
  const normalizedDisk = normalizeInstallationId(diskInstallationId);
  const activeAccount = (activeKey && accounts.find((a) => identityKey(a.identity ?? {}) === activeKey))
    || (index?.activeAccountId && accounts.find((a) => a.id === index.activeAccountId))
    || null;
  const ordered = activeAccount
    ? [activeAccount, ...accounts.filter((a) => a !== activeAccount)]
    : [...accounts];
  const otherStoredIds = new Set();
  for (const account of ordered) {
    if (account === activeAccount) continue;
    const valid = normalizeInstallationId(account.installationId);
    if (valid) otherStoredIds.add(valid);
  }
  const used = new Set();
  for (const account of ordered) {
    let valid = normalizeInstallationId(account.installationId);
    if (account === activeAccount && !valid && normalizedDisk && !otherStoredIds.has(normalizedDisk)) {
      valid = normalizedDisk;
    }
    if (valid && !used.has(valid)) {
      if (account.installationId !== valid) {
        account.installationId = valid;
        changed = true;
      }
      used.add(valid);
    } else {
      if (normalizedDisk && account !== activeAccount) used.add(normalizedDisk);
      account.installationId = uniqueInstallationId(used);
      changed = true;
    }
  }
  return changed;
}

function base64UrlDecode(input) {
  const normalized = input.replace(/-/g, "+").replace(/_/g, "/");
  const padded = normalized.padEnd(normalized.length + ((4 - (normalized.length % 4)) % 4), "=");
  return Buffer.from(padded, "base64").toString("utf8");
}

function decodeJwtPayload(token) {
  if (typeof token !== "string") return null;
  const parts = token.split(".");
  if (parts.length < 2) return null;
  try {
    return JSON.parse(base64UrlDecode(parts[1]));
  } catch {
    return null;
  }
}

function nestedClaim(payload, key) {
  const nested = payload?.["https://api.openai.com/auth"];
  return typeof nested?.[key] === "string" ? nested[key] : null;
}

function extractIdentity(authJson) {
  const tokens = authJson?.tokens ?? {};
  const accessPayload = decodeJwtPayload(tokens.access_token);
  const idPayload = decodeJwtPayload(tokens.id_token);
  const email =
    (typeof idPayload?.email === "string" && idPayload.email) ||
    nestedClaim(idPayload, "email") ||
    nestedClaim(accessPayload, "email") ||
    null;
  const userId =
    (typeof accessPayload?.chatgpt_account_id === "string" && accessPayload.chatgpt_account_id) ||
    nestedClaim(accessPayload, "chatgpt_account_id") ||
    (typeof idPayload?.chatgpt_account_id === "string" && idPayload.chatgpt_account_id) ||
    nestedClaim(idPayload, "chatgpt_account_id") ||
    null;
  const subject =
    (typeof idPayload?.sub === "string" && idPayload.sub) ||
    (typeof accessPayload?.sub === "string" && accessPayload.sub) ||
    null;
  const accountUserId =
    nestedClaim(accessPayload, "chatgpt_account_user_id") ||
    nestedClaim(idPayload, "chatgpt_account_user_id") ||
    null;
  const chatgptUserId =
    nestedClaim(accessPayload, "chatgpt_user_id") ||
    nestedClaim(idPayload, "chatgpt_user_id") ||
    nestedClaim(accessPayload, "user_id") ||
    nestedClaim(idPayload, "user_id") ||
    null;
  const planType =
    nestedClaim(accessPayload, "chatgpt_plan_type") ||
    nestedClaim(idPayload, "chatgpt_plan_type") ||
    null;
  const identity = { email, userId, subject, accountUserId, chatgptUserId, planType };
  return { ...identity, subscription: subscriptionFromClaims([accessPayload, idPayload], identity) };
}

function tokenExpirySeconds(token) {
  const payload = decodeJwtPayload(token);
  return typeof payload?.exp === "number" ? payload.exp : null;
}

function authTokenStatus(parsed) {
  const accessExp = tokenExpirySeconds(parsed?.tokens?.access_token);
  const accessTokenExpiresAt = accessExp ? new Date(accessExp * 1000).toISOString() : null;
  return {
    accessTokenExpiresAt,
    accessTokenExpired: accessExp ? accessExp * 1000 <= Date.now() : null,
  };
}

function validateAuthJson(content) {
  let parsed;
  try {
    parsed = JSON.parse(content);
  } catch {
    throw new Error("auth.json is not valid JSON.");
  }

  if (parsed.auth_mode !== "chatgpt") {
    throw new Error("Only Codex App ChatGPT sign-in auth is supported in this app.");
  }
  const tokens = parsed.tokens ?? {};
  if (!tokens.access_token || !tokens.refresh_token) {
    throw new Error("auth.json is missing access_token or refresh_token.");
  }
  const identity = extractIdentity(parsed);
  if (!identity.email && !identity.userId && !identity.subject) {
    throw new Error("Cannot identify this Codex account from auth.json.");
  }
  return { parsed, identity };
}

function identityKey(identity) {
  // Business/workspace ids and person ids are not unique enough by themselves:
  // same Business workspace can have multiple people, and one person can belong to multiple workspaces.
  const personKey = identity.subject || identity.email || null;
  const workspaceKey = identity.userId || null;
  if (personKey && workspaceKey) return `${personKey}::${workspaceKey}`;
  return personKey || workspaceKey || null;
}

function safeAccountName(input, identity) {
  const fallback = identity.email || identity.userId || identity.subject || "Codex Account";
  const trimmed = typeof input === "string" ? input.trim() : "";
  return trimmed || fallback;
}

function createAccountRecord(auth, displayName, now, { installationId } = {}) {
  const account = {
    id: crypto.randomUUID(),
    displayName,
    identity: auth.identity,
    installationId: normalizeInstallationId(installationId) ?? crypto.randomUUID().toLowerCase(),
    createdAt: now,
    updatedAt: now,
    lastRefresh: authLastRefresh(auth.parsed),
    authFingerprint: fingerprint(auth.content),
    refreshTokenFingerprint: refreshTokenFingerprint(auth.parsed),
    lastSwitchedAt: now,
  };
  Object.assign(account, authTokenStatus(auth.parsed));
  return account;
}

function fingerprint(content) {
  return crypto.createHash("sha256").update(content).digest("hex");
}

function authLastRefresh(parsed) {
  return typeof parsed?.last_refresh === "string" ? parsed.last_refresh : null;
}

function refreshTokenFingerprint(parsed) {
  const refreshToken = parsed?.tokens?.refresh_token;
  return typeof refreshToken === "string" && refreshToken ? fingerprint(refreshToken) : null;
}

function markAccountAuthSnapshot(account, auth, content, now, { trustedLogin = false } = {}) {
  const nextRefreshTokenFingerprint = refreshTokenFingerprint(auth.parsed);
  if (
    account.refreshTokenFingerprint &&
    nextRefreshTokenFingerprint &&
    account.refreshTokenFingerprint !== nextRefreshTokenFingerprint
  ) {
    account.refreshTokenRotatedAt = now;
  }
  const sameIdentity = identityKey(account.identity ?? {}) === identityKey(auth.identity)
    && normalizePlanType(account.identity?.planType) === normalizePlanType(auth.identity.planType);
  const subscription = sameIdentity ? mergeSubscriptionClaims(account.identity?.subscription, auth.identity.subscription) : auth.identity.subscription;
  if (!sameIdentity) { delete account.subscription; delete account.subscriptionStatus; }
  account.identity = { ...auth.identity, subscription };
  account.updatedAt = now;
  account.lastRefresh = authLastRefresh(auth.parsed);
  account.authFingerprint = fingerprint(content);
  account.refreshTokenFingerprint = nextRefreshTokenFingerprint;
  Object.assign(account, authTokenStatus(auth.parsed));
  // Reading/importing a structurally valid file does not prove a live login.
  if (trustedLogin) {
    delete account.needsReauth;
    delete account.reauthReason;
    delete account.reauthMarkedAt;
    if (account.onlineQuotaStatus?.code === "reauth") {
      delete account.onlineQuotaStatus;
    }
  }
}

function portableSnapshotRisk(previous, incoming) {
  if (JSON.stringify(previous.tokens) === JSON.stringify(incoming.tokens)) return null;
  const before = Date.parse(authLastRefresh(previous));
  const after = Date.parse(authLastRefresh(incoming));
  if (Number.isFinite(before) && Number.isFinite(after) && after < before) return "older";
  if (!Number.isFinite(before) || !Number.isFinite(after) || after === before) return "unknown";
  return null;
}

function hasNewLoginSnapshot(account, auth) {
  const next = refreshTokenFingerprint(auth.parsed);
  return !!next && !!account.refreshTokenFingerprint && next !== account.refreshTokenFingerprint;
}

module.exports = {
  normalizeInstallationId,
  readCodexInstallationId,
  ensureUniqueAccountInstallationIds,
  authTokenStatus,
  validateAuthJson,
  identityKey,
  safeAccountName,
  createAccountRecord,
  fingerprint,
  authLastRefresh,
  markAccountAuthSnapshot,
  portableSnapshotRisk,
  hasNewLoginSnapshot,
};
