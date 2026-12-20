// Local-only, stored ZIP entries. The exact reviewed UTF-8 bytes are saved.
(() => {
  const el = id => document.getElementById(id);
  const status = text => { el('reportStatus').textContent = text; };
  function archive(text) {
    const utf8 = new TextEncoder();
    const files = [['report.json', utf8.encode(text)]];
    if (attachment) files.push(['screenshot.png', attachment]);
    let offset = 0, size = 0;
    const contents = [], directory = [];
    const word = n => [n & 255, (n >>> 8) & 255];
    const dword = n => [...word(n), ...word(n >>> 16)];
    for (const [filename, data] of files) {
      const name = utf8.encode(filename);
      let crc = -1;
      for (const b of data) {
        crc = (crc >>> 8) ^ crcTable[(crc ^ b) & 255];
      }
      const fields = [...word(20), ...word(0), ...word(0), ...word(0), ...word(33),
        ...dword(~crc), ...dword(data.length), ...dword(data.length), ...word(name.length), ...word(0)];
      const local = new Uint8Array([...dword(0x04034b50), ...fields, ...name]);
      const entry = new Uint8Array([...dword(0x02014b50), ...word(20), ...fields, ...Array(10).fill(0), ...dword(offset), ...name]);
      contents.push(local, data);
      directory.push(entry);
      offset += local.length + data.length;
      size += entry.length;
    }
    const end = new Uint8Array([...dword(0x06054b50), ...dword(0), ...word(files.length), ...word(files.length),
      ...dword(size), ...dword(offset), ...word(0)]);
    return new Blob([...contents, ...directory, end], {type:'application/zip'});
  }
  const crcTable = Uint32Array.from({length:256}, (_, n) => {
    for (let i=0; i<8; i++) n = (n >>> 1) ^ (n & 1 ? 0xedb88320 : 0);
    return n;
  });
  let attachment = null, generation = 0;
  function removeImage() {
    generation++;
    attachment = null;
    const img = el('reportImage');
    if (img.src) URL.revokeObjectURL(img.src);
    img.removeAttribute('src');
    img.hidden = el('reportRemove').hidden = true;
    clear();
  }
  async function paste(event) {
    const file = [...event.clipboardData.files].find(f => ['image/png','image/jpeg'].includes(f.type));
    if (!file) return;
    event.preventDefault();
    removeImage();
    const id = generation;
    if (file.size > 8*1024*1024) return status('Choose a screenshot under 8 MiB.');
    try {
      const image = await createImageBitmap(file);
      const canvas = document.createElement('canvas');
      try {
        if (image.width * image.height > 9000000) throw Error();
        canvas.width = image.width; canvas.height = image.height;
        canvas.getContext('2d').drawImage(image,0,0);
      } finally { image.close(); }
      const blob = await new Promise(resolve => canvas.toBlob(resolve,'image/png'));
      const bytes = new Uint8Array(await blob.arrayBuffer());
      if (generation !== id) return;
      clear();
      attachment = bytes;
      el('reportImage').src = URL.createObjectURL(blob);
      el('reportImage').hidden = el('reportRemove').hidden = false;
    } catch { if (id === generation) status('Use a valid PNG or JPEG up to 9 megapixels.'); }
  }
  const labels = ['Blind on:', 'Blind applied:', 'Blind off:', 'Clip loaded:', 'Blackout: Watchdog timeout', 'Blackout', 'LASER ON refused', 'ARMED ('];
  function recent() {
    return [...logRows.values()].slice(-64).map(({ev}) => ({
      time: ev.unix_ms, source: ev.source, kind: ev.kind, count: ev.count,
      action: ev.message === "LASER ON" ? "laser_on" : labels.find(label => ev.message.startsWith(label)) || ev.kind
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
    el('reportNote').onpaste = paste;
    el('reportRemove').onclick = removeImage;
    el('reportCancel').onclick = () => {
      removeImage(); el('reportNote').value = ''; el('reportForm').open = false;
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
