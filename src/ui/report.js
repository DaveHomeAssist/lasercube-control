// Flight recorder client: bounded, nonblocking telemetry plus Diagnostics
// and /report recovery actions. Never arms. Never issues operational commands
// from the recovery page. Space in text fields still types.
(function () {
  const QUEUE_CAP = 32;
  const queue = [];
  let sending = false;
  let shot = null;
  let shotGen = 0;
  let approvedGen = 0;
  let captureStream = null;
  let draftToken = null;
  let draftSnapshot = null;
  let selectedIncident = null;
  let historyRows = [];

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

  function enqueue(kind, message, source, extra) {
    if (queue.length >= QUEUE_CAP) queue.shift();
    const last = queue[queue.length - 1];
    if (kind !== 'slider' && last && last.kind === kind && last.message === message) return;
    const item = Object.assign({
      kind: kind,
      message: String(message || '').slice(0, 500),
      source: source || 'ui',
    }, extra || {});
    queue.push(item);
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

  function resetShotConsent() {
    approvedGen = 0;
    const box = $('reportShotApproved');
    if (box) box.checked = false;
    const approve = $('btnApproveShot');
    if (approve) approve.hidden = !shot;
  }

  function stopCaptureTracks() {
    const stream = captureStream;
    captureStream = null;
    if (!stream) return;
    try {
      stream.getTracks().forEach((t) => { try { t.stop(); } catch (_) {} });
    } catch (_) {}
  }

  function clearShot() {
    shot = null;
    shotGen += 1;
    resetShotConsent();
    const preview = $('reportShot');
    if (preview) {
      preview.hidden = true;
      preview.removeAttribute('src');
    }
  }

  function composerBody() {
    const approved = $('reportShotApproved') && $('reportShotApproved').checked && shot && approvedGen === shotGen;
    const body = {
      title: ($('reportTitle') && $('reportTitle').value) || 'Bug report',
      description: ($('reportDesc') && $('reportDesc').value) || '',
      expected: ($('reportExpected') && $('reportExpected').value) || '',
      frequency: ($('reportFrequency') && $('reportFrequency').value) || '',
      impact: ($('reportImpact') && $('reportImpact').value) || 'minor',
      snapshot_token: draftToken,
      screenshot_approved: !!approved,
    };
    if (shot && approved) {
      body.screenshot_b64 = shot.split(',')[1] || shot;
      body.screenshot_mime = 'image/png';
    }
    return body;
  }

  function downloadJson(name, obj) {
    const blob = new Blob([JSON.stringify(obj, null, 2)], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }

  function formatIncident(inc) {
    const d = new Date(inc.frozen_at_unix_ms || 0);
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    const ss = String(d.getSeconds()).padStart(2, '0');
    const label = inc.reason || inc.category || 'fault';
    return hh + ':' + mm + ':' + ss + '  ' + label + '  x ' + (inc.occurrence_count || 1);
  }

  async function refreshIncidents() {
    const list = $('incidentList');
    if (!list) return;
    try {
      const s = await (await fetch('/api/flight')).json();
      const stat = $('flightStat');
      if (stat) {
        stat.textContent = (s.samples || 0) + ' samples · ' + (s.fault_snapshots || 0) + ' fault snapshots · alias ' + (s.host_alias || '');
      }
      const storage = $('storageStat');
      if (storage && s.storage) {
        const mb = ((s.storage.bytes || 0) / (1024 * 1024)).toFixed(2);
        storage.textContent = (s.storage.count || 0) + ' / ' + (s.storage.max_reports || 50) + ' reports · ' + mb + ' / 50 MB';
      }
      const build = $('buildMeta');
      if (build) build.textContent = 'Build ' + (s.app_version || '') + ' · ' + (s.build_sha || '') + ' · ' + (s.platform || '');
      list.textContent = '';
      const incidents = s.incidents || [];
      if (!incidents.length) {
        const li = document.createElement('li');
        li.textContent = 'No automatic fault snapshots yet.';
        list.appendChild(li);
        return;
      }
      incidents.slice().reverse().forEach((inc) => {
        const li = document.createElement('li');
        li.dataset.id = inc.id;
        li.textContent = formatIncident(inc) + '  ' + inc.id;
        li.onclick = () => {
          selectedIncident = inc.id;
          Array.from(list.children).forEach((n) => n.classList.toggle('selected', n.dataset.id === inc.id));
        };
        list.appendChild(li);
      });
    } catch (_) {}
  }

  async function refreshHistory() {
    const list = $('reportList');
    if (!list) return;
    try {
      historyRows = await (await fetch('/api/reports')).json();
      renderHistory();
      await refreshIncidents();
    } catch (e) {
      setNote('Could not load report history.');
    }
  }

  function renderHistory() {
    const list = $('reportList');
    if (!list) return;
    const q = (($('reportSearch') && $('reportSearch').value) || '').toLowerCase();
    list.textContent = '';
    const rows = historyRows.filter((r) => !q || String(r.title || '').toLowerCase().includes(q) || String(r.id || '').toLowerCase().includes(q));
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
      title.style.cursor = 'pointer';
      title.onclick = () => showDetail(r.id);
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
      const exp = document.createElement('button');
      exp.type = 'button';
      exp.textContent = 'Export JSON';
      exp.onclick = () => exportSaved(r.id);
      const del = document.createElement('button');
      del.type = 'button';
      del.textContent = 'Delete';
      del.onclick = () => post('/api/reports/' + encodeURIComponent(r.id) + '/delete', {}).then(refreshHistory).catch((e) => setNote(e.message));
      actions.append(pin, sent, copy, exp, del);
      li.append(title, meta, actions);
      list.appendChild(li);
    });
  }

  async function showDetail(id) {
    try {
      const report = await (await fetch('/api/reports/' + encodeURIComponent(id))).json();
      const el = $('reportDetail');
      if (el) {
        el.hidden = false;
        el.textContent = JSON.stringify(report, null, 2);
      }
    } catch (e) {
      setNote(e.message);
    }
  }

  async function exportSaved(id) {
    try {
      const report = await (await fetch('/api/reports/' + encodeURIComponent(id))).json();
      downloadJson(id + '.json', report);
      setNote('Exported ' + id);
    } catch (e) {
      setNote(e.message);
    }
  }

  async function copySupport(id) {
    try {
      const data = await (await fetch('/api/reports/' + encodeURIComponent(id) + '/support')).json();
      const text = data.text || '';
      const preview = $('supportPreview');
      if (preview) preview.textContent = text;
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

  async function refreshPreview() {
    if (!draftToken) return;
    try {
      const data = await post('/api/report/preview', composerBody());
      const preview = $('supportPreview');
      if (preview) preview.textContent = data.text || '';
    } catch (_) {}
  }

  async function openComposer(forceNew) {
    if (draftToken && !forceNew) {
      refreshPreview();
      return draftToken;
    }
    const body = selectedIncident && forceNew === 'incident'
      ? { fault_snapshot_id: selectedIncident }
      : { reason: 'operator report', trigger: 'operator' };
    const data = await post('/api/flight/draft', body);
    draftToken = data.token;
    draftSnapshot = data.snapshot || null;
    refreshPreview();
    return draftToken;
  }

  async function captureShot() {
    resetShotConsent();
    shot = null;
    shotGen += 1;
    let stream = null;
    try {
      if (navigator.mediaDevices && navigator.mediaDevices.getDisplayMedia) {
        stream = await navigator.mediaDevices.getDisplayMedia({ video: true });
        captureStream = stream;
        const track = stream.getVideoTracks()[0];
        if (typeof ImageCapture !== 'function') throw new Error('ImageCapture unavailable');
        const image = new ImageCapture(track);
        const bitmap = await image.grabFrame();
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
    } finally {
      stopCaptureTracks();
      if (stream) {
        try { stream.getTracks().forEach((t) => { try { t.stop(); } catch (_) {} }); } catch (_) {}
      }
    }
    const preview = $('reportShot');
    if (preview && shot) {
      preview.hidden = false;
      preview.src = shot;
    } else if (preview) {
      preview.hidden = true;
    }
    resetShotConsent();
    setNote(shot ? 'Preview the screenshot, then approve it to attach.' : 'Screenshot capture was cancelled.');
    refreshPreview();
  }

  async function saveReport() {
    if (!draftToken) await openComposer(true);
    const body = composerBody();
    try {
      const saved = await post('/api/report', body);
      setNote('Saved ' + saved.id);
      enqueue('action', 'saved report ' + saved.id, 'ui');
      draftToken = null;
      draftSnapshot = null;
      clearShot();
      refreshHistory();
    } catch (e) {
      setNote(e.message + ' Draft kept. Use Export JSON so the report is not lost.');
    }
  }

  async function exportDraft() {
    const body = composerBody();
    downloadJson('ll-bug-draft.json', {
      draft: body,
      snapshot_token: draftToken,
      snapshot: draftSnapshot,
      note: 'Unsaved local draft. Nothing was uploaded.',
    });
    setNote('Exported the unsaved draft as JSON.');
  }

  async function savePhysical() {
    const source = ($('physSource') && $('physSource').value) || 'operator';
    const observation = ($('physObs') && $('physObs').value) || 'not_recorded';
    const note = ($('physNote') && $('physNote').value) || '';
    try {
      const p = await post('/api/flight/physical', { source: source, observation: observation, note: note });
      const el = $('physRead');
      if (el) {
        el.textContent = p.source + ' · ' + p.observation + (p.note ? ' · ' + p.note : '') + ' · age ' + (p.age_ms == null ? 'unknown' : p.age_ms + ' ms') + (p.stale ? ' · stale' : '');
      }
    } catch (e) {
      setNote(e.message);
    }
  }

  function bindSliders() {
    document.querySelectorAll('input[type="range"]').forEach((el) => {
      const send = () => enqueue('slider', el.id, 'ui', { control: el.id, value: Number(el.value) });
      el.addEventListener('pointerdown', send);
      el.addEventListener('input', send);
      el.addEventListener('change', send);
    });
  }

  function bind() {
    if ($('btnSaveReport')) $('btnSaveReport').onclick = () => saveReport();
    if ($('btnCaptureShot')) $('btnCaptureShot').onclick = captureShot;
    if ($('btnRemoveShot')) $('btnRemoveShot').onclick = () => { clearShot(); setNote('Screenshot removed.'); refreshPreview(); };
    if ($('btnApproveShot')) $('btnApproveShot').onclick = () => {
      if (!shot) return;
      approvedGen = shotGen;
      if ($('reportShotApproved')) $('reportShotApproved').checked = true;
      setNote('Screenshot approved. It will attach when you save the report.');
    };
    if ($('reportShotApproved')) {
      $('reportShotApproved').onchange = () => {
        if ($('reportShotApproved').checked && shot) approvedGen = shotGen;
        else approvedGen = 0;
      };
    }
    if ($('btnPhys')) $('btnPhys').onclick = savePhysical;
    if ($('btnReportRefresh')) $('btnReportRefresh').onclick = refreshHistory;
    if ($('btnExportDraft')) $('btnExportDraft').onclick = exportDraft;
    if ($('btnCaptureCurrent')) $('btnCaptureCurrent').onclick = () => { selectedIncident = null; openComposer(true).catch((e) => setNote(e.message)); };
    if ($('btnReportIncident')) $('btnReportIncident').onclick = () => {
      if (!selectedIncident) { setNote('Select an incident first.'); return; }
      openComposer('incident').catch((e) => setNote(e.message));
    };
    if ($('reportSearch')) $('reportSearch').oninput = renderHistory;
    ['reportTitle', 'reportDesc', 'reportExpected', 'reportFrequency', 'reportImpact'].forEach((id) => {
      if ($(id)) $(id).addEventListener('input', refreshPreview);
      if ($(id)) $(id).addEventListener('change', refreshPreview);
    });
    bindSliders();
    refreshHistory();
    if (document.body && document.body.classList.contains('report-page')) {
      openComposer(true).catch(() => {});
    }
    const drawer = document.getElementById('diagDrawer');
    if (drawer) {
      const obs = new MutationObserver(() => {
        if (!drawer.hidden) openComposer(false).catch(() => {});
      });
      obs.observe(drawer, { attributes: true, attributeFilter: ['hidden'] });
    }
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
  else bind();
})();
