// Pop-up menus: the Layout menu and each panel's menu (menu system spec S2).
//
// Arrows move, Enter activates, Tab and a click elsewhere close. Space is
// Blackout here as everywhere, and Esc is Blackout and also closes the menu.
// A menu never lies over Arm, Laser on, Disarm or Blackout.
(function () {
  'use strict';
  let box = null, back = null, owner = null;
  const items = () => [...box.querySelectorAll('button:not(:disabled)')];

  function close(refocus) {
    if (!box) return;
    box.remove();
    box = null;
    if (owner) owner.setAttribute('aria-expanded', 'false');
    if (refocus && back && back.isConnected) back.focus({ preventScroll: true });
    owner = back = null;
  }

  // Room for the menu: right of, left of, or above the output bar.
  function place(x, y) {
    const w = box.offsetWidth, gap = 6;
    const bar = document.querySelector('.rack .dock').getBoundingClientRect();
    let left = Math.max(gap, Math.min(x, innerWidth - w - gap));
    let bottom = innerHeight - gap;
    if (bar.width && left < bar.right && left + w > bar.left) bottom = bar.top - gap;
    const h = Math.min(box.scrollHeight + 2, bottom - gap);
    box.style.left = `${left}px`;
    box.style.maxHeight = `${h}px`;
    box.style.top = `${Math.max(gap, Math.min(y, bottom - h))}px`;
  }

  // Items: { label, run, checked, disabled, icon, note }, 0 for a line.
  // Checked true or false draws a check column; undefined does not.
  function open(anchor, list, at) {
    const again = owner === anchor && box;
    close();
    if (again) return;
    owner = anchor;
    back = document.activeElement;
    box = document.createElement('div');
    box.className = 'lc-menu';
    box.setAttribute('role', 'menu');
    box.setAttribute('aria-label', anchor.getAttribute('aria-label') || anchor.textContent.trim());
    for (const it of list) {
      if (!it) { const hr = document.createElement('hr'); hr.setAttribute('role', 'separator'); box.append(hr); continue; }
      const b = document.createElement('button');
      b.type = 'button';
      b.tabIndex = -1;
      b.disabled = !!it.disabled;
      b.setAttribute('role', it.checked === undefined ? 'menuitem' : 'menuitemcheckbox');
      if (it.checked !== undefined) b.setAttribute('aria-checked', String(!!it.checked));
      if (it.id) b.dataset.item = it.id;
      const tick = document.createElement('i'), name = document.createElement('span'), note = document.createElement('small');
      name.textContent = it.label;
      note.textContent = it.note || '';
      b.append(tick, name, note);
      b.onclick = () => { close(true); it.run(); };
      box.append(b);
    }
    document.body.append(box);
    anchor.setAttribute('aria-expanded', 'true');
    const r = anchor.getBoundingClientRect();
    place(at ? at.x : r.right - box.offsetWidth, at ? at.y : r.bottom + 4);
    const first = items()[0];
    if (first) first.focus({ preventScroll: true });
  }

  window.addEventListener('keydown', e => {
    if (!box) return;
    if (e.key === 'Escape') { close(true); return; } // and Blackout, from the console's own handler
    const all = items(), i = all.indexOf(document.activeElement);
    const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: all.length - 1 }[e.key];
    if (to !== undefined && all.length) { e.preventDefault(); e.stopPropagation(); all[(to + all.length) % all.length].focus(); }
    else if (e.key === 'Tab') close(true);
    else if (e.key.length === 1 && e.key !== ' ' && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault(); e.stopPropagation(); // a letter finds an item, never a shortcut
      const k = e.key.toLowerCase(), order = all.slice(i + 1).concat(all.slice(0, i + 1));
      const hit = order.find(b => b.children[1].textContent.toLowerCase().startsWith(k));
      if (hit) hit.focus();
    }
  }, true);
  window.addEventListener('pointerdown', e => { if (box && !box.contains(e.target) && !(owner && owner.contains(e.target))) close(); }, true);
  window.addEventListener('resize', () => close());
  window.addEventListener('blur', () => close());
  window.LCMenu = { open, close: () => close(true), get isOpen() { return !!box; } };
})();
