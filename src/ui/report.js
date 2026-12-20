// Local-only, single stored ZIP entry. The exact reviewed UTF-8 bytes are saved.
(() => {
  const el = id => document.getElementById(id);
  const status = text => { el('reportStatus').textContent = text; };
  function archive(text) {
    const utf8 = new TextEncoder();
    const data = utf8.encode(text), name = utf8.encode('report.json');
    let crc = -1;
    for (const b of data) {
      crc ^= b;
      for (let n = 0; n < 8; n++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
    const word = n => [n & 255, (n >>> 8) & 255];
    const dword = n => [...word(n), ...word(n >>> 16)];
    const fields = [...word(20), ...word(0), ...word(0), ...word(0), ...word(33),
      ...dword(~crc), ...dword(data.length), ...dword(data.length), ...word(name.length), ...word(0)];
    const local = new Uint8Array([...dword(0x04034b50), ...fields, ...name]);
    const directory = new Uint8Array([...dword(0x02014b50), ...word(20), ...fields, ...Array(14).fill(0), ...name]);
    const end = new Uint8Array([...dword(0x06054b50), ...dword(0), ...word(1), ...word(1),
      ...dword(directory.length), ...dword(local.length + data.length), ...word(0)]);
    return new Blob([local, data, directory, end], {type:'application/zip'});
  }
  const labels = ['Blind on:', 'Blind applied:', 'Blind off:', 'Clip loaded:', 'Watchdog timeout', 'BLACKOUT', 'LASER ON', 'ARMED'];
  function recent() {
    return [...logRows.values()].slice(-64).map(({ev}) => ({
      time: ev.unix_ms, source: ev.source, kind: ev.kind, count: ev.count,
      action: labels.find(label => ev.message.startsWith(label)) || ev.kind
    }));
  }
  function clear() {
    el('reportPreview').textContent = '';
    el('reportSave').hidden = el('reportPreview').hidden = true;
    status('');
  }
  async function setup() {
    const response = await fetch('/api/support');
    if (!response.ok) return;
    const {previous, session_start_ms, ...build} = await response.json();
    el('support').hidden = false;
    el('buildId').textContent = ['Laser Live', build.candidate, build.revision, build.os, build.arch].join(' · ');
    el('copyBuild').onclick = async () => {
      try { await navigator.clipboard.writeText(el('buildId').textContent); status('Build information copied.'); }
      catch { status('Clipboard unavailable. Select the build text above.'); }
    };
    el('previousExit').textContent = previous ?
      (previous.exit === 0 ? 'Normal shutdown' : 'Abnormal exit ' + previous.exit) +
      (previous.unix_time ? ' · ' + new Date(previous.unix_time * 1000).toLocaleString() : '') :
      'No previous exit record available.';
    el('reportForm').oninput = clear;
    el('reportCancel').onclick = () => {
      clear(); el('reportNote').value = ''; el('reportForm').open = false;
    };
    el('reportReview').onclick = () => {
      clear();
      const when = el('reportWhen').value;
      const evidence = when === 'previous' ? {...(previous || {missing:'Previous exit record unavailable'})} :
        {session_start_ms, output:state?.output_state, heartbeat_age_ms:state?.heartbeat_age_ms,
         blind:!!state?.blind, recent_event_labels:recent()};
      if (!el('reportEvents').checked) delete evidence.recent_event_labels;
      const report = {collected_at:new Date().toISOString(), reporting_build:build, when,
        activity:el('reportActivity').value, description:el('reportNote').value, evidence};
      el('reportPreview').textContent = JSON.stringify(report, null, 2);
      el('reportPreview').hidden = el('reportSave').hidden = false;
    };
    el('reportSave').onclick = () => {
      try {
        const a = document.createElement('a');
        a.href = URL.createObjectURL(archive(el('reportPreview').textContent));
        a.download = 'LaserLive-RC2-Report-' + new Date().toISOString().replace(/[:.]/g,'-') + '.zip';
        document.body.appendChild(a); a.click(); a.remove();
        setTimeout(() => URL.revokeObjectURL(a.href), 60000);
        status('Download requested. Check your downloads for the ZIP.');
      } catch { status('Could not create the ZIP. Copy the reviewed text instead.'); }
    };
  }
  setup().catch(() => status('Support information unavailable.'));
})();
