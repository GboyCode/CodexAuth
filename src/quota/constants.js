const QUOTA_MODE_LOCAL = "local";
const QUOTA_MODE_ONLINE = "online";
const QUOTA_RATE_CARD_BASE_INPUT_CREDITS = 125;
const LOCAL_DATA_CACHE_TTL_MS = 2500;

const CODEX_RATE_CARDS = [
  { pattern: /gpt[-_\s]?5\.5/, input: 125, cachedInput: 12.5, output: 750, fastMultiplier: 2.5 },
  { pattern: /gpt[-_\s]?5\.4[-_\s]?mini/, input: 18.75, cachedInput: 1.875, output: 113, fastMultiplier: 1 },
  { pattern: /gpt[-_\s]?5\.4/, input: 62.5, cachedInput: 6.25, output: 375, fastMultiplier: 2 },
  { pattern: /gpt[-_\s]?5\.3[-_\s]?codex/, input: 43.75, cachedInput: 4.375, output: 350, fastMultiplier: 1 },
  { pattern: /gpt[-_\s]?5\.2/, input: 43.75, cachedInput: 4.375, output: 350, fastMultiplier: 1 },
  { pattern: /gpt[-_\s]?5[-_\s]?codex/, input: 43.75, cachedInput: 4.375, output: 350, fastMultiplier: 1 },
];

module.exports = {
  QUOTA_MODE_LOCAL,
  QUOTA_MODE_ONLINE,
  QUOTA_RATE_CARD_BASE_INPUT_CREDITS,
  LOCAL_DATA_CACHE_TTL_MS,
  CODEX_RATE_CARDS,
};
