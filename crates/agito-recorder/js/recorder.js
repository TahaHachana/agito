// Reports the user's input to the recorder. `__BINDING__` is replaced with the name of the
// function the recorder exposes; every report is one call to it with a plain object.
// Ported from Motus's RecorderScript.
(() => {
  if (window.__agito_recorder_installed__) return;
  window.__agito_recorder_installed__ = true;

  const report = (payload) => {
    const send = window['__BINDING__'];
    if (typeof send === 'function') send(payload).catch(() => {});
  };

  // Elements are numbered when an event first targets them, so the recorder can find the
  // element an event was about even after the page moved or replaced things.
  const targets = new Map();
  const ids = new WeakMap();
  let seq = 0;
  const targetId = (el) => {
    let id = ids.get(el);
    if (id === undefined) {
      id = ++seq;
      ids.set(el, id);
      targets.set(id, el);
    }
    return id;
  };
  Object.defineProperty(window, '__agito_recorder_target__', {
    value: (id) => targets.get(id) || null,
    configurable: true,
  });

  const modifiers = (e) =>
    (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.metaKey ? 4 : 0) | (e.shiftKey ? 8 : 0);
  const button = (e) => (e.button === 0 ? 'left' : e.button === 1 ? 'middle' : 'right');
  const element = (el) => {
    if (!el || !el.tagName) return {};
    const info = { tagName: el.tagName };
    if (el.type) info.inputType = String(el.type);
    return info;
  };
  const origin = (el) => {
    const r = el && el.getBoundingClientRect ? el.getBoundingClientRect() : null;
    return r ? { x: r.x, y: r.y } : {};
  };
  const base = (type) => ({ type, timestamp: Date.now(), pageUrl: location.href });

  document.addEventListener('mousedown', (e) => {
    report({
      ...base('mousedown'),
      x: e.clientX,
      y: e.clientY,
      button: button(e),
      clickCount: e.detail,
      modifiers: modifiers(e),
      targetId: targetId(e.target),
      ...element(e.target),
    });
  }, true);

  document.addEventListener('mouseup', (e) => {
    report({
      ...base('mouseup'),
      x: e.clientX,
      y: e.clientY,
      button: button(e),
      modifiers: modifiers(e),
      ...element(e.target),
    });
  }, true);

  document.addEventListener('input', (e) => {
    const t = e.target;
    // Checkboxes, radios, selects and file inputs report through `change` instead.
    if (t && (t.tagName === 'SELECT' || ['checkbox', 'radio', 'file'].includes(t.type))) return;
    report({
      ...base('input'),
      ...origin(t),
      value: t && t.isContentEditable ? t.innerText : String(t && t.value != null ? t.value : ''),
      targetId: targetId(t),
      ...element(t),
    });
  }, true);

  document.addEventListener('keydown', (e) => {
    report({
      ...base('keydown'),
      key: e.key,
      code: e.code,
      modifiers: modifiers(e),
      ...element(e.target),
    });
  }, true);

  document.addEventListener('change', (e) => {
    const t = e.target;
    const payload = { ...base('change'), ...origin(t), targetId: targetId(t), ...element(t) };
    if (t.tagName === 'SELECT') {
      payload.selectedValues = Array.from(t.selectedOptions).map((o) => o.value);
    } else if (t.type === 'checkbox' || t.type === 'radio') {
      payload.checked = t.checked;
    }
    report(payload);
  }, true);

  let wheel = null;
  let wheelTimer;
  document.addEventListener('wheel', (e) => {
    wheel = wheel || { dx: 0, dy: 0 };
    wheel.dx += e.deltaX;
    wheel.dy += e.deltaY;
    wheel.x = e.clientX;
    wheel.y = e.clientY;
    clearTimeout(wheelTimer);
    wheelTimer = setTimeout(() => {
      report({
        ...base('scroll'),
        scrollX: wheel.dx,
        scrollY: wheel.dy,
        mouseX: wheel.x,
        mouseY: wheel.y,
      });
      wheel = null;
    }, 50);
  }, { capture: true, passive: true });

  document.addEventListener('blur', (e) => {
    report({ ...base('blur'), ...element(e.target) });
  }, true);
})()
