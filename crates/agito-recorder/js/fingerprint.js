// Describes an element (`this`) for its DOM fingerprint: its tag, a few identifying
// attributes, its text and its nearest ancestors. Ported from Motus's DomFingerprintBuilder,
// which read the same facts over CDP.
function () {
  const el = this;
  const keys = ['id', 'name', 'role', 'data-testid', 'aria-label', 'type', 'href'];
  const attributes = {};
  for (const key of keys) {
    const value = el.getAttribute(key);
    if (value !== null) attributes[key] = value;
  }
  const text = (el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 100);
  const ancestors = [];
  for (let p = el.parentElement; p && ancestors.length < 3; p = p.parentElement) {
    ancestors.unshift(p.localName);
  }
  return {
    tagName: el.localName,
    keyAttributes: attributes,
    visibleText: text || null,
    ancestorPath: ancestors.join(' > '),
  };
}
