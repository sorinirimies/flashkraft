// FlashKraft web — selection, confirmation and live progress.
// Everything user/device-derived is inserted with textContent, never innerHTML.
(() => {
  'use strict';
  const meta = (n) => document.querySelector(`meta[name="${n}"]`)?.content || '';
  const token = meta('flashkraft-token');
  const enabled = meta('flashkraft-flash') === 'on';
  if (!enabled) document.documentElement.classList.add('noflash');
  const selected = new Set();
  let dismissedFinished = false;
  let lastStatus = null;

  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };

  // ---- root ---------------------------------------------------------------
  const root = document.getElementById('flash-root');
  if (!root) return;
  const bar = el('div', 'flash-bar');
  const panel = el('section', 'flash-panel');
  panel.hidden = true;
  root.append(bar, panel);

  const dlg = el('dialog', 'flash-dialog');
  document.body.append(dlg);

  // ---- selection ----------------------------------------------------------
  const picks = () => [...document.querySelectorAll('input.pick')];
  const imagePath = () => document.querySelector('[data-image]')?.dataset.image || '';

  function syncBoxes() {
    // The live table is re-rendered by the server: re-apply what the user ticked.
    const present = new Set();
    for (const b of picks()) {
      present.add(b.value);
      if (b.checked !== selected.has(b.value)) b.checked = selected.has(b.value);
    }
    for (const v of [...selected]) if (!present.has(v)) selected.delete(v); // unplugged
    renderBar();
  }

  document.addEventListener('change', (e) => {
    const t = e.target;
    if (!(t instanceof HTMLInputElement) || !t.classList.contains('pick')) return;
    if (t.checked) selected.add(t.value); else selected.delete(t.value);
    renderBar();
  });

  function renderBar() {
    bar.replaceChildren();
    const running = lastStatus?.running;
    if (!enabled) {
      bar.append(el('span', 'dim', 'Flashing is disabled on this server (read-only, or not bound to loopback).'));
      return;
    }
    const pick = el('button', 'ghost', '📂 Choose image…');
    pick.addEventListener('click', () => openBrowser(imageInput()?.value || ''));
    const fromUrl = el('button', 'ghost', '⬇ From URL…');
    fromUrl.disabled = !!lastDownload?.running;
    fromUrl.addEventListener('click', urlDialog);
    const toolsBtn = el('button', 'ghost', '🧰 Drive tools…');
    toolsBtn.disabled = !!running || !!lastTool?.running;
    toolsBtn.addEventListener('click', () => toolsDialog());
    bar.append(pick, fromUrl, toolsBtn);
    const n = selected.size;
    const btn = el('button', 'flash-go', n ? `⚡ Flash ${n} drive${n > 1 ? 's' : ''}` : '⚡ Flash');
    btn.disabled = !n || !imagePath() || running || !!lastTool?.running;
    btn.addEventListener('click', confirmDialog);
    bar.append(btn);
    bar.append(el('span', 'dim', !imagePath()
      ? 'Enter an image path, then tick the drives to write.'
      : running ? 'A flash is running.' : n ? 'Selected drives will be erased.' : 'Tick one or more drives.'));
  }

  // ---- file browser -------------------------------------------------------
  const imageInput = () =>
    document.querySelector('input[name="image"]') || document.querySelector('.filters input[type="text"]');

  const fmtSize = (b) => (b >= 1 << 30 ? `${(b / (1 << 30)).toFixed(1)} GB` : `${(b / (1 << 20)).toFixed(0)} MB`);

  async function openBrowser(start) {
    const dir = start && /[\\/]/.test(start) ? start.replace(/[\\/][^\\/]*$/, '') || '/' : '';
    if (!dlg.open) dlg.showModal();
    await browse(dir, true);
  }

  async function browse(path, first) {
    dlg.replaceChildren(el('p', 'dim', 'Loading…'));
    let data;
    try {
      const res = await fetch(`/api/browse?path=${encodeURIComponent(path)}`, { headers: { 'x-flashkraft-token': token } });
      data = await res.json();
      if (!res.ok) throw new Error(data.error || `request failed (${res.status})`);
    } catch (e) {
      if (first) return browse('', false); // start dir vanished: fall back to the default
      dlg.replaceChildren(el('h3', '', 'Cannot browse'), el('p', 'flash-err', String(e.message || e)));
      const close = el('button', 'ghost', 'Close');
      close.addEventListener('click', () => dlg.close());
      dlg.append(el('div', 'flash-actions'));
      dlg.lastChild.append(close);
      return;
    }
    dlg.replaceChildren();
    dlg.className = 'flash-dialog browse';
    dlg.append(el('h3', '', 'Choose an image'));
    dlg.append(el('p', 'dim browse-path', data.path));
    const list = el('ul', 'browse-list');
    if (data.parent) {
      const up = el('li', 'dir', '⬆  ..');
      up.addEventListener('click', () => browse(data.parent, false));
      list.append(up);
    }
    for (const e of data.entries) {
      const li = el('li', e.kind);
      li.append(el('span', '', `${e.kind === 'dir' ? '📁' : '💿'}  ${e.name}`));
      if (e.kind === 'image') li.append(el('span', 'dim', fmtSize(e.size)));
      li.addEventListener('click', () => {
        const full = data.path.replace(/\/$/, '') + '/' + e.name;
        if (e.kind === 'dir') browse(full, false); else chooseImage(full);
      });
      list.append(li);
    }
    if (!data.entries.length) list.append(el('li', 'dim', 'No folders or disk images here.'));
    if (data.truncated) list.append(el('li', 'dim', 'List truncated…'));
    const close = el('button', 'ghost', 'Cancel');
    close.addEventListener('click', () => dlg.close());
    const row = el('div', 'flash-actions');
    row.append(close);
    dlg.append(list, row);
  }

  function chooseImage(path) {
    if (dlg.open) dlg.close();
    const input = imageInput();
    if (!input) return;
    input.value = path;
    selected.clear();
    // Live mode listens for `change`; static mode has a real form to submit.
    input.dispatchEvent(new Event('change', { bubbles: true }));
    if (input.form) input.form.submit();
  }

  // ---- download from a URL ------------------------------------------------
  let lastDownload = null;
  let downloadSeen = false; // a finished download is applied to the page once

  function urlDialog() {
    dlg.className = 'flash-dialog browse';
    dlg.replaceChildren();
    dlg.append(el('h3', '', 'Flash from a URL'));
    dlg.append(el('p', 'dim', 'The image is downloaded to this computer first, checked against its publisher\'s checksum when one is found, and can then be flashed.'));
    const input = el('input', 'url-input');
    input.type = 'url';
    input.placeholder = 'https://…/image.iso';
    input.spellcheck = false;
    const msg = el('p', 'flash-err');
    const row = el('div', 'flash-actions');
    const cancel = el('button', 'ghost', 'Cancel');
    const go = el('button', 'flash-go', 'Download');
    cancel.addEventListener('click', () => dlg.close());
    const start = async () => {
      go.disabled = true;
      msg.textContent = '';
      const r = await post('/api/download', { url: input.value });
      if (r.ok) { dlg.close(); downloadSeen = false; pollDownload(); }
      else { msg.textContent = r.error; go.disabled = false; }
    };
    go.addEventListener('click', start);
    input.addEventListener('keydown', (e) => { if (e.key === 'Enter') start(); });
    row.append(cancel, go);
    dlg.append(input, msg, row);
    dlg.showModal();
    input.focus();
  }

  const mib = (b) => `${(b / (1 << 20)).toFixed(0)} MiB`;

  function renderDownload(d) {
    let box = document.getElementById('download-panel');
    if (!d.present || (!d.running && (d.path || d.cancelled || dismissedDownload))) { box?.remove(); return; }
    if (!box) {
      box = el('section', 'flash-panel');
      box.id = 'download-panel';
      root.insertBefore(box, panel);
    }
    box.replaceChildren();
    const head = el('div', 'flash-head');
    head.append(el('h2', '', d.running ? `Downloading ${d.name}` : 'Download failed'));
    const act = el('div', 'flash-actions');
    const b = el('button', 'ghost', d.running ? 'Stop' : 'Dismiss');
    b.addEventListener('click', () => {
      if (d.running) post('/api/download/cancel');
      else { dismissedDownload = true; renderDownload(d); }
    });
    act.append(b);
    head.append(act);
    const card = el('div', `flash-target ${d.running ? 'running' : 'failed'}`);
    const track = el('div', 'flash-track');
    const fill = el('div', 'flash-fill');
    fill.style.width = pct(d.fraction ?? 0);
    track.append(fill);
    const amount = d.total ? `${pct(d.fraction ?? 0)} · ${mib(d.bytes)} of ${mib(d.total)}` : mib(d.bytes);
    card.append(track, el('div', 'dim flash-sub', d.error || `${amount} · ${d.speed_mb_s.toFixed(1)} MB/s · ${d.message}`));
    box.append(head, card);
  }

  let dismissedDownload = false;
  let downloadTimer = null;
  async function pollDownload() {
    clearTimeout(downloadTimer);
    let delay = 5000;
    try {
      const res = await fetch('/api/download', { cache: 'no-store' });
      if (res.ok) {
        const d = await res.json();
        const was = lastDownload?.running;
        lastDownload = d;
        if (d.running) { dismissedDownload = false; downloadSeen = false; }
        renderDownload(d);
        if (was !== d.running) renderBar();
        // A download that finished while this page watched becomes the image.
        if (was && !d.running && d.path && !downloadSeen) { downloadSeen = true; chooseImage(d.path); }
        delay = d.running ? 500 : 5000;
      }
    } catch (_) { /* server restarting: try again */ }
    downloadTimer = setTimeout(pollDownload, delay);
  }

  // ---- drive tools --------------------------------------------------------
  let lastTool = null;
  let dismissedTool = false;

  // The drives as the server sees them now (the page's table only has
  // checkboxes once an image is chosen, and tools need no image).
  let toolDrives = [];
  async function loadDrives() {
    try {
      const res = await fetch('/api/drives', { cache: 'no-store' });
      const data = await res.json();
      toolDrives = data.drives.map((d) => ({
        device: d.device_path,
        name: `${d.name} (${d.size_label})`,
        system: d.is_system,
        readOnly: d.is_read_only,
      }));
    } catch (_) { toolDrives = []; }
    return toolDrives;
  }

  const TOOLS = [
    ['Backup', 'Back up to an image file', 'Saves the whole drive as an image file. Nothing on the drive changes.'],
    ['Clone', 'Clone onto another drive', 'Copies this drive onto another one, which is erased.'],
    ['Format', 'Format as an ordinary FAT stick', 'Erases the drive and gives it one FAT partition.'],
    ['Check', 'Check for fake capacity (quick)', 'Writes and reads samples across the drive. Erases it; takes seconds.'],
    ['CheckFull', 'Check for fake capacity (every byte)', 'Writes and reads back every byte. Erases the drive; takes long.'],
  ];

  // `keep` restores the form after "Back" from the confirmation.
  async function toolsDialog(keep) {
    dlg.className = 'flash-dialog browse';
    dlg.replaceChildren(el('h3', '', 'Drive tools'), el('p', 'dim', 'Looking for drives…'));
    if (!dlg.open) dlg.showModal();
    const drives = await loadDrives();
    dlg.replaceChildren();
    dlg.append(el('h3', '', 'Drive tools'));
    const field = (label, control) => { const l = el('label', 'tool-field'); l.append(el('span', 'dim', label), control); return l; };
    const select = (items) => { const s = el('select'); for (const [v, t] of items) { const o = el('option', '', t); o.value = v; s.append(o); } return s; };
    const drive = el('select');
    const kind = select(TOOLS.map(([v, t]) => [v, t]));
    // A drive that must not be erased is only offered for a backup.
    const blocked = (d) => kind.value !== 'Backup' && (d.system ? 'system drive' : d.readOnly ? 'read-only' : '');
    const fillDrives = () => {
      const wanted = drive.value || keep?.device;
      drive.replaceChildren();
      for (const d of drives) {
        const why = blocked(d);
        const o = el('option', '', `${d.name} · ${d.device}${why ? ` — ${why}` : ''}`);
        o.value = d.device;
        o.disabled = !!why;
        drive.append(o);
      }
      const usable = [...drive.options].filter((o) => !o.disabled);
      // Else a removable drive first: the system disk is only ever *read*.
      const removable = usable.find((o) => !drives.find((d) => d.device === o.value)?.system);
      drive.value = (usable.find((o) => o.value === wanted) || removable || usable[0])?.value ?? '';
    };
    const hint = el('p', 'dim');
    const dest = el('input'); dest.type = 'text'; dest.spellcheck = false; dest.placeholder = '/home/you/stick.img.zst';
    const label = el('input'); label.type = 'text'; label.value = 'FLASHKRAFT'; label.maxLength = 11;
    const target = el('select');
    const extra = el('div');
    const msg = el('p', 'flash-err');
    if (keep) { kind.value = keep.kind; dest.value = keep.dest; label.value = keep.label; }
    const sync = () => {
      fillDrives();
      hint.textContent = TOOLS.find(([v]) => v === kind.value)[2];
      target.replaceChildren();
      for (const d of drives) {
        if (d.device === drive.value || d.system || d.readOnly) continue;
        const o = el('option', '', `${d.name} · ${d.device}`);
        o.value = d.device;
        target.append(o);
      }
      if (keep?.target && [...target.options].some((o) => o.value === keep.target)) target.value = keep.target;
      extra.replaceChildren();
      if (kind.value === 'Backup') extra.append(field('Image file (full path; .img, .img.zst, .img.gz, .img.xz)', dest));
      if (kind.value === 'Clone') extra.append(field('Clone onto (will be erased)', target));
      if (kind.value === 'Format') extra.append(field('Volume label', label));
    };
    drive.addEventListener('change', sync);
    kind.addEventListener('change', sync);
    const build = () => {
      const device = drive.value;
      switch (kind.value) {
        case 'Backup': return { Backup: { device, dest: dest.value.trim(), overwrite: false } };
        case 'Clone': return { Clone: { source: device, target: target.value } };
        case 'Format': return { Format: { device, label: label.value } };
        default: return { Check: { device, full: kind.value === 'CheckFull' } };
      }
    };
    const erased = (r) => r.Clone ? r.Clone.target : r.Format ? r.Format.device : r.Check ? r.Check.device : null;
    const row = el('div', 'flash-actions');
    const cancel = el('button', 'ghost', 'Cancel');
    const go = el('button', 'flash-go', 'Continue');
    cancel.addEventListener('click', () => dlg.close());
    go.addEventListener('click', () => {
      if (!drive.value) { msg.textContent = 'No drive that this tool can work on is connected.'; return; }
      const request = build();
      if (request.Backup && !request.Backup.dest) { msg.textContent = 'Give the image file a name.'; return; }
      if (request.Clone && !request.Clone.target) { msg.textContent = 'No other drive is connected.'; return; }
      confirmTool(request, erased(request), {
        device: drive.value, kind: kind.value, dest: dest.value, label: label.value, target: target.value,
      });
    });
    row.append(cancel, go);
    dlg.append(field('Drive', drive), field('Tool', kind), hint, extra, msg, row);
    sync();
  }

  // The last look before a tool runs: red when a drive is erased.
  function confirmTool(request, erasedDevice, form) {
    const name = (device) => toolDrives.find((d) => d.device === device)?.name || device;
    dlg.className = erasedDevice ? 'flash-dialog' : 'flash-dialog browse';
    dlg.replaceChildren();
    dlg.append(el('h3', '', erasedDevice ? `Erase ${name(erasedDevice)}?` : 'Back up this drive?'));
    const what = request.Backup ? `Save ${request.Backup.device} as ${request.Backup.dest}.`
      : request.Clone ? `Copy ${request.Clone.source} onto ${request.Clone.target}. Everything on ${request.Clone.target} will be destroyed.`
      : request.Format ? `Everything on ${request.Format.device} will be destroyed and replaced by an empty FAT partition.`
      : `Everything on ${request.Check.device} will be destroyed by the test.`;
    dlg.append(el('p', '', what));
    const msg = el('p', 'flash-err');
    const row = el('div', 'flash-actions');
    const back = el('button', 'ghost', 'Back');
    const go = el('button', erasedDevice ? 'danger' : 'flash-go', erasedDevice ? 'Erase and go on' : 'Back up');
    back.addEventListener('click', () => toolsDialog(form));
    go.addEventListener('click', async () => {
      go.disabled = true;
      msg.textContent = '';
      const r = await post('/api/tool', { request, confirm: erasedDevice });
      if (r.ok) { dlg.close(); dismissedTool = false; pollTool(); }
      else { msg.textContent = r.error; go.disabled = false; }
    });
    row.append(back, go);
    dlg.append(msg, row);
  }

  function renderTool(t) {
    let box = document.getElementById('tool-panel');
    if (!t.present || (!t.running && dismissedTool)) { box?.remove(); return; }
    if (!box) {
      box = el('section', 'flash-panel');
      box.id = 'tool-panel';
      root.insertBefore(box, panel);
    }
    box.replaceChildren();
    const head = el('div', 'flash-head');
    head.append(el('h2', '', t.running ? `${t.name}… ${pct(t.fraction)}` : t.error ? `${t.name}: not done` : `${t.name}: done`));
    head.append(el('span', 'dim', t.description));
    const act = el('div', 'flash-actions');
    const b = el('button', 'ghost', t.running ? 'Stop' : 'Dismiss');
    b.addEventListener('click', () => {
      if (t.running) post('/api/tool/cancel');
      else { dismissedTool = true; renderTool(t); }
    });
    act.append(b);
    head.append(act);
    const card = el('div', `flash-target ${t.running ? 'running' : t.error ? 'failed' : 'done'}`);
    const track = el('div', 'flash-track');
    const fill = el('div', 'flash-fill');
    fill.style.width = pct(t.running ? t.fraction : 1);
    track.append(fill);
    const text = t.error || t.summary || `${t.stage} · ${t.speed_mb_s.toFixed(1)} MB/s${t.message ? ' · ' + t.message : ''}`;
    card.append(track, el('div', t.running ? 'dim flash-sub' : 'flash-sub', text));
    box.append(head, card);
  }

  let toolTimer = null;
  async function pollTool() {
    clearTimeout(toolTimer);
    let delay = 5000;
    try {
      const res = await fetch('/api/tool', { cache: 'no-store' });
      if (res.ok) {
        const t = await res.json();
        const was = lastTool?.running;
        lastTool = t;
        if (t.running) dismissedTool = false;
        renderTool(t);
        if (was !== t.running) renderBar();
        delay = t.running ? 500 : 5000;
      }
    } catch (_) { /* server restarting: try again */ }
    toolTimer = setTimeout(pollTool, delay);
  }

  // ---- confirm ------------------------------------------------------------
  function confirmDialog() {
    const devices = [...selected];
    const rows = picks().filter((b) => selected.has(b.value));
    dlg.className = 'flash-dialog';
    dlg.replaceChildren();
    dlg.append(el('h3', '', `Erase ${devices.length} drive${devices.length > 1 ? 's' : ''}?`));
    dlg.append(el('p', '', `Everything on the drives below will be destroyed and replaced with ${imagePath().split('/').pop()}.`));
    const ul = el('ul', 'flash-list');
    for (const b of rows) ul.append(el('li', '', `${b.dataset.name || b.value}  ·  ${b.value}`));
    dlg.append(ul);
    const msg = el('p', 'flash-err');
    const row = el('div', 'flash-actions');
    const cancel = el('button', 'ghost', 'Cancel');
    const go = el('button', 'danger', `Erase and flash ${devices.length}`);
    cancel.addEventListener('click', () => dlg.close());
    go.addEventListener('click', async () => {
      go.disabled = true;
      msg.textContent = '';
      const r = await post('/api/flash', { image: imagePath(), devices, confirm: devices.length });
      if (r.ok) { dlg.close(); selected.clear(); dismissedFinished = false; syncBoxes(); poll(); }
      else { msg.textContent = r.error; go.disabled = false; }
    });
    row.append(cancel, go);
    dlg.append(msg, row);
    dlg.showModal();
  }

  async function post(url, body) {
    try {
      const res = await fetch(url, {
        method: 'POST',
        headers: { 'content-type': 'application/json', 'x-flashkraft-token': token },
        body: JSON.stringify(body || {}),
      });
      const j = await res.json().catch(() => ({}));
      return res.ok ? { ok: true } : { ok: false, error: j.error || `request failed (${res.status})` };
    } catch (e) {
      return { ok: false, error: String(e) };
    }
  }

  // ---- progress -----------------------------------------------------------
  const pct = (f) => `${Math.round(Math.max(0, Math.min(1, f)) * 100)}%`;

  function renderPanel(s) {
    if (!s.present || (!s.running && dismissedFinished)) { panel.hidden = true; return; }
    panel.hidden = false;
    panel.replaceChildren();
    const head = el('div', 'flash-head');
    const title = s.running
      ? `Flashing ${s.targets.length} drive${s.targets.length > 1 ? 's' : ''}… ${pct(s.progress)}`
      : s.failed ? `Finished with ${s.failed} failure${s.failed > 1 ? 's' : ''}` : (s.done > 1 ? `All ${s.done} drives are ready` : 'The drive is ready');
    head.append(el('h2', '', title));
    head.append(el('span', 'dim', s.running
      ? `${s.done} done · ${s.failed} failed · ${s.speed_mb_s.toFixed(1)} MB/s · ${s.image}`
      : s.image));
    const act = el('div', 'flash-actions');
    if (s.running) {
      const c = el('button', 'ghost', 'Cancel all');
      c.addEventListener('click', () => post('/api/flash/cancel'));
      act.append(c);
    } else {
      const d = el('button', 'ghost', 'Dismiss');
      d.addEventListener('click', () => { dismissedFinished = true; renderPanel(s); renderBar(); });
      act.append(d);
    }
    head.append(act);
    panel.append(head);
    for (const t of s.targets) {
      const card = el('div', `flash-target ${t.status}`);
      const top = el('div', 'flash-row');
      top.append(el('b', '', t.label), el('span', 'dim', t.status === 'failed' ? 'failed' : pct(t.progress)));
      const track = el('div', 'flash-track');
      const fill = el('div', 'flash-fill');
      fill.style.width = pct(t.status === 'done' ? 1 : t.progress);
      track.append(fill);
      const sub = el('div', 'dim flash-sub', t.error
        ? t.error
        : t.status === 'running' ? `${t.speed_mb_s.toFixed(1)} MB/s · ${t.write < 1 ? 'writing' : 'verifying'}`
        : t.status === 'queued' ? 'waiting for a free lane' : t.message);
      card.append(top, track, sub);
      panel.append(card);
    }
  }

  let timer = null;
  async function poll() {
    clearTimeout(timer);
    let delay = 3000;
    try {
      const res = await fetch('/api/flash', { cache: 'no-store' });
      if (res.ok) {
        const s = await res.json();
        const was = lastStatus?.running;
        lastStatus = s;
        if (s.running && dismissedFinished) dismissedFinished = false;
        renderPanel(s);
        if (was !== s.running) renderBar();
        delay = s.running ? 600 : 3000;
      }
    } catch (_) { /* server restarting: try again */ }
    timer = setTimeout(poll, delay);
  }

  // The server re-renders the table while a flash runs; keep the ticks.
  // Ignore our own DOM (bar/panel/dialog) or we would observe ourselves forever.
  new MutationObserver((muts) => {
    const foreign = muts.some((m) => !root.contains(m.target) && !dlg.contains(m.target) && m.target !== dlg);
    if (foreign) syncBoxes();
  }).observe(document.body, { childList: true, subtree: true });
  syncBoxes();
  poll();
  if (enabled) {
    pollDownload();
    pollTool();
    // A link can open a dialog straight away: /#tools or /#url.
    if (location.hash === '#tools') toolsDialog();
    if (location.hash === '#url') urlDialog();
  }
})();
