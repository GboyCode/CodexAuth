const { translate } = require("../ui/i18n");

// Process-wide handles used by the lifecycle and the owning service controllers.
const runtime = {
  settings: null,
  isQuitting: false,
  accountLogin: null,
  onlineAccounts: null,
  autoQuotaRefresher: null,
  autoRecovery: null,
  recoveryCountdown: null,
  lastKeepAliveAt: null,
  t: (source, ...values) => translate(runtime.settings?.language, source, ...values),
};

module.exports = runtime;
