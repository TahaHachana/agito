// Finds the elements a page object should offer, for `analyze_page`. Called with
// `{ scope, listeners }`: `scope` is a CSS selector to search inside (null for the whole
// document); with `listeners`, it also collects candidates for elements made interactive by
// script (shown with a pointer cursor or focusable through tabindex), which Rust keeps if
// they have listeners of their own.
//
// Leaves the elements, in the order described, in `window.__agito_codegen__` for Rust to
// take handles to, and returns null when `scope` matches nothing. Ported from Motus's
// PageAnalysisEngine scripts.
(options) => {
  const semantic =
    'input:not([type="hidden"]):not([disabled]),' +
    'button:not([disabled]),' +
    'select:not([disabled]),' +
    'textarea:not([disabled]),' +
    'a[href],' +
    '[role="button"]:not([disabled])';
  const root = options.scope === null ? document : document.querySelector(options.scope);
  if (!root) return null;

  const elements = Array.from(root.querySelectorAll(semantic));
  let candidates = [];
  if (options.listeners) {
    const known = new Set(elements);
    for (const el of root.querySelectorAll('*')) {
      if (known.has(el)) continue;
      const rect = el.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;
      const style = getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden') continue;
      if (style.cursor !== 'pointer' && !el.hasAttribute('tabindex')) continue;
      candidates.push(el);
    }
    // A candidate inside another one is part of it: the outer one is kept.
    const set = new Set(candidates);
    candidates = candidates.filter((el) => {
      for (let p = el.parentElement; p; p = p.parentElement) {
        if (set.has(p)) return false;
      }
      return true;
    });
  }

  const forms = new Map();
  document.querySelectorAll('form').forEach((form, i) => forms.set(form, i));
  const value = (el, name) => {
    const v = el.getAttribute(name);
    return v !== null && v.trim() !== '' ? v : null;
  };
  const describe = (el, candidate) => {
    const form = el.closest('form');
    const text = (el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 50);
    return {
      tag: el.localName,
      type: value(el, 'type'),
      id: el.id && el.id.trim() ? el.id : null,
      name: value(el, 'name'),
      ariaLabel: value(el, 'aria-label'),
      placeholder: value(el, 'placeholder'),
      text: text || null,
      href: value(el, 'href'),
      role: value(el, 'role'),
      testId: value(el, 'data-testid'),
      form: form && forms.has(form) ? forms.get(form) : null,
      candidate,
    };
  };

  window.__agito_codegen__ = elements.concat(candidates);
  return elements
    .map((el) => describe(el, false))
    .concat(candidates.map((el) => describe(el, true)));
}
