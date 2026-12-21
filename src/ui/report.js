// Flight recorder client: bounded, nonblocking telemetry plus Diagnostics
// and /report recovery actions. Never arms. Space in text fields still types.
(function () {
  const QUEUE_CAP = 32;
  const queue = [];
  let sending = false;
  let shot = null;

  function post(url, body) {
    return fetch(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body || {}),
    }).then(async (res) => {
      const text = await res.text();
      let json = null;
      try { json = JSON.parse(text); } catch (_) {}
      if (!res.ok) throw new Error((json && json.error) || text || String(res.status));
      return json;
    });
  }

  function enqueue(kind, message, source) {
    if (queue.length >= QUEUE_CAP) queue.shift();
    const last = queue[queue.length - 1];
    if (last && last.kind === kind && last.message === message) return;
    queue.push({ kind: kind, message: String(message || '').slice(0, 500), source: source || 'ui' });
    pump();
  }

  function pump() {
    if (sending || !queue.length) return;
    sending = true;
    const item = queue.shift();
    const ctrl = typeof AbortController === 'function' ? new AbortController() : null;
    const timer = setTimeout(() => { if (ctrl) ctrl.abort(); }, 800);
    fetch('/api/flight/event', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(item),
      signal: ctrl ? ctrl.signal : undefined,
    }).catch(() => {}).finally(() => {
      clearTimeout(timer);
      sending = false;
      pump();
    });
  }

  window.lcFlight = { enqueue: enqueue, post: post };

  window.addEventListener('error', (e) => {
    enqueue('error', (e && e.message) || 'window error', 'ui');
  });
  window.addEventListener('unhandledrejection', (e) => {
    const reason = e && e.reason;
    enqueue('error', (reason && reason.message) || String(reason || 'unhandled rejection'), 'ui');
  });

  const rawFetch = window.fetch.bind(window);
  window.fetch = function (input, init) {
    const url = typeof input === 'string' ? input : (input && input.url) || '';
    return rawFetch(input, init).then((res) => {
      if (url.indexOf('/api/') === 0 && !res.ok && url.indexOf('/api/flight/event') !== 0) {
        enqueue('error', url + ' ' + res.status, 'ui');
      }
      return res;
    }).catch((err) => {
      if (url.indexOf('/api/') === 0 && url.indexOf('/api/flight/event') !== 0) {
        enqueue('error', url + ' failed', 'ui');
      }
      throw err;
    });
  };

  function $(id) { return document.getElementById(id); }

  function setNote(text) {
    const el = $('reportNote');
    if (el) el.textContent = text || '';
  }

  async function refreshHistory() {
    const list = $('reportList');
    if (!list) return;
    try {
      const rows = await (await fetch('/api/reports')).json();
      list.textContent = '';
      if (!rows.length) {
        const li = document.createElement('li');
        li.textContent = 'No saved reports yet.';
        list.appendChild(li);
        return;
      }
      rows.slice().reverse().forEach((r) => {
        const li = document.createElement('li');
        const title = document.createElement('div');
        title.textContent = r.title || r.id;
        const meta = document.createElement('div');
        meta.className = 'report-meta';
        meta.textContent = r.id + (r.pinned ? ' · pinned' : '') + (r.sent ? ' · sent' : '');
        const actions = document.createElement('div');
        actions.className = 'report-actions';
        const pin = document.createElement('button');
        pin.type = 'button';
        pin.textContent = r.pinned ? 'Unpin' : 'Pin';
        pin.onclick = () => post('/api/reports/' + encodeURIComponent(r.id) + '/pin', { pinned: !r.pinned }).then(refreshHistory).catch((e) => setNote(e.message));
        const sent = document.createElement('button');
        sent.type = 'button';
        sent.textContent = r.sent ? 'Unmark sent' : 'Mark as sent';
        sent.onclick = () => post('/api/reports/' + encodeURIComponent(r.id) + '/sent', { sent: !r.sent }).then(refreshHistory).catch((e) => setNote(e.message));
        const copy = document.createElement('button');
        copy.type = 'button';
        copy.textContent = 'Copy for Support';
        copy.onclick = () => copySupport(r.id);
        actions.append(pin, sent, copy);
        li.append(title, meta, actions);
        list.appendChild(li);
      });
    } catch (e) {
      setNote('Could not load report history.');
    }
  }

  async function copySupport(id) {
    try {
      const data = await (await fetch('/api/reports/' + encodeURIComponent(id) + '/support')).json();
      const text = data.text || '';
      try {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          await navigator.clipboard.writeText(text);
          setNote('Copied support summary.');
          return;
        }
      } catch (_) {}
      const box = $('reportFallback');
      if (box) {
        box.hidden = false;
        box.value = text;
        box.focus();
        box.select();
        try { document.execCommand('copy'); setNote('Copied support summary with the fallback.'); }
        catch (_) { setNote('Clipboard is restricted. Select the summary and copy it yourself.'); }
      }
    } catch (e) {
      setNote(e.message);
    }
  }

  async function captureShot() {
    const preview = $('reportShot');
    try {
      if (navigator.mediaDevices && navigator.mediaDevices.getDisplayMedia) {
        const stream = await navigator.mediaDevices.getDisplayMedia({ video: true });
        const track = stream.getVideoTracks()[0];
        const image = new ImageCapture(track);
        const bitmap = await image.grabFrame();
        track.stop();
        const canvas = document.createElement('canvas');
        canvas.width = bitmap.width;
        canvas.height = bitmap.height;
        canvas.getContext('2d').drawImage(bitmap, 0, 0);
        shot = canvas.toDataURL('image/png');
      } else {
        const canvas = document.getElementById('scope') || document.createElement('canvas');
        shot = canvas.toDataURL ? canvas.toDataURL('image/png') : null;
      }
    } catch (_) {
      const canvas = document.getElementById('scope');
      shot = canvas && canvas.toDataURL ? canvas.toDataURL('image/png') : null;
    }
    if (preview && shot) {
      preview.hidden = false;
      preview.src = shot;
    }
    const approve = $('btnApproveShot');
    if (approve) approve.hidden = !shot;
    setNote(shot ? 'Preview the screenshot, then approve it to attach.' : 'Screenshot capture was cancelled.');
  }

  async function saveReport(useFault) {
    const title = ($('reportTitle') && $('reportTitle').value) || 'Bug report';
    const description = ($('reportDesc') && $('reportDesc').value) || '';
    const include = $('reportIncludeShow') && $('reportIncludeShow').checked;
    const approved = $('reportShotApproved') && $('reportShotApproved').checked;
    const body = {
      title: title,
      description: description,
      include_show_payloads: !!include,
      use_fault_snapshot: !!useFault,
      screenshot_approved: !!(shot && approved),
    };
    if (shot && approved) {
      body.screenshot_b64 = shot.split(',')[1] || shot;
      body.screenshot_mime = 'image/png';
    }
    try {
      const saved = await post('/api/report', body);
      setNote('Saved ' + saved.id);
      enqueue('action', 'saved report ' + saved.id, 'ui');
      refreshHistory();
    } catch (e) {
      setNote(e.message);
    }
  }

  async function savePhysical() {
    const source = ($('physSource') && $('physSource').value) || 'operator';
    const observation = ($('physObs') && $('physObs').value) || '';
    try {
      const p = await post('/api/flight/physical', { source: source, observation: observation });
      const el = $('physRead');
      if (el) el.textContent = p.source + ' · ' + p.observation + ' · age ' + (p.age_ms == null ? 'unknown' : p.age_ms + ' ms') + (p.stale ? ' · stale' : '');
    } catch (e) {
      setNote(e.message);
    }
  }

  function bind() {
    if ($('btnSaveReport')) $('btnSaveReport').onclick = () => saveReport(false);
    if ($('btnSaveFault')) $('btnSaveFault').onclick = () => saveReport(true);
    if ($('btnCaptureShot')) $('btnCaptureShot').onclick = captureShot;
    if ($('btnApproveShot')) $('btnApproveShot').onclick = () => {
      if ($('reportShotApproved')) $('reportShotApproved').checked = true;
      setNote('Screenshot approved. It will attach when you save the report.');
    };
    if ($('btnPhys')) $('btnPhys').onclick = savePhysical;
    if ($('btnReportRefresh')) $('btnReportRefresh').onclick = refreshHistory;
    if ($('btnReportBlackout')) $('btnReportBlackout').onclick = () => post('/api/blackout', {}).catch(() => {});
    refreshHistory();
    fetch('/api/flight').then((r) => r.json()).then((s) => {
      const el = $('flightStat');
      if (el) el.textContent = (s.samples || 0) + ' samples · ' + (s.fault_snapshots || 0) + ' fault snapshots · alias ' + (s.host_alias || '');
    }).catch(() => {});
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
  else bind();

  // Recovery page: Esc still blackouts. Space blackouts unless typing.
  if (document.body && document.body.classList.contains('report-page')) {
    window.addEventListener('keydown', (e) => {
      const tag = (document.activeElement && document.activeElement.tagName) || '';
      const typing = tag === 'TEXTAREA' || tag === 'INPUT';
      const isEsc = e.key === 'Escape' || e.key === 'Esc';
      const isSpace = e.key === ' ' || e.code === 'Space';
      if (isEsc || (isSpace && !typing)) {
        e.preventDefault();
        post('/api/blackout', {}).catch(() => {});
      }
    }, true);
  }
})();
