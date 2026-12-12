export const api = window.codexAuth;
export const q = window.CodexQuotaUI;
export const t = window.CodexI18n.t;

export function identityLabel(identity) {
  if (!identity) return t("未检测到登录");
  return identity.email || identity.userId || identity.subject || t("未知账号");
}

export function setText(element, value) {
  if (element.textContent !== value) element.textContent = value;
}

export function node(tag, className) {
  const element = document.createElement(tag);
  if (className) element.className = className;
  return element;
}

// Each card owns its DOM references. Reuse them across snapshots and only
// move a card if the account order has actually changed.
export function createAccountList(container, createCard) {
  const cards = new Map();
  function update(accounts) {
    const ids = new Set(accounts.map(account => account.id));
    for (const [id, card] of cards) {
      if (ids.has(id)) continue;
      card.element.remove();
      cards.delete(id);
    }
    accounts.forEach((account, index) => {
      let card = cards.get(account.id);
      if (!card) {
        card = createCard(account.id);
        cards.set(account.id, card);
      }
      card.account = account;
      card.index = index;
      card.update(account, index);
      const before = container.children[index];
      if (before !== card.element) container.insertBefore(card.element, before ?? null);
    });
  }

  update.patch = (id, patch) => {
    const card = cards.get(id);
    if (!card) return false;
    Object.assign(card.account, patch);
    card.update(card.account, card.index);
    return true;
  };
  return update;
}
