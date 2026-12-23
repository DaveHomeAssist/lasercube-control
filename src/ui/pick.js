// Pick lists drawn in the page (menu system spec, C6).
//
// A browser drop-down list takes the keyboard while it is open: the first Space
// or Esc closes the list and never reaches the page, so Blackout is missed. No
// <select> in the console may open one. Each <select> stays in the page as the
// value, with its id, options and change event, but out of sight and out of
// reach. A button and a list made of ordinary elements do the talking.
//
// - Space and Esc are Blackout with the list open. Esc also closes it.
// - Arrows, Home, End and typing move. Enter or a click picks. Tab leaves.
// - The list never covers the output bar.
(function () {
  'use strict';
  const native = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value');
  const picks = new WeakMap();
  let count = 0, open = null, typed = '', typedAt = 0;

  const list = document.createElement('div');
  list.id = 'pickList';
  list.className = 'pick-list';
  list.setAttribute('role', 'listbox');
  list.hidden = true;

  function nameOf(sel) {
    const own = sel.getAttribute('aria-label');
    if (own) return own;
    const l = sel.labels && sel.labels[0];
    if (!l) return '';
    return [...l.childNodes].filter(n => n.nodeType === Node.TEXT_NODE).map(n => n.textContent).join(' ').trim();
  }

  function paint(p) {
    const o = p.sel.selectedOptions[0];
    const text = o ? o.textContent : '';
    if (p.text.textContent !== text) p.text.textContent = text;
    p.btn.disabled = p.sel.disabled;
    p.btn.setAttribute('aria-label', `${p.name}: ${text}`);
    if (open === p) fill(p);
  }

  function enhance(sel) {
    if (picks.has(sel)) return;
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'pick';
    btn.dataset.pick = sel.id;
    btn.title = sel.title;
    btn.setAttribute('role', 'combobox');
    btn.setAttribute('aria-haspopup', 'listbox');
    btn.setAttribute('aria-expanded', 'false');
    btn.setAttribute('aria-controls', list.id);
    const text = document.createElement('span');
    btn.append(text);
    const p = { sel, btn, text, name: nameOf(sel), active: 0 };
    picks.set(sel, p);

    // inert: no focus, no click and no keys, so nothing can open the browser's list.
    sel.inert = true;
    sel.classList.add('pick-src');
    sel.after(btn);
    // Code that sets .value sends no event, so watch the property.
    Object.defineProperty(sel, 'value', {
      configurable: true, enumerable: true,
      get() { return native.get.call(this); },
      set(v) { native.set.call(this, v); paint(p); },
    });
    sel.addEventListener('change', () => paint(p));
    new MutationObserver(() => paint(p)).observe(sel, { childList: true, attributes: true, attributeFilter: ['disabled'] });
    for (const l of sel.labels || []) {
      l.addEventListener('click', e => { if (!btn.contains(e.target)) { e.preventDefault(); btn.focus(); } });
    }

    btn.addEventListener('click', () => { if (open === p) close(); else show(p); });
    btn.addEventListener('keydown', e => key(p, e));
    btn.addEventListener('blur', () => { if (open === p) close(); });
    paint(p);
  }

  function fill(p) {
    const opts = [...p.sel.options];
    p.active = Math.max(0, Math.min(p.active, opts.length - 1));
    list.replaceChildren(...opts.map((o, i) => {
      const el = document.createElement('div');
      el.id = `pickOpt${i}`;
      el.className = 'pick-opt';
      el.setAttribute('role', 'option');
      el.setAttribute('aria-selected', String(o.selected));
      el.dataset.v = o.value;
      el.textContent = o.textContent;
      return el;
    }));
    mark(p, p.active);
  }

  function mark(p, i) {
    const all = list.children;
    if (!all.length) return;
    p.active = Math.max(0, Math.min(i, all.length - 1));
    for (const el of all) el.classList.toggle('active', el === all[p.active]);
    p.btn.setAttribute('aria-activedescendant', all[p.active].id);
    all[p.active].scrollIntoView({ block: 'nearest' });
  }

  function place(p) {
    const r = p.btn.getBoundingClientRect(), gap = 4, edge = 8;
    // Arm, Laser on, Disarm and Blackout stay in the clear.
    const bar = document.querySelector('.dock');
    const top = bar ? bar.getBoundingClientRect() : null;
    const floor = top && top.height && top.top > r.top ? top.top : window.innerHeight;
    const below = floor - r.bottom - gap - edge, above = r.top - gap - edge;
    list.style.maxHeight = '';
    list.style.minWidth = `${r.width}px`;
    const want = Math.min(list.scrollHeight + 2, 360);
    const up = below < want && above > below;
    const h = Math.min(want, up ? above : below);
    list.style.maxHeight = `${h}px`;
    list.style.top = `${up ? r.top - gap - h : r.bottom + gap}px`;
    list.style.left = `${Math.max(edge, Math.min(r.left, window.innerWidth - list.offsetWidth - edge))}px`;
    p.at = `${r.left},${r.top}`;
  }

  function show(p) {
    if (open) close();
    p.btn.focus(); // WebKit does not focus a clicked button.
    open = p;
    p.active = p.sel.selectedIndex;
    list.setAttribute('aria-label', p.name);
    list.hidden = false;
    fill(p);
    place(p);
    mark(p, p.active);
    p.btn.setAttribute('aria-expanded', 'true');
  }

  function close() {
    const p = open;
    open = null;
    list.hidden = true;
    list.replaceChildren();
    if (!p) return;
    p.btn.setAttribute('aria-expanded', 'false');
    p.btn.removeAttribute('aria-activedescendant');
  }

  function choose(p, i) {
    const o = p.sel.options[i];
    close();
    if (!o || o.disabled || o.value === p.sel.value) return;
    p.sel.value = o.value;
    p.sel.dispatchEvent(new Event('input', { bubbles: true }));
    p.sel.dispatchEvent(new Event('change', { bubbles: true }));
  }

  function key(p, e) {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const n = p.sel.options.length;
    const moves = { ArrowDown: p.active + 1, ArrowUp: p.active - 1, Home: 0, End: n - 1, PageDown: p.active + 8, PageUp: p.active - 8 };
    if (e.key in moves) {
      e.preventDefault(); e.stopPropagation();
      if (open === p) mark(p, moves[e.key]); else show(p);
    } else if (e.key === 'Enter') {
      e.preventDefault(); e.stopPropagation();
      if (e.repeat) return;
      if (open === p) choose(p, p.active); else show(p);
    } else if (e.key.length === 1 && e.key !== ' ' && e.key !== '?') {
      // Letters jump to an option, and don't reach shortcuts such as M.
      e.preventDefault(); e.stopPropagation();
      const now = Date.now();
      typed = now - typedAt > 700 ? e.key.toLowerCase() : typed + e.key.toLowerCase();
      typedAt = now;
      if (open !== p) show(p);
      const i = [...p.sel.options].findIndex(o => o.textContent.trim().toLowerCase().startsWith(typed));
      if (i >= 0) mark(p, i);
    }
  }

  // The blackout listener stops Esc on its way down, so listen beside it.
  window.addEventListener('keydown', e => { if (e.key === 'Escape' && open) close(); }, true);
  document.addEventListener('pointerdown', e => {
    if (open && !list.contains(e.target) && !open.btn.contains(e.target)) close();
  }, true);
  list.addEventListener('pointerdown', e => e.preventDefault()); // focus stays on the button
  list.addEventListener('mousedown', e => e.preventDefault());
  list.addEventListener('pointermove', e => {
    const el = e.target.closest('.pick-opt');
    if (el && open && !el.classList.contains('active')) mark(open, [...list.children].indexOf(el));
  });
  list.addEventListener('click', e => {
    const el = e.target.closest('.pick-opt');
    if (el && open) choose(open, [...list.children].indexOf(el));
  });
  const moved = () => {
    if (!open) return;
    const r = open.btn.getBoundingClientRect();
    if (`${r.left},${r.top}` !== open.at) close();
  };
  window.addEventListener('scroll', moved, true);
  window.addEventListener('resize', close);

  // True while the operator is on this list, so a refresh doesn't change it under them.
  window.pickBusy = sel => {
    const p = picks.get(sel);
    return !!p && (open === p || document.activeElement === p.btn);
  };

  document.body.append(list);
  document.querySelectorAll('select').forEach(enhance);
  // The timeline builds its rows, lists included, as it goes.
  new MutationObserver(records => {
    for (const r of records) for (const n of r.addedNodes) {
      if (n.nodeType !== Node.ELEMENT_NODE) continue;
      if (n.tagName === 'SELECT') enhance(n);
      else n.querySelectorAll('select').forEach(enhance);
    }
    if (open && !open.btn.isConnected) close();
  }).observe(document.body, { childList: true, subtree: true });
})();
