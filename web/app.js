'use strict';

/* ---------- Outils ---------- */

// Longueur minimale d'un nouveau mot de passe (utilisateurs : src/users.rs, admin : src/auth.rs).
const MIN_PASSWORD = 10;

function h(tag, attrs, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === false || v == null) continue;
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'class') el.className = v;
    else if (k === 'style') Object.assign(el.style, v);
    else if (k === 'value') el.value = v;
    else if (k === 'checked') el.checked = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const c of kids.flat(Infinity)) {
    if (c == null || c === false) continue;
    el.append(c instanceof Node ? c : String(c));
  }
  return el;
}

async function api(method, url, body) {
  const opts = { method, credentials: 'same-origin', headers: {} };
  if (body !== undefined) {
    opts.headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(body);
  }
  const r = await fetch(url, opts);
  let data = null;
  try { data = await r.json(); } catch { /* réponse vide */ }
  if (r.status === 401 && !url.startsWith('/api/auth/')) {
    showAuth();
    throw new Error('Session expirée');
  }
  if (!r.ok) {
    const e = new Error((data && data.error) || `Erreur ${r.status}`);
    e.status = r.status;
    throw e;
  }
  return data;
}

function fmtSize(n, base = 1000) {
  if (!n) return '0 o';
  const units = base === 1024 ? ['o', 'Kio', 'Mio', 'Gio', 'Tio', 'Pio'] : ['o', 'Ko', 'Mo', 'Go', 'To', 'Po'];
  const i = Math.min(Math.floor(Math.log(n) / Math.log(base)), units.length - 1);
  return (n / base ** i).toLocaleString('fr-FR', { maximumFractionDigits: i >= 3 ? 2 : 1 }) + ' ' + units[i];
}

function fmtDuration(s) {
  const d = Math.floor(s / 86400), hh = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60);
  return [d && `${d} j`, (d || hh) && `${hh} h`, `${m} min`].filter(Boolean).join(' ');
}

function fmtDate(ts) {
  return ts ? new Date(ts * 1000).toLocaleString('fr-FR') : '—';
}

function fill(root, ...kids) {
  root.replaceChildren(...kids.flat(Infinity).filter((k) => k != null && k !== false));
}

function pct(used, total) {
  return total ? Math.round((used / total) * 100) : 0;
}

function bar(p) {
  const cls = p >= 90 ? 'bar danger' : p >= 75 ? 'bar warn' : 'bar';
  return h('div', { class: cls }, h('i', { style: { width: Math.min(p, 100) + '%' } }));
}

function badge(text, kind = '') {
  return h('span', { class: 'badge ' + kind }, text);
}

function toast(msg, kind = '') {
  const t = h('div', { class: 'toast ' + kind }, msg);
  document.getElementById('toasts').append(t);
  setTimeout(() => t.remove(), 4500);
}

function modal({ title, body, actions = [], large = false, onclose = null }) {
  const close = () => { overlay.remove(); if (onclose) onclose(); };
  const foot = h('div', { class: 'modal-foot' }, actions.map((a) =>
    h('button', {
      class: a.class || '',
      type: 'button',
      onclick: async (e) => {
        if (!a.run) return close();
        const btn = e.currentTarget;
        btn.disabled = true;
        try {
          if ((await a.run()) !== false) close();
        } catch (err) {
          toast(err.message, 'error');
        } finally {
          btn.disabled = false;
        }
      },
    }, a.label)));
  const overlay = h('div', { class: 'overlay', onclick: (e) => { if (e.target === overlay) close(); } },
    h('div', { class: 'modal' + (large ? ' large' : '') },
      h('div', { class: 'modal-head' }, h('h2', {}, title), h('button', { class: 'x', type: 'button', onclick: close }, '×')),
      body,
      actions.length ? foot : null));
  document.body.append(overlay);
  const first = overlay.querySelector('input, select');
  if (first) first.focus();
  return close;
}

function confirmDialog(title, text, label = 'Confirmer', danger = true) {
  return new Promise((resolve) => {
    modal({
      title,
      body: h('p', {}, text),
      onclose: () => resolve(false),
      actions: [
        { label: 'Annuler', run: () => resolve(false) },
        { label, class: danger ? 'danger solid' : 'primary', run: () => resolve(true) },
      ],
    });
  });
}

function field(label, input, hint) {
  return h('label', { class: 'field' }, label, input, hint ? h('span', { class: 'hint' }, hint) : null);
}

function check(label, input, hint) {
  return h('label', { class: 'check' }, input, h('span', {}, label, hint ? h('span', { class: 'hint' }, hint) : null));
}

async function action(fn, okMsg) {
  try {
    const r = await fn();
    if (okMsg) toast(okMsg, 'ok');
    return r;
  } catch (e) {
    toast(e.message, 'error');
    throw e;
  }
}

/* ---------- État global ---------- */

const state = { auth: null, timer: null };

const PAGES = [
  ['dashboard', 'Tableau de bord', '◉'],
  ['disks', 'Disques', '▤'],
  ['storage', 'Stockage', '⛁'],
  ['files', 'Fichiers', '🗀'],
  ['shares', 'Partages', '⇄'],
  ['users', 'Utilisateurs', '☺'],
  ['containers', 'Conteneurs', '▣'],
  ['vms', 'Machines virtuelles', '▭'],
  ['proxmox', 'Proxmox', '⟳'],
  ['services', 'Services', '⚙'],
  ['jobs', 'Tâches', '☰'],
  ['terminal', 'Terminal', '›_'],
  ['network', 'Réseau', '⌘'],
  ['system', 'Système', '⏻'],
];

// Logo PrivaHost (le « P » à deux pièces), dessiné en SVG pour rester net à toutes les tailles.
function logo() {
  return s('svg', { class: 'logo', viewBox: '0 0 580 808', 'aria-label': 'PrivaHost', role: 'img' },
    s('path', { d: 'M10 110 L112 10 L310 10 C455 10 568 125 568 277 C568 420 455 532 320 532 C255 532 210 565 185 610 L185 497 C185 440 230 392 285 392 C360 392 417 335 417 265 C417 200 365 146 305 146 L166 146 L166 357 L10 510 Z' }),
    s('path', { d: 'M10 542 L166 395 L166 650 L10 798 Z' }));
}

/* ---------- Authentification ---------- */

async function boot() {
  try {
    state.auth = await api('GET', '/api/auth/status');
  } catch (e) {
    document.getElementById('app').replaceChildren(h('div', { class: 'boot' }, 'Impossible de joindre PrivaNAS : ' + e.message));
    return;
  }
  if (state.auth.logged_in) renderShell();
  else showAuth();
}

function showAuth() {
  clearInterval(state.timer);
  clearInterval(state.jobsTimer);
  // Ferme le terminal ou l'écran VNC encore ouverts.
  if (state.cleanup) {
    state.cleanup();
    state.cleanup = null;
  }
  const setup = state.auth && state.auth.setup_required;
  const user = h('input', { type: 'text', autocomplete: 'username', value: setup ? 'admin' : '' });
  // Nouveau mot de passe admin : 10 caractères (src/auth.rs). Pas de minimum à la connexion :
  // un ancien mot de passe de 8 caractères reste valable.
  const pass = h('input', { type: 'password', autocomplete: setup ? 'new-password' : 'current-password', minlength: setup ? MIN_PASSWORD : null });
  const pass2 = h('input', { type: 'password', autocomplete: 'new-password', minlength: MIN_PASSWORD });
  const err = h('div', { class: 'error' });
  const submit = h('button', { class: 'primary', type: 'submit' }, setup ? 'Créer le compte' : 'Se connecter');

  const form = h('form', {
    onsubmit: async (e) => {
      e.preventDefault();
      err.textContent = '';
      if (setup && pass.value !== pass2.value) {
        err.textContent = 'Les mots de passe ne correspondent pas';
        return;
      }
      submit.disabled = true;
      try {
        await api('POST', setup ? '/api/auth/setup' : '/api/auth/login', { username: user.value.trim(), password: pass.value });
        state.auth = await api('GET', '/api/auth/status');
        renderShell();
      } catch (ex) {
        // 429 : trop de tentatives échouées, le serveur indique le délai à attendre.
        err.textContent = ex.status === 429
          ? (/^Erreur 429$/.test(ex.message) ? 'Trop de tentatives échouées : réessaie dans quelques minutes' : ex.message)
          : ex.message;
        if (ex.status === 429) pass.value = '';
      } finally {
        submit.disabled = false;
      }
    },
  },
  field("Nom d'utilisateur", user),
  field('Mot de passe', pass, setup ? MIN_PASSWORD + ' caractères minimum' : null),
  setup ? field('Confirmer le mot de passe', pass2) : null,
  err, submit);

  document.getElementById('app').replaceChildren(
    h('div', { class: 'auth' },
      h('div', { class: 'card' },
        h('div', { class: 'brand' }, logo(), h('span', {}, 'Priva', h('b', { style: { color: 'var(--accent)' } }, 'NAS'))),
        h('p', {}, setup ? 'Bienvenue ! Crée le compte administrateur pour commencer.' : 'Connecte-toi à ton NAS.'),
        form)));
  (setup ? pass : user).focus();
}

/* ---------- Coquille et navigation ---------- */

const norm = (s) => s.normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase();

function renderShell() {
  const nav = h('nav', { class: 'nav' }, PAGES.map(([id, label, ico]) =>
    h('a', { href: '#/' + id, 'data-page': id }, h('span', { class: 'ico' }, ico), label)));
  const main = h('main', { class: 'main', id: 'main' });

  // Recherche : saute à la page dont le nom correspond.
  const search = h('input', { type: 'text', placeholder: 'Rechercher…', list: 'pages-list' });
  search.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter') return;
    const q = norm(search.value.trim());
    const hit = PAGES.find(([id, label]) => norm(label).includes(q) || id.includes(q));
    if (hit) location.hash = '#/' + hit[0];
    search.value = '';
    search.blur();
  });
  document.onkeydown = (e) => {
    if (e.ctrlKey && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      search.focus();
    }
  };
  const jobsDot = h('span', { class: 'dot', style: { display: 'none' } });

  document.getElementById('app').replaceChildren(
    h('div', { class: 'layout' },
      h('header', { class: 'topbar' },
        h('a', { class: 'brand', href: '#/dashboard', style: { color: 'inherit' } }, logo(), h('span', {}, 'Priva', h('b', {}, 'NAS'))),
        h('label', { class: 'search' }, '⌕', search, h('kbd', {}, 'Ctrl+K')),
        h('datalist', { id: 'pages-list' }, PAGES.map(([, label]) => h('option', { value: label }))),
        h('div', { class: 'spacer' }),
        h('a', { class: 'icon-btn', href: '#/jobs', title: 'Tâches' }, '☰', jobsDot),
        h('a', { class: 'icon-btn', href: '#/system', title: 'Système' }, '⚙'),
        h('span', { class: 'who' }, '👤 ' + (state.auth.username || '')),
        h('button', {
          class: 'icon-btn', type: 'button', title: 'Déconnexion',
          onclick: async () => {
            await api('POST', '/api/auth/logout');
            state.auth = await api('GET', '/api/auth/status');
            showAuth();
          },
        }, '⏻')),
      h('aside', { class: 'sidebar' },
        nav,
        h('div', { class: 'foot' },
          h('div', {}, 'PrivaNAS ' + (state.auth.version || '')),
          h('div', {}, 'Debian · mergerfs · SnapRAID'))),
      main));

  // Pastille du nombre de tâches en cours.
  const pollJobs = async () => {
    try {
      const jobs = await api('GET', '/api/jobs');
      const n = jobs.filter((j) => j.ok == null).length;
      jobsDot.textContent = n;
      jobsDot.style.display = n ? '' : 'none';
    } catch { /* ignoré */ }
  };
  pollJobs();
  clearInterval(state.jobsTimer);
  state.jobsTimer = setInterval(pollJobs, 5000);
  route();
}

window.addEventListener('hashchange', route);

async function route() {
  const main = document.getElementById('main');
  if (!main) return;
  clearInterval(state.timer);
  // Ferme proprement la vue précédente (ex. session du terminal).
  if (state.cleanup) {
    state.cleanup();
    state.cleanup = null;
  }
  const [page, arg] = location.hash.replace(/^#\/?/, '').split('/');
  // Pages du menu, plus les vues secondaires (écran VNC…) rattachées à une entrée du menu.
  const id = Object.prototype.hasOwnProperty.call(Views, page) ? page : 'dashboard';
  const parent = { vnc: 'vms' }[id] || (id === 'terminal' && arg && arg.startsWith('vm%3A') ? 'vms' : id === 'terminal' && arg ? 'containers' : id);
  document.querySelectorAll('.nav a').forEach((a) => a.classList.toggle('active', a.dataset.page === parent));
  const content = h('div');
  const banner = state.auth.dry_run
    ? h('div', { class: 'banner' }, 'Mode simulation : aucune commande n\'est exécutée, les fichiers générés vont dans ./dev-root.')
    : null;
  main.replaceChildren(banner || '', content);
  try {
    await Views[id](content, arg);
  } catch (e) {
    if (e.message !== 'Session expirée') content.replaceChildren(h('div', { class: 'card' }, h('p', { class: 'error' }, e.message)));
  }
}

function pageHead(title, subtitle, ...right) {
  return h('div', { class: 'page-head' },
    h('div', {}, h('h1', {}, title), subtitle ? h('p', {}, subtitle) : null),
    h('div', { class: 'row' }, right));
}

function rerender() {
  route();
}

/* ---------- Vues ---------- */

const Views = {};

/* ---------- Graphiques SVG ---------- */

const SVGNS = 'http://www.w3.org/2000/svg';
function s(tag, attrs, ...kids) {
  const el = document.createElementNS(SVGNS, tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null) continue;
    // CSP : pas d'attribut style en texte, on passe par CSSOM.
    if (k === 'style') el.style.cssText = v;
    else el.setAttribute(k, v);
  }
  for (const c of kids.flat(Infinity)) if (c != null && c !== false) el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  return el;
}

/** Histogramme : une barre par valeur, axe 0..max. */
function barChart(values, { max = 100, height = 130, color = 'var(--accent)', unit = '', labels = null } = {}) {
  const W = 600, H = height, L = 26, B = 16, n = Math.max(values.length, 1);
  const slot = (W - L) / n, bw = Math.max(slot * 0.6, 1);
  const y = (v) => H - B - (Math.min(v, max) / max) * (H - B - 6);
  return s('svg', { class: 'chart', viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: 'none', style: `height:${H}px` },
    [0, 0.5, 1].map((f) => [
      s('line', { class: 'grid-line', x1: L, x2: W, y1: y(max * f), y2: y(max * f) }),
      s('text', { x: 0, y: y(max * f) + 3 }, Math.round(max * f) + unit)]),
    values.map((v, i) => s('rect', { x: L + i * slot + (slot - bw) / 2, y: y(v), width: bw, height: Math.max(H - B - y(v), 0), fill: color },
      s('title', {}, `${(labels && labels[i]) || '#' + i} : ${v.toFixed(1)}${unit}`))),
    values.map((_, i) => (n <= 16 || i % Math.ceil(n / 16) === 0)
      ? s('text', { x: L + i * slot + slot / 2, y: H - 3, 'text-anchor': 'middle' }, i) : null));
}

/** Courbes temporelles : séries [{ points: [[t, v]], color, label }]. */
function lineChart(series, { height = 130, max, fmt = (v) => Math.round(v) } = {}) {
  const W = 600, H = height, L = 44, B = 16;
  const all = series.flatMap((x) => x.points);
  if (all.length < 2) return h('div', { class: 'muted small center', style: { height: H + 'px' } }, 'Collecte des données…');
  const t0 = Math.min(...all.map((p) => p[0])), t1 = Math.max(...all.map((p) => p[0]));
  const top = max ?? Math.max(1, ...all.map((p) => p[1])) * 1.15;
  const x = (t) => L + ((t - t0) / Math.max(t1 - t0, 1)) * (W - L);
  const y = (v) => H - B - (Math.min(v, top) / top) * (H - B - 6);
  const tfmt = (t) => new Date(t * 1000).toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
  return s('svg', { class: 'chart', viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: 'none', style: `height:${H}px` },
    [0, 0.5, 1].map((f) => [
      s('line', { class: 'grid-line', x1: L, x2: W, y1: y(top * f), y2: y(top * f) }),
      s('text', { x: 0, y: y(top * f) + 3 }, fmt(top * f))]),
    [t0, (t0 + t1) / 2, t1].map((t, i) => s('text', { x: x(t), y: H - 3, 'text-anchor': ['start', 'middle', 'end'][i] }, tfmt(t))),
    series.map((se) => [
      se.fill ? s('path', {
        d: `M${x(se.points[0][0])},${y(0)} ` + se.points.map((p) => `L${x(p[0])},${y(p[1])}`).join(' ') + ` L${x(se.points.at(-1)[0])},${y(0)} Z`,
        fill: se.color, 'fill-opacity': 0.25,
      }) : null,
      s('polyline', { points: se.points.map((p) => `${x(p[0])},${y(p[1])}`).join(' '), fill: 'none', stroke: se.color, 'stroke-width': 1.6, 'vector-effect': 'non-scaling-stroke' })]));
}

/** Anneau : segments [{ value, color }], texte au centre. */
function donut(segments, size, ...center) {
  const R = 40, C = 2 * Math.PI * R, total = segments.reduce((a, x) => a + x.value, 0) || 1;
  let off = 0;
  return h('div', { style: { position: 'relative', width: size + 'px', height: size + 'px', margin: '0 auto' } },
    s('svg', { viewBox: '0 0 100 100', width: size, height: size, style: 'transform:rotate(-90deg)' },
      s('circle', { cx: 50, cy: 50, r: R, fill: 'none', stroke: 'var(--surface-3)', 'stroke-width': 12 }),
      segments.map((seg) => {
        const len = (seg.value / total) * C;
        const c = s('circle', { cx: 50, cy: 50, r: R, fill: 'none', stroke: seg.color, 'stroke-width': 12, 'stroke-dasharray': `${len} ${C - len}`, 'stroke-dashoffset': -off });
        off += len;
        return c;
      })),
    h('div', { class: 'center', style: { position: 'absolute', inset: '0' } }, h('div', {}, center)));
}

function widget(title, opts, ...body) {
  const cls = ['w', opts.span2 && 's2', opts.tall && 'r2'].filter(Boolean).join(' ');
  return h('section', { class: cls },
    h('div', { class: 'w-head' }, h('h2', {}, title, opts.sub ? h('span', { class: 'sub' }, opts.sub) : null), opts.right || null),
    h('div', { class: 'w-body' + (opts.center ? ' center' : '') }, body));
}

const fmtRate = (bps) => {
  const bits = bps * 8;
  if (bits < 1e3) return Math.round(bits) + ' b/s';
  if (bits < 1e6) return (bits / 1e3).toFixed(1) + ' Kb/s';
  if (bits < 1e9) return (bits / 1e6).toFixed(1) + ' Mb/s';
  return (bits / 1e9).toFixed(2) + ' Gb/s';
};

Views.dashboard = async (root) => {
  const draw = async () => {
    const [sys, st, m, ct] = await Promise.all([
      api('GET', '/api/system'),
      api('GET', '/api/storage'),
      api('GET', '/api/metrics'),
      api('GET', '/api/containers').catch(() => []),
    ]);
    const pool = st.pool.usage;
    const cpuNow = m.cpu.length ? m.cpu.at(-1)[1] : sys.cpu.usage;
    const mem = m.memory;
    const services = Math.max(mem.total - mem.free - mem.cache, 0);
    const iface = m.net.find((n) => sys.network.some((x) => x.name === n.name && x.ips.some((ip) => !ip.includes(':')))) || m.net[0];
    const ifaceInfo = iface && sys.network.find((x) => x.name === iface.name);
    const last = iface && iface.history.at(-1);

    fill(root,
      pageHead('Tableau de bord', null, h('a', { class: 'btn primary', href: '#/system' }, 'Configurer')),
      h('div', { class: 'widgets' },
        widget('Informations système', { span2: true },
          h('div', { class: 'hero', style: { marginBottom: '14px' } },
            logo(),
            h('div', {}, h('div', { class: 'name' }, sys.hostname), h('div', { class: 'muted small' }, 'PrivaNAS ' + sys.version + ' · en marche depuis ' + fmtDuration(sys.uptime)))),
          h('div', {},
            h('dl', { class: 'kv' },
              h('dt', {}, 'Plateforme'), h('dd', {}, sys.cpu.model || 'Générique'),
              h('dt', {}, 'Version'), h('dd', {}, 'PrivaNAS ' + sys.version),
              h('dt', {}, "Nom d'hôte"), h('dd', {}, sys.hostname),
              h('dt', {}, 'Système'), h('dd', {}, `${sys.os} · noyau ${sys.kernel}`),
              h('dt', {}, 'En marche'), h('dd', {}, `${fmtDuration(sys.uptime)} — ${new Date().toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' })}`)))),

        widget('Utilisation CPU par cœur', { span2: true, sub: `${m.cores.length} threads` },
          barChart(m.cores, { unit: '%' })),

        widget('Utilisation CPU', { center: true },
          donut([{ value: cpuNow, color: 'var(--accent)' }, { value: 100 - cpuNow, color: 'transparent' }], 130,
            h('div', { class: 'huge' }, Math.round(cpuNow) + '%'), h('div', { class: 'muted small' }, 'moyenne'))),

        widget('Modèle de CPU', { center: true },
          h('div', {}, h('div', { style: { fontSize: '15px' } }, sys.cpu.model || 'Inconnu'),
            h('div', { class: 'muted small', style: { marginTop: '8px' } }, `${sys.cpu.count} threads · charge ${sys.load.map((l) => l.toFixed(2)).join(' / ')}`))),

        widget('Températures', { span2: true },
          m.temps.length
            ? barChart(m.temps.map((t) => t.temp), { max: Math.max(100, ...m.temps.map((t) => t.temp)), color: 'var(--purple)', unit: '°', labels: m.temps.map((t) => t.label) })
            : h('div', { class: 'muted center', style: { height: '130px' } }, 'Aucun capteur de température exposé par la machine.')),

        widget('Stockage', { tall: true },
          pool
            ? h('div', { class: 'inset' },
              h('ul', { class: 'status-list' },
                h('li', {}, 'État du pool : EN LIGNE'),
                h('li', { class: st.parity.length ? '' : 'warn' }, `Protection : ${st.parity.length ? st.parity.length + ' parité(s) SnapRAID' : 'aucune'}`),
                h('li', { class: pct(pool.used, pool.total) > 85 ? 'warn' : '' }, `Utilisé : ${pct(pool.used, pool.total)} %`),
                h('li', {}, `Libre : ${fmtSize(pool.avail)}`),
                h('li', {}, `Disques : ${st.data.length} données + ${st.parity.length} parité`),
                h('li', { class: st.schedule.sync_daily ? '' : 'warn' }, `Sync quotidienne : ${st.schedule.sync_daily ? 'oui' : 'non'}`)),
              bar(pct(pool.used, pool.total)))
            : null,
          h('a', { class: 'create-pool', href: '#/storage' }, h('span', { class: 'ico' }, '⛁'), pool ? 'Gérer le pool' : 'Créer le pool')),

        // Le cache disque de Linux est rendu instantanément dès qu'un programme en a besoin :
        // il compte comme mémoire disponible, pas comme mémoire occupée.
        widget('Mémoire', { tall: true },
          h('div', { class: 'huge' }, Math.round((services / mem.total) * 100) + ' %', h('small', {}, ' utilisée')),
          h('div', { class: 'muted small', style: { marginBottom: '12px' } }, `${fmtSize(services, 1024)} sur ${fmtSize(mem.total, 1024)}`),
          donut([
            { value: services, color: 'var(--warn)' },
            { value: mem.free + mem.cache, color: 'var(--accent)' },
          ], 140),
          h('div', { class: 'legend', style: { marginTop: '12px' } },
            h('div', {}, h('i', { style: { background: 'var(--warn)' } }), 'Utilisée par les services : ' + fmtSize(services, 1024)),
            h('div', {}, h('i', { style: { background: 'var(--accent)' } }), 'Disponible : ' + fmtSize(mem.free + mem.cache, 1024))),
          mem.cache > 0 && h('div', { class: 'muted small', style: { marginTop: '8px' } },
            `Dont ${fmtSize(mem.cache, 1024)} de cache disque : Linux garde en RAM les fichiers lus récemment pour les relire plus vite, et la rend aussitôt si un programme en a besoin.`)),

        widget('Historique CPU', { span2: true, sub: '5 dernières minutes' },
          lineChart([{ points: m.cpu, color: 'var(--accent)' }], { max: 100, fmt: (v) => Math.round(v) + '%' })),

        iface
          ? widget(iface.name, {
            span2: true,
            sub: ifaceInfo ? ifaceInfo.ips.filter((ip) => !ip.includes(':')).join(', ') : '',
            right: h('div', { class: 'legend', style: { gridAutoFlow: 'column', gap: '14px' } },
              h('div', {}, h('i', { style: { background: 'var(--accent)' } }), 'Entrant ' + (last ? fmtRate(last[1]) : '—')),
              h('div', {}, h('i', { style: { background: 'var(--warn)' } }), 'Sortant ' + (last ? fmtRate(last[2]) : '—'))),
          },
          lineChart([
            { points: iface.history.map((p) => [p[0], p[1]]), color: 'var(--accent)', fill: true },
            { points: iface.history.map((p) => [p[0], p[2]]), color: 'var(--warn)' },
          ], { fmt: (v) => fmtRate(v) }),
          h('div', { class: 'muted small' }, '● LIEN ACTIF'))
          : null,

        widget('Conteneurs', {},
          h('div', { class: 'huge' }, ct.filter((c) => c.state === 'RUNNING').length, h('small', {}, ' / ' + ct.length)),
          h('div', { class: 'muted small' }, 'en marche'),
          h('div', { class: 'badges', style: { marginTop: '10px' } }, ct.map((c) => badge(c.name, c.state === 'RUNNING' ? 'ok' : '')))),

        widget('Aide PrivaNAS', {},
          h('div', { class: 'help-list' },
            h('div', {}, h('span', { class: 'ico' }, '▤'), h('span', {}, 'Formate tes disques dans ', h('a', { href: '#/disks' }, 'Disques'), ', puis crée le pool dans ', h('a', { href: '#/storage' }, 'Stockage'), '.')),
            h('div', {}, h('span', { class: 'ico' }, '⇄'), h('span', {}, 'Partage tes dossiers en SMB/NFS depuis ', h('a', { href: '#/shares' }, 'Partages'), '.')),
            h('div', {}, h('span', { class: 'ico' }, '⟳'), h('span', {}, 'Sauvegarde ton datacenter avec ', h('a', { href: '#/proxmox' }, 'Proxmox'), '.')))))
    );
  };
  await draw();
  if (!root.isConnected) return;
  state.timer = setInterval(() => draw().catch(() => {}), 3000);
};

Views.disks = async (root) => {
  const disks = await api('GET', '/api/disks');
  const roleBadge = (d) => {
    if (d.system) return badge('Système', 'accent');
    if (d.role === 'data') return badge('Données', 'ok');
    if (d.role === 'parity') return badge('Parité', 'ok');
    return badge('Libre');
  };
  const kind = (d) => (d.name.startsWith('nvme') ? 'NVMe' : d.rotational ? 'HDD' : 'SSD') + (d.transport ? ' · ' + d.transport.toUpperCase() : '');

  fill(root, 
    pageHead('Disques', `${disks.length} disque(s) détecté(s)`, h('button', { onclick: rerender }, 'Actualiser')),
    h('div', { class: 'card' },
      h('div', { class: 'table-wrap' },
        h('table', {},
          h('thead', {}, h('tr', {}, ['Disque', 'Taille', 'Type', 'Partitions', 'Rôle', ''].map((t) => h('th', {}, t)))),
          h('tbody', {}, disks.map((d) =>
            h('tr', {},
              h('td', {}, h('strong', {}, d.path), h('div', { class: 'sub' }, [d.model, d.serial].filter(Boolean).join(' · '))),
              h('td', {}, fmtSize(d.size)),
              h('td', {}, kind(d)),
              h('td', {}, d.partitions.length
                ? d.partitions.map((p) => h('div', { class: 'sub' },
                  `${p.name} · ${p.fstype || 'non formatée'}${p.label ? ' · ' + p.label : ''}${p.mountpoint ? ' · ' + p.mountpoint : ''}`))
                : h('span', { class: 'sub' }, 'Vide')),
              h('td', {}, roleBadge(d)),
              h('td', {}, h('div', { class: 'actions' },
                h('button', { class: 'sm', onclick: () => smartModal(d) }, 'SMART'),
                h('button', {
                  class: 'sm danger',
                  disabled: d.system || d.role !== 'none',
                  title: d.system ? 'Disque système' : d.role !== 'none' ? 'Retire-le du pool avant' : '',
                  onclick: () => formatModal(d),
                }, 'Formater'))))))))));
};

async function smartModal(d) {
  const body = h('div', {}, h('p', { class: 'muted' }, 'Lecture des données SMART…'));
  modal({ title: 'SMART — ' + d.path, body, actions: [{ label: 'Fermer' }] });
  try {
    const s = await api('GET', `/api/disks/${encodeURIComponent(d.name)}/smart`);
    const val = (v, suffix = '') => (v == null ? '—' : v + suffix);
    const warnIf = (v) => (v ? badge(String(v), 'danger') : val(v));
    body.replaceChildren(
      h('div', { class: 'row' },
        !s.available ? badge('SMART indisponible', 'warn') : s.passed ? badge('Santé : OK', 'ok') : badge('Santé : ÉCHEC', 'danger')),
      h('dl', { class: 'kv', style: { marginTop: '14px' } },
        h('dt', {}, 'Modèle'), h('dd', {}, val(s.model)),
        h('dt', {}, 'Température'), h('dd', {}, val(s.temperature, ' °C')),
        h('dt', {}, 'Heures de fonctionnement'), h('dd', {}, s.power_on_hours == null ? '—' : `${s.power_on_hours} h (${(s.power_on_hours / 8766).toFixed(1)} ans)`),
        h('dt', {}, 'Secteurs réalloués'), h('dd', {}, warnIf(s.reallocated)),
        h('dt', {}, 'Secteurs en attente'), h('dd', {}, warnIf(s.pending)),
        h('dt', {}, 'Erreurs incorrigibles'), h('dd', {}, warnIf(s.uncorrectable))));
  } catch (e) {
    body.replaceChildren(h('p', { class: 'error' }, e.message));
  }
}

function formatModal(d) {
  const fs = h('select', {}, h('option', { value: 'ext4' }, 'ext4 (recommandé)'), h('option', { value: 'xfs' }, 'XFS'));
  const label = h('input', { type: 'text', value: 'disk-' + d.name, maxlength: 16 });
  const confirmIn = h('input', { type: 'text', placeholder: d.name, autocomplete: 'off' });
  modal({
    title: 'Formater ' + d.path,
    body: h('form', { onsubmit: (e) => e.preventDefault() },
      h('div', { class: 'warning-box' }, h('strong', {}, 'Toutes les données de ce disque seront effacées. '), 'Cette opération est irréversible.'),
      field('Système de fichiers', fs),
      field('Étiquette', label, 'Lettres, chiffres, _ et -, 16 caractères max (12 caractères max en XFS)'),
      field(h('span', {}, 'Tape ', h('code', {}, d.name), ' pour confirmer'), confirmIn)),
    actions: [
      { label: 'Annuler' },
      {
        label: 'Formater', class: 'danger solid',
        run: async () => {
          await api('POST', `/api/disks/${encodeURIComponent(d.name)}/format`, { fs: fs.value, label: label.value.trim(), confirm: confirmIn.value.trim() });
          toast(`${d.path} formaté`, 'ok');
          rerender();
        },
      },
    ],
  });
}

Views.storage = async (root) => {
  const st = await api('GET', '/api/storage');
  const pool = st.pool.usage;
  const roles = {};
  const selects = st.candidates.map((c) => {
    const sel = h('select', {},
      h('option', { value: 'none' }, 'Non utilisé'),
      h('option', { value: 'data' }, 'Données'),
      h('option', { value: 'parity' }, 'Parité'));
    sel.value = c.role;
    roles[c.uuid] = sel;
    return sel;
  });

  const save = async () => {
    const data = st.candidates.filter((c) => roles[c.uuid].value === 'data').map((c) => c.uuid);
    const parity = st.candidates.filter((c) => roles[c.uuid].value === 'parity').map((c) => c.uuid);
    const ok = await confirmDialog('Appliquer la configuration du pool',
      `${data.length} disque(s) de données et ${parity.length} de parité. Le pool sera remonté : les transferts en cours seront interrompus.`,
      'Appliquer', false);
    if (!ok) return;
    await action(() => api('PUT', '/api/storage', { data, parity }), 'Pool mis à jour');
    rerender();
  };

  const runSnap = async (act) => {
    const r = await action(() => api('POST', '/api/storage/snapraid/' + act));
    location.hash = '#/jobs/' + r.job;
  };

  const syncCb = h('input', { type: 'checkbox', checked: st.schedule.sync_daily, disabled: !st.snapraid_configured });
  const scrubCb = h('input', { type: 'checkbox', checked: st.schedule.scrub_weekly, disabled: !st.snapraid_configured });
  const saveSchedule = () => action(() => api('POST', '/api/storage/schedule', { sync_daily: syncCb.checked, scrub_weekly: scrubCb.checked }), 'Planification enregistrée')
    .catch(() => rerender());
  syncCb.addEventListener('change', saveSchedule);
  scrubCb.addEventListener('change', saveSchedule);

  const memberRow = (m, role) => {
    const u = m.usage;
    const p = u ? pct(u.used, u.total) : 0;
    return h('tr', {},
      h('td', {}, h('strong', {}, m.mount), h('div', { class: 'sub' }, m.label || m.uuid)),
      h('td', {}, badge(role === 'data' ? 'Données' : 'Parité', role === 'data' ? 'ok' : 'accent')),
      h('td', { style: { minWidth: '180px' } }, u ? [bar(p), h('div', { class: 'sub' }, `${fmtSize(u.used)} / ${fmtSize(u.total)}`)] : h('span', { class: 'sub' }, 'Non monté')));
  };

  fill(root, 
    pageHead('Stockage', 'Disques fusionnés par mergerfs dans /srv/pool, protégés par la parité SnapRAID'),
    h('div', { class: 'grid wide' },
      h('div', { class: 'card' },
        h('div', { class: 'card-head' }, h('h2', {}, 'Pool ' + st.pool.mount),
          st.parity.length ? badge(`Protégé (${st.parity.length} parité${st.parity.length > 1 ? 's' : ''})`, 'ok') : badge('Non protégé', 'warn')),
        pool
          ? [h('div', { class: 'big' }, fmtSize(pool.avail) + ' libres'), bar(pct(pool.used, pool.total)),
            h('div', { class: 'muted small' }, `${fmtSize(pool.used)} utilisés sur ${fmtSize(pool.total)}`)]
          : h('p', { class: 'muted' }, "Le pool n'est pas encore créé. Choisis des disques ci-dessous.")),
      h('div', { class: 'card' },
        h('div', { class: 'card-head' }, h('h2', {}, 'SnapRAID')),
        st.snapraid_configured
          ? h('div', { class: 'row' },
            h('button', { class: 'primary', onclick: () => runSnap('sync') }, 'Synchroniser'),
            h('button', { onclick: () => runSnap('scrub') }, 'Vérifier (scrub)'),
            h('button', { onclick: () => runSnap('status') }, 'État'),
            h('button', { onclick: () => runSnap('diff') }, 'Différences'),
            h('button', { onclick: () => runSnap('smart') }, 'SMART'))
          : h('p', { class: 'muted' }, 'Ajoute au moins un disque de parité pour activer SnapRAID.'),
        h('div', { style: { marginTop: '16px', display: 'grid', gap: '10px' } },
          check('Synchronisation quotidienne', syncCb, 'Tous les jours à 3 h'),
          check('Vérification hebdomadaire', scrubCb, 'Le dimanche à 5 h, 10 % des données à chaque passage')))),
    st.data.length || st.parity.length
      ? h('div', { class: 'card', style: { marginTop: '16px' } },
        h('div', { class: 'card-head' }, h('h2', {}, 'Disques du pool')),
        h('div', { class: 'table-wrap' }, h('table', {},
          h('tbody', {}, st.data.map((m) => memberRow(m, 'data')), st.parity.map((m) => memberRow(m, 'parity'))))))
      : null,
    h('div', { class: 'card', style: { marginTop: '16px' } },
      h('div', { class: 'card-head' },
        h('div', {}, h('h2', {}, 'Attribution des disques'),
          h('div', { class: 'muted small' }, 'Partitions ext4/XFS hors disque système. Formate un disque vide depuis la page Disques.')),
        h('button', { class: 'primary', onclick: save, disabled: !st.candidates.length }, 'Appliquer')),
      st.candidates.length
        ? h('div', { class: 'table-wrap' }, h('table', {},
          h('thead', {}, h('tr', {}, ['Partition', 'Taille', 'Système de fichiers', 'Rôle'].map((t) => h('th', {}, t)))),
          h('tbody', {}, st.candidates.map((c, i) => h('tr', {},
            h('td', {}, h('strong', {}, '/dev/' + c.partition), h('div', { class: 'sub' }, [c.model, c.label].filter(Boolean).join(' · '))),
            h('td', {}, fmtSize(c.size)),
            h('td', {}, c.fstype),
            h('td', { style: { width: '200px' } }, selects[i]))))))
        : h('div', { class: 'empty' }, 'Aucune partition éligible. Formate un disque depuis la page Disques.'),
      h('p', { class: 'muted small' }, 'Règle SnapRAID : chaque disque de parité doit être au moins aussi grand que le plus gros disque de données.')));
};

Views.shares = async (root) => {
  const [shares, users] = await Promise.all([api('GET', '/api/shares'), api('GET', '/api/users')]);
  const access = (s) => (s.guest ? badge('Invités', 'warn') : s.users.length ? s.users.join(', ') : 'Tous les utilisateurs');

  fill(root, 
    pageHead('Partages', 'Dossiers du pool accessibles sur le réseau',
      h('button', { class: 'primary', onclick: () => shareModal(null, users) }, 'Nouveau partage')),
    h('div', { class: 'card' },
      shares.length
        ? h('div', { class: 'table-wrap' }, h('table', {},
          h('thead', {}, h('tr', {}, ['Nom', 'Protocoles', 'Accès', ''].map((t) => h('th', {}, t)))),
          h('tbody', {}, shares.map((s) => h('tr', {},
            h('td', {}, h('strong', {}, s.name), h('div', { class: 'sub' }, '/srv/pool/' + s.name + (s.comment ? ' · ' + s.comment : ''))),
            h('td', {}, h('div', { class: 'badges' },
              s.smb ? badge('SMB', 'accent') : null,
              s.nfs ? badge('NFS', 'accent') : null,
              s.read_only ? badge('Lecture seule', 'warn') : null,
              s.recycle ? badge('Corbeille') : null)),
            h('td', {}, access(s)),
            h('td', {}, h('div', { class: 'actions' },
              h('button', { class: 'sm', onclick: () => shareModal(s, users) }, 'Modifier'),
              h('button', {
                class: 'sm danger',
                onclick: async () => {
                  if (!(await confirmDialog('Supprimer le partage ' + s.name, `Le partage réseau disparaît, mais les fichiers restent dans /srv/pool/${s.name}.`, 'Supprimer'))) return;
                  await action(() => api('DELETE', '/api/shares/' + encodeURIComponent(s.name)), 'Partage supprimé');
                  rerender();
                },
              }, 'Supprimer'))))))))
        : h('div', { class: 'empty' }, 'Aucun partage pour le moment.')));
};

function shareModal(s, users) {
  const edit = !!s;
  s = s || { name: '', comment: '', smb: true, nfs: false, nfs_clients: '192.168.1.0/24', read_only: false, guest: false, users: [], recycle: true };
  const name = h('input', { type: 'text', value: s.name, disabled: edit, maxlength: 32 });
  const comment = h('input', { type: 'text', value: s.comment, maxlength: 80 });
  const smb = h('input', { type: 'checkbox', checked: s.smb });
  const nfs = h('input', { type: 'checkbox', checked: s.nfs });
  const nfsClients = h('input', { type: 'text', value: s.nfs_clients || '192.168.1.0/24' });
  const ro = h('input', { type: 'checkbox', checked: s.read_only });
  const guest = h('input', { type: 'checkbox', checked: s.guest });
  const recycle = h('input', { type: 'checkbox', checked: s.recycle });
  const userBoxes = users.map((u) => [u, h('input', { type: 'checkbox', checked: s.users.includes(u) })]);
  const nfsField = field('Clients NFS autorisés', nfsClients, 'Adresses ou réseaux séparés par des espaces');
  const usersSet = h('fieldset', {}, h('legend', {}, 'Utilisateurs autorisés'),
    userBoxes.length
      ? [h('div', { class: 'muted small' }, 'Aucune case cochée = tous les utilisateurs NAS.'), userBoxes.map(([u, cb]) => check(u, cb))]
      : h('div', { class: 'muted small' }, 'Aucun utilisateur NAS : crée-en dans la page Utilisateurs.'));
  const sync = () => {
    nfsField.style.display = nfs.checked ? '' : 'none';
    usersSet.style.display = guest.checked ? 'none' : '';
  };
  nfs.addEventListener('change', sync);
  guest.addEventListener('change', sync);
  sync();

  modal({
    title: edit ? 'Modifier ' + s.name : 'Nouveau partage',
    body: h('form', { onsubmit: (e) => e.preventDefault() },
      field('Nom', name, edit ? 'Le nom ne peut pas être changé' : 'Crée le dossier /srv/pool/<nom>'),
      field('Description', comment),
      h('fieldset', {}, h('legend', {}, 'Protocoles'),
        check('SMB', smb, 'Windows, macOS, Linux'),
        check('NFS', nfs, 'Linux, Proxmox, Kodi'),
        nfsField),
      h('fieldset', {}, h('legend', {}, 'Options'),
        check('Lecture seule', ro),
        check('Accès invité (SMB)', guest, "N'importe qui sur le réseau, sans mot de passe"),
        check('Corbeille réseau', recycle, 'Les fichiers supprimés vont dans .recycle')),
      usersSet),
    actions: [
      { label: 'Annuler' },
      {
        label: edit ? 'Enregistrer' : 'Créer', class: 'primary',
        run: async () => {
          const body = {
            name: name.value.trim(), comment: comment.value.trim(), smb: smb.checked, nfs: nfs.checked,
            nfs_clients: nfsClients.value.trim(), read_only: ro.checked, guest: guest.checked, recycle: recycle.checked,
            users: guest.checked ? [] : userBoxes.filter(([, cb]) => cb.checked).map(([u]) => u),
          };
          if (edit) await api('PUT', '/api/shares/' + encodeURIComponent(s.name), body);
          else await api('POST', '/api/shares', body);
          toast(edit ? 'Partage mis à jour' : 'Partage créé', 'ok');
          rerender();
        },
      },
    ],
  });
}

Views.users = async (root) => {
  const details = await api('GET', '/api/users/details');
  const users = details.map((d) => d.name);
  const info = Object.fromEntries(details.map((d) => [d.name, d]));
  const pwModal = (u) => {
    const pw = h('input', { type: 'password', autocomplete: 'new-password', minlength: MIN_PASSWORD });
    const nameIn = u ? null : h('input', { type: 'text', autocomplete: 'off', maxlength: 32 });
    modal({
      title: u ? 'Mot de passe de ' + u : 'Nouvel utilisateur',
      body: h('form', { onsubmit: (e) => e.preventDefault() },
        nameIn ? field('Nom', nameIn, 'Minuscules, chiffres, _ et -') : null,
        field('Mot de passe', pw, MIN_PASSWORD + ' caractères minimum : partages SMB et application PrivaNAS (PC/Mac)')),
      actions: [
        { label: 'Annuler' },
        {
          label: u ? 'Changer' : 'Créer', class: 'primary',
          run: async () => {
            // Les boutons de la modale ne soumettent pas le formulaire : minlength n'est pas vérifié par le navigateur.
            if ([...pw.value].length < MIN_PASSWORD) throw new Error(`Le mot de passe doit faire au moins ${MIN_PASSWORD} caractères`);
            if (u) await api('POST', `/api/users/${encodeURIComponent(u)}/password`, { password: pw.value });
            else await api('POST', '/api/users', { username: nameIn.value.trim(), password: pw.value });
            toast(u ? 'Mot de passe changé' : 'Utilisateur créé', 'ok');
            rerender();
          },
        },
      ],
    });
  };
  fill(root, 
    pageHead('Utilisateurs', 'Chaque compte a son dossier personnel privé et peut se connecter aux partages et à l\'application PrivaNAS',
      h('button', { class: 'primary', onclick: () => pwModal(null) }, 'Nouvel utilisateur')),
    h('div', { class: 'card' },
      users.length
        ? h('div', { class: 'table-wrap' }, h('table', {},
          h('tbody', {}, users.map((u) => h('tr', {},
            h('td', {}, h('strong', {}, u), h('div', { class: 'sub' }, 'Dossier perso : ' + info[u].home + ' · SMB : \\\\' + (state.auth.hostname || 'NAS') + '\\' + u)),
            h('td', {}, info[u].app_access
              ? badge('Application : OK', 'ok')
              : h('span', { title: 'Redéfinis le mot de passe pour activer la connexion à l\'application' }, badge('Application : mot de passe à redéfinir', 'warn'))),
            h('td', {}, h('div', { class: 'actions' },
              h('button', { class: 'sm', onclick: () => pwModal(u) }, 'Mot de passe'),
              h('button', {
                class: 'sm danger',
                onclick: async () => {
                  if (!(await confirmDialog('Supprimer ' + u, "Le compte ne pourra plus accéder aux partages. Ses fichiers sont conservés.", 'Supprimer'))) return;
                  await action(() => api('DELETE', '/api/users/' + encodeURIComponent(u)), 'Utilisateur supprimé');
                  rerender();
                },
              }, 'Supprimer'))))))))
        : h('div', { class: 'empty' }, 'Aucun utilisateur NAS.')));
};

Views.containers = async (root) => {
  const [list, images, shares, ifaces] = await Promise.all([
    api('GET', '/api/containers'), api('GET', '/api/containers/images'), api('GET', '/api/shares'),
    api('GET', '/api/containers/interfaces').catch(() => []),
  ]);
  const shareNames = shares.map((s) => s.name);
  const act = async (c, a) => {
    if (a === 'destroy') {
      const typed = h('input', { type: 'text', placeholder: c.name, autocomplete: 'off' });
      modal({
        title: 'Supprimer le conteneur ' + c.name,
        body: h('form', { onsubmit: (e) => e.preventDefault() },
          h('div', { class: 'warning-box' }, 'Le conteneur et tout son système de fichiers seront effacés. Les dossiers partagés montés dedans ne sont pas touchés.'),
          field(h('span', {}, 'Tape ', h('code', {}, c.name), ' pour confirmer'), typed)),
        actions: [{ label: 'Annuler' }, {
          label: 'Supprimer', class: 'danger solid',
          run: async () => {
            if (typed.value.trim() !== c.name) throw new Error('Nom incorrect');
            await api('POST', `/api/containers/${encodeURIComponent(c.name)}/destroy`);
            toast('Conteneur supprimé', 'ok');
            rerender();
          },
        }],
      });
      return;
    }
    await action(() => api('POST', `/api/containers/${encodeURIComponent(c.name)}/${a}`), 'Fait');
    rerender();
  };

  const settings = (c) => {
    const isNew = !c;
    c = c || { name: '', autostart: true, memory_mb: 1024, mounts: [] };
    const name = h('input', { type: 'text', value: c.name, maxlength: 32, disabled: !isNew });
    const byDistro = {};
    images.catalog.forEach((e) => (byDistro[e.distro] = byDistro[e.distro] || []).push(e));
    const image = h('select', {},
      images.templates.length
        ? h('optgroup', { label: 'Mes modèles' }, images.templates.map((t) => h('option', { value: t.id }, t.name)))
        : null,
      Object.entries(byDistro).map(([d, list]) =>
        h('optgroup', { label: d.charAt(0).toUpperCase() + d.slice(1) }, list.map((e) => h('option', { value: e.id }, `${d} ${e.release}`)))));
    if (images.catalog.some((e) => e.id === 'lxc:debian:trixie')) image.value = 'lxc:debian:trixie';
    const mem = h('input', { type: 'number', min: 0, step: 128, value: c.memory_mb });
    const auto = h('input', { type: 'checkbox', checked: c.autostart });
    const startNow = h('input', { type: 'checkbox', checked: true });
    const boxes = shareNames.map((s) => [s, h('input', { type: 'checkbox', checked: c.mounts.includes(s) })]);
    const net = netSection(c.net, ifaces);
    modal({
      large: true,
      title: isNew ? 'Nouveau conteneur LXC' : 'Réglages de ' + c.name,
      body: h('form', { onsubmit: (e) => e.preventDefault() },
        field('Nom', name, isNew ? 'Commence par une lettre : lettres, chiffres, _ et -' : null),
        isNew ? field('Image', image, images.catalog_error
          ? 'Catalogue en ligne indisponible : ' + images.catalog_error
          : 'Catalogue images.linuxcontainers.org ou tes propres modèles (carte « Modèles »)') : null,
        field('Limite mémoire (Mio)', mem, '0 = sans limite'),
        h('fieldset', {}, h('legend', {}, 'Démarrage'),
          check('Démarrer avec le NAS', auto),
          isNew ? check('Démarrer après la création', startNow) : null),
        h('fieldset', {}, h('legend', {}, 'Dossiers partagés montés dans /mnt'),
          boxes.length ? boxes.map(([s, cb]) => check(s, cb, '/srv/pool/' + s + ' → /mnt/' + s))
            : h('div', { class: 'muted small' }, 'Aucun partage : crée-en un dans la page Partages.')),
        net.el),
      actions: [{ label: 'Annuler' }, {
        label: isNew ? 'Créer' : 'Enregistrer', class: 'primary',
        run: async () => {
          const body = {
            autostart: auto.checked,
            memory_mb: Number(mem.value) || 0,
            mounts: boxes.filter(([, cb]) => cb.checked).map(([s]) => s),
            net: net.value(),
          };
          if (isNew) {
            const r = await api('POST', '/api/containers', { ...body, name: name.value.trim(), image: image.value, start: startNow.checked });
            location.hash = '#/jobs/' + r.job;
          } else {
            const r = await api('PUT', '/api/containers/' + encodeURIComponent(c.name), body);
            toast(r.restart_needed ? 'Enregistré : redémarre le conteneur pour appliquer' : 'Enregistré', 'ok');
            rerender();
          }
        },
      }],
    });
  };

  const stateBadge = (s) => (s === 'RUNNING' ? badge('En marche', 'ok') : s === 'STOPPED' ? badge('Arrêté') : badge(s, 'warn'));

  fill(root,
    pageHead('Conteneurs', 'Conteneurs Linux légers (LXC) pour héberger tes services sur le NAS',
      h('button', { class: 'primary', onclick: () => settings(null) }, 'Nouveau conteneur')),
    h('div', { class: 'card' },
      list.length
        ? h('div', { class: 'table-wrap' }, h('table', {},
          h('thead', {}, h('tr', {}, ['Conteneur', 'État', 'Adresse', 'Ressources', ''].map((t) => h('th', {}, t)))),
          h('tbody', {}, list.map((c) => h('tr', {},
            h('td', {}, h('strong', {}, c.name), h('div', { class: 'sub' }, c.image)),
            h('td', {}, stateBadge(c.state)),
            h('td', {}, c.ipv4.length ? c.ipv4.join(', ') : h('span', { class: 'sub' }, '—'),
              c.net ? h('div', { class: 'sub' },
                (c.net.mode === 'lan' ? 'Réseau local (' + c.net.link + ')' : 'Réseau interne') + (c.net.ipv4 === 'static' ? ' · IP fixe' : ' · DHCP'),
                c.net.tun ? ' · VPN' : '',
                (c.net.forwards || []).map((f) => ` · :${f.host_port}→${f.ct_port}/${f.proto}`).join('')) : null),
            h('td', {}, h('div', { class: 'badges' },
              c.autostart ? badge('Auto', 'accent') : null,
              badge(c.memory_mb ? c.memory_mb + ' Mio' : 'Mémoire illimitée'),
              c.mounts.map((m) => badge('/mnt/' + m)))),
            h('td', {}, h('div', { class: 'actions' },
              c.state === 'RUNNING'
                ? [h('a', { class: 'btn sm primary', href: '#/terminal/' + encodeURIComponent(c.name) }, '›_ Console'),
                  h('button', { class: 'sm', onclick: () => act(c, 'restart') }, 'Redémarrer'),
                  h('button', { class: 'sm', onclick: () => act(c, 'stop') }, 'Arrêter')]
                : h('button', { class: 'sm', onclick: () => act(c, 'start') }, 'Démarrer'),
              c.managed ? h('button', { class: 'sm', onclick: () => settings(c) }, 'Réglages') : null,
              h('button', { class: 'sm danger', onclick: () => act(c, 'destroy') }, 'Supprimer'))))))))
        : h('div', { class: 'empty' }, 'Aucun conteneur. Crée-en un pour installer Jellyfin, Nextcloud, Pi-hole…')),
    h('p', { class: 'muted small' }, 'Console : clique sur « Console » à côté d\'un conteneur en marche pour ouvrir un shell root dedans, directement dans le navigateur. Réseau interne : 10.0.3.0/24 avec accès Internet ; réseau local : adresse propre sur ta box. Les changements de réseau s\'appliquent au prochain redémarrage du conteneur.'),
    templatesCard(images.templates));
};

Views.vms = async (root) => {
  const [r, isos, ifaces] = await Promise.all([
    api('GET', '/api/vms'), api('GET', '/api/vms/isos'), api('GET', '/api/containers/interfaces').catch(() => []),
  ]);
  const stateBadge = (s) => (s === 'running' ? badge('En marche', 'ok') : s === 'shut off' ? badge('Éteinte') : badge(s, 'warn'));
  const act = async (vm, a, label) => { await action(() => api('POST', `/api/vms/${encodeURIComponent(vm.name)}/${a}`), label); rerender(); };

  const editor = (vm) => {
    const isNew = !vm;
    vm = vm || { name: '', vcpus: Math.min(2, r.host_cpus), memory_mb: 2048, disk_gb: 32, iso: isos[0] ? isos[0].name : null, uefi: false, windows: false, autostart: false, net: { mode: 'nat', link: '' } };
    const name = h('input', { type: 'text', value: vm.name, maxlength: 32, disabled: !isNew });
    const cpus = h('input', { type: 'number', min: 1, max: r.host_cpus * 2, value: vm.vcpus });
    const mem = h('input', { type: 'number', min: 256, step: 256, value: vm.memory_mb });
    const disk = h('input', { type: 'number', min: 1, value: vm.disk_gb, disabled: !isNew });
    const iso = h('select', {}, h('option', { value: '' }, '— Aucune (démarrer sur le disque) —'), isos.map((i) => h('option', { value: i.name }, i.name)));
    iso.value = vm.iso || '';
    const uefi = h('input', { type: 'checkbox', checked: vm.uefi, disabled: !isNew });
    const win = h('input', { type: 'checkbox', checked: vm.windows, disabled: !isNew });
    const auto = h('input', { type: 'checkbox', checked: vm.autostart });
    const startNow = h('input', { type: 'checkbox', checked: true });
    const mode = h('select', {}, h('option', { value: 'nat' }, 'Réseau interne (NAT via le NAS)'), h('option', { value: 'lan' }, 'Réseau local (adresse sur ta box)'));
    mode.value = vm.net.mode;
    const link = h('select', {}, ifaces.map((i) => h('option', { value: i }, i)));
    if (vm.net.link) link.value = vm.net.link;
    const linkField = field('Interface du NAS', link);
    const sync = () => { linkField.style.display = mode.value === 'lan' ? '' : 'none'; };
    mode.addEventListener('change', sync);
    sync();
    modal({
      large: true,
      title: isNew ? 'Nouvelle machine virtuelle' : 'Réglages de ' + vm.name,
      body: h('form', { onsubmit: (e) => e.preventDefault() },
        field('Nom', name),
        h('div', { class: 'grid' }, field('Processeurs', cpus, `Le NAS en a ${r.host_cpus}`), field('Mémoire (Mio)', mem), field('Disque (Go)', disk, isNew ? 'Fichier qcow2 dans /srv/pool/vms' : 'Taille fixée à la création')),
        field('ISO d\'installation', iso, isos.length ? 'Ajoute des ISO dans la carte « Images ISO »' : 'Aucune ISO : ajoute-en une dans la carte « Images ISO »'),
        h('fieldset', {}, h('legend', {}, 'Matériel'),
          check('UEFI', uefi, 'Nécessaire pour Windows 11 et certains systèmes récents'),
          check('Compatibilité Windows', win, 'Disque SATA et carte réseau Intel : Windows s\'installe sans pilotes supplémentaires')),
        h('fieldset', {}, h('legend', {}, 'Réseau'), field('Connexion', mode), linkField),
        h('fieldset', {}, h('legend', {}, 'Démarrage'), check('Démarrer avec le NAS', auto), isNew ? check('Démarrer après la création', startNow) : null)),
      actions: [{ label: 'Annuler' }, {
        label: isNew ? 'Créer' : 'Enregistrer', class: 'primary',
        run: async () => {
          const net = { mode: mode.value, link: mode.value === 'lan' ? link.value : '' };
          if (isNew) {
            await api('POST', '/api/vms', {
              name: name.value.trim(), vcpus: Number(cpus.value), memory_mb: Number(mem.value), disk_gb: Number(disk.value),
              iso: iso.value || null, uefi: uefi.checked, windows: win.checked, autostart: auto.checked, net, start: startNow.checked,
            });
            toast('Machine virtuelle créée', 'ok');
          } else {
            const res = await api('PUT', '/api/vms/' + encodeURIComponent(vm.name), { vcpus: Number(cpus.value), memory_mb: Number(mem.value), iso: iso.value || null, autostart: auto.checked, net });
            toast(res.restart_needed ? 'Enregistré : éteins puis rallume la VM pour appliquer' : 'Enregistré', 'ok');
          }
          rerender();
        },
      }],
    });
  };

  const remove = (vm) => {
    const typed = h('input', { type: 'text', placeholder: vm.name, autocomplete: 'off' });
    modal({
      title: 'Supprimer la VM ' + vm.name,
      body: h('form', { onsubmit: (e) => e.preventDefault() },
        h('div', { class: 'warning-box' }, 'La VM est arrêtée et son disque (', h('code', {}, `/srv/pool/vms/${vm.name}.qcow2`), ') est effacé définitivement.'),
        field(h('span', {}, 'Tape ', h('code', {}, vm.name), ' pour confirmer'), typed)),
      actions: [{ label: 'Annuler' }, {
        label: 'Supprimer', class: 'danger solid',
        run: async () => {
          if (typed.value.trim() !== vm.name) throw new Error('Nom incorrect');
          await api('DELETE', '/api/vms/' + encodeURIComponent(vm.name));
          toast('VM supprimée', 'ok');
          rerender();
        },
      }],
    });
  };

  // Carte des images ISO.
  const isoFile = h('input', { type: 'file', accept: '.iso' });
  const isoProgress = h('div', { class: 'muted small' });
  const isoUrl = h('input', { type: 'text', placeholder: 'https://cdimage.debian.org/…/debian-13-amd64-netinst.iso' });
  const sendIso = () => {
    const f = isoFile.files[0];
    if (!f) return toast('Choisis une ISO', 'error');
    const xhr = new XMLHttpRequest();
    xhr.open('PUT', '/api/vms/isos/' + encodeURIComponent(f.name));
    xhr.upload.onprogress = (e) => { if (e.lengthComputable) isoProgress.textContent = `Envoi : ${Math.round((e.loaded / e.total) * 100)} % (${fmtSize(e.loaded)} / ${fmtSize(e.total)})`; };
    xhr.onload = () => {
      if (xhr.status < 300) { toast('ISO ajoutée', 'ok'); rerender(); return; }
      let m = ''; try { m = JSON.parse(xhr.responseText).error; } catch { /* vide */ }
      isoProgress.textContent = '';
      toast(m || 'Échec de l\'envoi', 'error');
    };
    xhr.onerror = () => { isoProgress.textContent = ''; toast('Échec de l\'envoi (connexion interrompue)', 'error'); };
    xhr.send(f);
  };

  fill(root,
    pageHead('Machines virtuelles', 'Windows, Linux… avec console écran dans le navigateur',
      h('button', { class: 'primary', disabled: !r.installed || !r.pool, onclick: () => editor(null) }, 'Nouvelle VM')),
    !r.installed ? h('div', { class: 'banner' }, 'Les outils de virtualisation (QEMU, libvirt) ne sont pas encore installés sur ce NAS.') : null,
    r.installed && !r.kvm ? h('div', { class: 'banner' }, '⚠ La virtualisation matérielle est désactivée dans le BIOS (option « SVM Mode » / « AMD-V » ou « Intel VT-x »). Les VM fonctionnent, mais en émulation, donc très lentement. Active-la dans le BIOS puis redémarre le NAS.') : null,
    !r.pool ? h('div', { class: 'banner' }, 'Crée d\'abord le pool de stockage : les disques et ISO des VM y sont rangés.') : null,
    h('div', { class: 'card' },
      r.vms.length
        ? h('div', { class: 'table-wrap' }, h('table', {},
          h('thead', {}, h('tr', {}, ['Machine', 'État', 'Ressources', 'ISO', ''].map((t) => h('th', {}, t)))),
          h('tbody', {}, r.vms.map((vm) => h('tr', {},
            h('td', {}, h('strong', {}, vm.name), h('div', { class: 'sub' }, (vm.net.mode === 'lan' ? 'Réseau local (' + vm.net.link + ')' : 'Réseau interne') + (vm.windows ? ' · Windows' : '') + (vm.uefi ? ' · UEFI' : ''))),
            h('td', {}, stateBadge(vm.state)),
            h('td', {}, h('div', { class: 'badges' }, badge(vm.vcpus + ' vCPU'), badge(vm.memory_mb + ' Mio'), badge(vm.disk_gb + ' Go'), vm.autostart ? badge('Auto', 'accent') : null)),
            h('td', {}, vm.iso ? h('span', { class: 'sub' }, vm.iso) : h('span', { class: 'sub' }, '—')),
            h('td', {}, h('div', { class: 'actions' },
              vm.state === 'running'
                ? [h('a', { class: 'btn sm primary', href: '#/vnc/' + encodeURIComponent(vm.name) }, '🖥 Écran'),
                  h('a', { class: 'btn sm', href: '#/terminal/' + encodeURIComponent('vm:' + vm.name) }, '›_ Série'),
                  h('button', { class: 'sm', onclick: () => act(vm, 'shutdown', 'Extinction demandée') }, 'Éteindre'),
                  h('button', { class: 'sm', onclick: () => act(vm, 'reboot', 'Redémarrage demandé') }, 'Redémarrer'),
                  h('button', { class: 'sm danger', onclick: async () => { if (await confirmDialog('Forcer l\'arrêt', 'Équivaut à débrancher la prise : les données non enregistrées dans la VM sont perdues.', 'Forcer')) act(vm, 'destroy', 'VM arrêtée'); } }, 'Forcer')]
                : h('button', { class: 'sm primary', onclick: () => act(vm, 'start', 'VM démarrée') }, 'Démarrer'),
              h('button', { class: 'sm', onclick: () => editor(vm) }, 'Réglages'),
              h('button', { class: 'sm danger', onclick: () => remove(vm) }, 'Supprimer'))))))))
        : h('div', { class: 'empty' }, 'Aucune machine virtuelle.')),
    h('div', { class: 'card', style: { marginTop: '16px' } },
      h('div', { class: 'card-head' }, h('h2', {}, 'Images ISO'), h('span', { class: 'muted small' }, 'Rangées dans /srv/pool/isos')),
      isos.length
        ? h('div', { class: 'table-wrap' }, h('table', {}, h('tbody', {}, isos.map((i) => h('tr', {},
          h('td', {}, h('strong', {}, i.name)), h('td', {}, fmtSize(i.size)),
          h('td', {}, h('div', { class: 'actions' }, h('button', {
            class: 'sm danger',
            onclick: async () => {
              if (!(await confirmDialog('Supprimer ' + i.name, 'L\'image ISO sera effacée du NAS.', 'Supprimer'))) return;
              await action(() => api('DELETE', '/api/vms/isos/' + encodeURIComponent(i.name)), 'ISO supprimée');
              rerender();
            },
          }, 'Supprimer'))))))))
        : h('div', { class: 'empty' }, 'Aucune ISO.'),
      h('div', { class: 'grid wide', style: { marginTop: '12px' } },
        h('fieldset', {}, h('legend', {}, 'Envoyer depuis ton PC'), isoFile, h('div', {}, h('button', { class: 'primary', onclick: sendIso }, 'Envoyer')), isoProgress),
        h('fieldset', {}, h('legend', {}, 'Télécharger depuis une URL'), isoUrl, h('div', {}, h('button', {
          class: 'primary',
          onclick: async () => { const res = await action(() => api('POST', '/api/vms/isos/download', { url: isoUrl.value.trim() })); location.hash = '#/jobs/' + res.job; },
        }, 'Télécharger'))))));
};

/** Charge noVNC à la demande (fichier embarqué dans PrivaNAS). */
function loadNoVnc() {
  if (window.RFB) return Promise.resolve(window.RFB);
  return new Promise((resolve, reject) => {
    const s = document.createElement('script');
    s.src = '/vendor/novnc.js';
    s.onload = () => resolve(window.RFB);
    s.onerror = () => reject(new Error('Impossible de charger noVNC'));
    document.head.append(s);
  });
}

Views.vnc = async (root, arg) => {
  const name = decodeURIComponent(arg || '');
  const screen = h('div', { class: 'vnc' });
  const status = badge('Connexion…', 'warn');
  const setStatus = (t, k) => { status.textContent = t; status.className = 'badge ' + k; };
  let rfb = null;
  fill(root,
    pageHead('Écran de ' + name, 'Clique dans l\'écran pour envoyer le clavier et la souris à la VM.',
      status,
      h('button', { onclick: () => rfb && rfb.sendCtrlAltDel() }, 'Ctrl+Alt+Suppr'),
      h('a', { class: 'btn', href: '#/vms' }, '← Machines virtuelles')),
    screen);
  const RFB = await loadNoVnc();
  // L'utilisateur a pu changer de page pendant le chargement de noVNC.
  if (!root.isConnected) return;
  rfb = new RFB(screen, (location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/api/vms/' + encodeURIComponent(name) + '/vnc', { wsProtocols: ['binary'] });
  rfb.scaleViewport = true;
  rfb.resizeSession = false;
  rfb.addEventListener('connect', () => setStatus('Connecté', 'ok'));
  rfb.addEventListener('disconnect', (e) => setStatus(e.detail.clean ? 'Déconnecté' : 'Connexion perdue', 'danger'));
  state.cleanup = () => { try { rfb.disconnect(); } catch { /* déjà fermé */ } };
};

Views.files = async (root, arg) => {
  const path = arg ? decodeURIComponent(arg) : '/';
  const go = (p) => { location.hash = '#/files/' + encodeURIComponent(p); };
  const join = (d, n) => (d === '/' ? '/' + n : d.replace(/\/$/, '') + '/' + n);
  const r = await api('GET', '/api/files?path=' + encodeURIComponent(path));
  const atRoot = path === '/';
  // Racine des dossiers perso : on ne peut qu'y naviguer (le backend exige un dossier d'utilisateur).
  const atHomes = path === '/~homes';
  // r.writable est faux sur un partage en lecture seule (absent à la racine).
  const readOnly = atRoot || atHomes || r.writable === false;
  const progress = h('div', { class: 'muted small' });

  const upload = (files) => {
    if (atRoot || atHomes) return toast('Ouvre d\'abord un dossier', 'error');
    if (readOnly) return toast('Ce dossier est en lecture seule', 'error');
    const list = [...files];
    let i = 0, sent = 0;
    const fail = (m) => { progress.textContent = ''; toast(m || 'Échec de l\'envoi', 'error'); rerender(); };
    const send = (f, overwrite) => {
      const xhr = new XMLHttpRequest();
      xhr.open('PUT', '/api/files/upload?path=' + encodeURIComponent(join(path, f.name)) + (overwrite ? '&overwrite=true' : ''));
      xhr.upload.onprogress = (e) => { if (e.lengthComputable) progress.textContent = `Envoi de ${f.name} (${i}/${list.length}) : ${Math.round((e.loaded / e.total) * 100)} %`; };
      xhr.onload = async () => {
        if (xhr.status === 409 && !overwrite) {
          if (await confirmDialog('Remplacer ?', `« ${f.name} » existe déjà dans ce dossier. Le remplacer par le fichier envoyé ?`, 'Remplacer')) return send(f, true);
          return next();
        }
        if (xhr.status >= 300) { let m = ''; try { m = JSON.parse(xhr.responseText).error; } catch { /* vide */ } return fail(m); }
        sent += 1;
        next();
      };
      xhr.onerror = () => fail('Échec de l\'envoi (connexion interrompue)');
      xhr.send(f);
    };
    const next = () => {
      if (i >= list.length) { progress.textContent = ''; toast(`${sent} fichier(s) envoyé(s)`, 'ok'); rerender(); return; }
      send(list[i++], false);
    };
    next();
  };
  const picker = h('input', { type: 'file', multiple: true, style: { display: 'none' } });
  picker.addEventListener('change', () => upload(picker.files));

  const ask = (title, label, value) => new Promise((resolve) => {
    const input = h('input', { type: 'text', value });
    modal({ title, body: h('form', { onsubmit: (e) => e.preventDefault() }, field(label, input)),
      actions: [{ label: 'Annuler', run: () => resolve(null) }, { label: 'Valider', class: 'primary', run: () => resolve(input.value.trim()) }] });
  });

  const parts = path.split('/').filter(Boolean);
  const label0 = (n) => (r.entries && atRoot ? n : n === '~homes' ? 'Dossiers personnels' : n);
  const crumbs = [h('a', { href: '#/files/' + encodeURIComponent('/') }, 'Racine')];
  parts.forEach((p, k) => {
    crumbs.push(h('span', { class: 'muted' }, ' › '));
    crumbs.push(h('a', { href: '#/files/' + encodeURIComponent('/' + parts.slice(0, k + 1).join('/')) }, k === 0 ? label0(p) : p));
  });

  const icon = (e) => (e.share ? '🗄️' : e.dir ? '📁' : '📄');
  const card = h('div', { class: 'card filedrop' },
    r.entries.length
      ? h('div', { class: 'table-wrap' }, h('table', {},
        h('thead', {}, h('tr', {}, ['Nom', 'Taille', 'Modifié', ''].map((t) => h('th', {}, t)))),
        h('tbody', {}, r.entries.map((e) => {
          const full = join(path, e.name);
          return h('tr', { ondblclick: () => e.dir && go(full) },
            h('td', {}, e.dir
              ? h('a', { href: '#/files/' + encodeURIComponent(full) }, icon(e), ' ', e.label || e.name)
              : h('span', {}, icon(e), ' ', e.name)),
            h('td', {}, e.dir ? '—' : fmtSize(e.size)),
            h('td', {}, fmtDate(e.modified)),
            h('td', {}, h('div', { class: 'actions' },
              !e.dir ? h('a', { class: 'btn sm', href: '/api/files/download?path=' + encodeURIComponent(full) }, 'Télécharger') : null,
              !readOnly ? h('button', {
                class: 'sm',
                onclick: async () => {
                  const nn = await ask('Renommer', 'Nouveau nom', e.name);
                  if (!nn || nn === e.name) return;
                  await action(() => api('POST', '/api/files/rename', { from: full, to: join(path, nn) }), 'Renommé');
                  rerender();
                },
              }, 'Renommer') : null,
              !readOnly ? h('button', {
                class: 'sm danger',
                onclick: async () => {
                  if (!(await confirmDialog('Supprimer ' + e.name, e.dir ? 'Le dossier et tout son contenu seront supprimés définitivement.' : 'Le fichier sera supprimé définitivement.', 'Supprimer'))) return;
                  await action(() => api('DELETE', '/api/files?path=' + encodeURIComponent(full)), 'Supprimé');
                  rerender();
                },
              }, 'Supprimer') : null)));
        }))))
      : h('div', { class: 'empty' }, atRoot || atHomes ? 'Aucun dossier.' : readOnly ? 'Dossier vide.' : 'Dossier vide. Glisse des fichiers ici pour les envoyer.'),
    progress);
  // Glisser-déposer depuis l'ordinateur (seulement là où l'on peut écrire). Ailleurs, on absorbe
  // quand même le dépôt pour que le navigateur n'ouvre pas le fichier à la place du NAS.
  card.addEventListener('dragover', (e) => {
    e.preventDefault();
    if (readOnly) e.dataTransfer.dropEffect = 'none';
    else card.classList.add('over');
  });
  card.addEventListener('dragleave', () => card.classList.remove('over'));
  card.addEventListener('drop', (e) => {
    e.preventDefault();
    card.classList.remove('over');
    if (!readOnly && e.dataTransfer.files.length) upload(e.dataTransfer.files);
  });

  fill(root,
    pageHead('Fichiers', !atRoot && !atHomes && r.writable === false ? 'Lecture seule : tu peux parcourir et télécharger, pas modifier.' : null,
      h('button', { disabled: readOnly, onclick: () => picker.click() }, '⇪ Envoyer'),
      h('button', {
        disabled: readOnly,
        onclick: async () => {
          const n = await ask('Nouveau dossier', 'Nom', 'Nouveau dossier');
          if (!n) return;
          await action(() => api('POST', '/api/files/mkdir', { path: join(path, n) }), 'Dossier créé');
          rerender();
        },
      }, '＋ Dossier'),
      picker),
    h('div', { class: 'row', style: { marginBottom: '12px', fontSize: '14px' } }, crumbs),
    card);
};

Views.network = async (root) => {
  const st = await api('GET', '/api/network');
  const plan = st.plan;
  const byName = Object.fromEntries(plan.interfaces.map((i) => [i.name, i]));
  const currentOf = (n) => (st.current.find((c) => c.name === n) || { addresses: [] }).addresses;

  // Bandeau : changement en attente de confirmation.
  const pendingBox = st.pending_confirm
    ? h('div', { class: 'card', style: { borderColor: 'var(--warn)', marginBottom: '14px' } },
      h('div', { class: 'card-head' }, h('h2', {}, 'Changement réseau à confirmer'), badge('Retour arrière automatique', 'warn')),
      h('p', {}, 'Si tu vois cette page, le NAS est joignable avec la nouvelle configuration. Confirme-la, sinon l\'ancienne revient toute seule.'),
      h('div', { class: 'row' },
        h('button', { class: 'primary', onclick: async () => { await action(() => api('POST', '/api/network/confirm'), 'Configuration confirmée'); rerender(); } }, 'Confirmer'),
        h('button', { class: 'danger', onclick: async () => { await action(() => api('POST', '/api/network/rollback'), 'Ancienne configuration restaurée'); rerender(); } }, 'Annuler et revenir en arrière')))
    : null;

  // Une carte par interface.
  const forms = st.interfaces.map((name) => {
    const cur = byName[name];
    const managed = h('input', { type: 'checkbox', checked: !!cur });
    const dhcp = h('input', { type: 'checkbox', checked: cur ? cur.dhcp : true });
    const addrs = h('textarea', { rows: 3, placeholder: '192.168.1.42/24\n203.0.113.10/32' });
    addrs.value = cur ? cur.addresses.join('\n') : '';
    const gw = h('input', { type: 'text', value: cur ? cur.gateway : '', placeholder: '192.168.1.254' });
    const dns = h('input', { type: 'text', value: cur ? cur.dns.join(' ') : '', placeholder: '1.1.1.1 9.9.9.9' });
    const details = h('div', { style: { display: 'grid', gap: '12px' } },
      check('Adresse principale par DHCP (box)', dhcp, 'Décoche pour une IP entièrement fixe'),
      field('Adresses fixes supplémentaires', addrs, 'Une par ligne au format CIDR : IP fixe locale, IP publique (/32)…'),
      field('Passerelle', gw, 'Obligatoire sans DHCP ; vide avec DHCP = celle de la box'),
      field('DNS', dns, 'Séparés par des espaces ; vide = ceux du DHCP'));
    const sync = () => { details.style.display = managed.checked ? 'grid' : 'none'; };
    managed.addEventListener('change', sync);
    sync();
    return {
      name,
      el: h('div', { class: 'card' },
        h('div', { class: 'card-head' }, h('h2', {}, name), h('div', { class: 'badges' }, currentOf(name).map((a) => badge(a, 'accent')))),
        check('Géré par PrivaNAS', managed, 'PrivaNAS devient le seul à configurer cette carte (supprime le double bail DHCP)'),
        details),
      value: () => managed.checked ? {
        name,
        dhcp: dhcp.checked,
        addresses: addrs.value.split(/\s+/).map((s) => s.trim()).filter(Boolean),
        gateway: gw.value.trim(),
        dns: dns.value.trim().split(/[\s,]+/).filter(Boolean),
      } : null,
    };
  });

  // Pare-feu.
  const fwOn = h('input', { type: 'checkbox', checked: plan.firewall.enabled });
  const trusted = h('input', { type: 'text', value: plan.firewall.trusted.join(' '), placeholder: st.private_nets.join(' ') });
  const privNets6 = st.private_nets6 || [];
  const linkLocal6 = st.link_local6 || 'fe80::/10';
  const lan6 = st.lan6_prefixes || [];
  const trusted6 = h('input', { type: 'text', value: (plan.firewall.trusted6 || []).join(' '), placeholder: privNets6.join(' ') });
  // Absent d'une ancienne configuration = activé (valeur par défaut du serveur).
  const lanV6 = h('input', { type: 'checkbox', checked: plan.firewall.lan_ipv6 !== false });
  const ports = h('input', { type: 'text', value: plan.firewall.public_ports.join(' '), placeholder: '443/tcp 51820/udp' });

  const apply = async () => {
    const body = {
      interfaces: forms.map((f) => f.value()).filter(Boolean),
      firewall: {
        enabled: fwOn.checked,
        trusted: trusted.value.trim().split(/[\s,]+/).filter(Boolean),
        trusted6: trusted6.value.trim().split(/[\s,]+/).filter(Boolean),
        lan_ipv6: lanV6.checked,
        public_ports: ports.value.trim().split(/[\s,]+/).filter(Boolean),
      },
    };
    if (!(await confirmDialog('Appliquer la configuration réseau',
      `Si le NAS change d'adresse, ouvre la nouvelle dans les ${st.rollback_secs} secondes et clique « Confirmer ». Sans confirmation, l'ancienne configuration revient automatiquement.`,
      'Appliquer', false))) return;
    try {
      await api('POST', '/api/network/apply', body);
    } catch (e) {
      // La connexion peut tomber si l'adresse change : ce n'est pas forcément une erreur.
      // (Chrome : « Failed to fetch », Firefox : « NetworkError », Safari : « Load failed »).
      if (!(e instanceof TypeError || /Failed to fetch|NetworkError|Load failed/.test(e.message))) return toast(e.message, 'error');
    }
    // Affiche le bandeau « à confirmer » derrière la modale.
    rerender();
    let left = st.rollback_secs;
    const counter = h('strong', {}, left + ' s');
    modal({
      title: 'Configuration appliquée',
      body: h('div', {},
        h('p', {}, 'Retour arrière automatique dans ', counter, ' sans confirmation.'),
        h('p', { class: 'muted small' }, 'Si cette page ne répond plus, ouvre le NAS à sa nouvelle adresse puis va dans Réseau → Confirmer.')),
      actions: [{ label: 'Confirmer maintenant', class: 'primary', run: async () => { await api('POST', '/api/network/confirm'); toast('Configuration confirmée', 'ok'); rerender(); } }],
    });
    const t = setInterval(() => { left -= 1; counter.textContent = Math.max(left, 0) + ' s'; if (left <= 0) clearInterval(t); }, 1000);
  };

  fill(root,
    pageHead('Réseau', 'Adresses du NAS, IP publique et pare-feu',
      h('button', { class: 'primary', onclick: apply, disabled: st.pending_confirm }, 'Appliquer')),
    pendingBox,
    st.ifupdown_active
      ? h('div', { class: 'banner' }, '⚠ Une carte est encore gérée aussi par ifupdown : le NAS reçoit deux adresses DHCP. Coche « Géré par PrivaNAS » sur cette carte pour corriger.')
      : null,
    h('div', { class: 'card' },
      h('dl', { class: 'kv' },
        h('dt', {}, 'Route par défaut'), h('dd', {}, st.default_route ? (st.default_route.via ? `${st.default_route.via} (${st.default_route.dev})` : `directe via ${st.default_route.dev}`) : '—'))),
    h('div', { class: 'grid wide', style: { marginTop: '14px' } }, forms.map((f) => f.el)),
    h('div', { class: 'card', style: { marginTop: '14px' } },
      h('div', { class: 'card-head' }, h('h2', {}, 'Pare-feu'), plan.firewall.enabled ? badge('Actif', 'ok') : badge('Inactif')),
      check('Activer le pare-feu', fwOn, 'Recommandé avant d\'exposer le NAS sur Internet'),
      field('Réseaux de confiance (accès complet : interface, SSH, SMB, NFS)', trusted, 'Vide = réseaux privés (10/8, 172.16/12, 192.168/16)'),
      field('Réseaux IPv6 de confiance', trusted6,
        `Format CIDR, ex. 2a01:e0a:1:2::/64. Vide = adresses locales (ULA) du réseau du NAS${privNets6.length ? ' : ' + privNets6.join(', ') : ' (aucune détectée)'}, hors VPN et Docker. ${linkLocal6} (lien local) est toujours accepté. Les conteneurs et VM n'ont accès qu'au DHCP et au DNS du NAS.`),
      check('Accepter le réseau local IPv6 (préfixes publics de la box)', lanV6,
        'Les machines du réseau local qui ont une adresse IPv6 publique ont un accès complet. Préfixes relus toutes les minutes.'),
      h('p', { class: 'muted small' }, 'Préfixes IPv6 détectés sur les interfaces du NAS : ',
        lan6.length ? lan6.map((p) => badge(p, 'accent')) : 'aucun'),
      field('Ports ouverts à Internet', ports, 'Ex. 443/tcp 51820/udp. Les redirections vers les conteneurs restent actives.'),
      h('p', { class: 'muted small' }, 'Tout le reste venant d\'Internet est bloqué. Pour une IP publique : ajoute-la dans les adresses fixes (/32 si ton hébergeur la route vers le NAS), active le pare-feu et n\'ouvre que le nécessaire.')));
};

Views.terminal = async (root, arg) => {
  const target = arg ? decodeURIComponent(arg) : null;
  const vm = target && target.startsWith('vm:') ? target.slice(3) : null;
  const ct = target && !vm ? target : null;
  const box = h('div', { class: 'term' });
  const status = badge('Connexion…', 'warn');
  fill(root,
    pageHead(vm ? 'Console série de ' + vm : ct ? 'Console de ' + ct : 'Terminal',
      vm ? 'Console texte de la VM (Linux avec console série). Ctrl+] pour la quitter.'
        : ct ? 'Shell à l\'intérieur du conteneur (root). Tape « exit » pour fermer.'
          : 'Console root du NAS (bash). Tout ce que tu tapes s\'exécute en administrateur.',
      status,
      vm ? h('a', { class: 'btn', href: '#/vms' }, '← Machines virtuelles') : ct ? h('a', { class: 'btn', href: '#/containers' }, '← Conteneurs') : null,
      h('button', { onclick: rerender }, 'Reconnecter')),
    box);
  const term = new Terminal({
    cursorBlink: true,
    fontFamily: '"Cascadia Code", Consolas, "DejaVu Sans Mono", monospace',
    fontSize: 14,
    theme: { background: '#111111', foreground: '#e6e6e6', cursor: '#0095d5', selectionBackground: '#0095d566' },
  });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(box);
  fit.fit();
  term.focus();

  const ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/api/shell' + (vm ? '?vm=' + encodeURIComponent(vm) : ct ? '?ct=' + encodeURIComponent(ct) : ''));
  ws.binaryType = 'arraybuffer';
  const sendSize = () => { if (ws.readyState === 1) ws.send('1' + JSON.stringify({ cols: term.cols, rows: term.rows })); };
  const setStatus = (text, kind) => { status.textContent = text; status.className = 'badge ' + kind; };
  ws.onopen = () => { setStatus('Connecté', 'ok'); sendSize(); };
  ws.onmessage = (e) => term.write(typeof e.data === 'string' ? e.data : new Uint8Array(e.data));
  ws.onclose = () => { setStatus('Déconnecté', 'danger'); term.write('\r\n\x1b[90m[session terminée]\x1b[0m\r\n'); };
  term.onData((d) => { if (ws.readyState === 1) ws.send('0' + d); });
  const onResize = () => { fit.fit(); sendSize(); };
  window.addEventListener('resize', onResize);
  state.cleanup = () => {
    window.removeEventListener('resize', onResize);
    ws.close();
    term.dispose();
  };
};

/** Section « Réseau » des réglages d'un conteneur : mode, IP, DNS, VPN, redirections de ports. */
function netSection(cur, ifaces) {
  cur = Object.assign({ mode: 'nat', link: '', ipv4: 'dhcp', address: '', gateway: '', dns: [], tun: false, forwards: [] }, cur || {});
  const mode = h('select', {}, h('option', { value: 'nat' }, 'Réseau interne (NAT via le NAS)'), h('option', { value: 'lan' }, 'Réseau local (adresse propre sur ta box)'));
  mode.value = cur.mode;
  const link = h('select', {}, ifaces.map((i) => h('option', { value: i }, i)));
  if (cur.link) link.value = cur.link;
  const ipv4 = h('select', {}, h('option', { value: 'dhcp' }, 'Automatique (DHCP)'), h('option', { value: 'static' }, 'Adresse fixe'));
  ipv4.value = cur.ipv4;
  const address = h('input', { type: 'text', value: cur.address });
  const gateway = h('input', { type: 'text', value: cur.gateway });
  const dns = h('input', { type: 'text', value: (cur.dns || []).join(' '), placeholder: '1.1.1.1 9.9.9.9' });
  const tun = h('input', { type: 'checkbox', checked: cur.tun });
  const rows = h('div', { style: { display: 'grid', gap: '8px' } });
  const fwd = [];
  const addRow = (f = { host_port: '', ct_port: '', proto: 'tcp' }) => {
    const hp = h('input', { type: 'number', min: 1, max: 65535, value: f.host_port, placeholder: 'Port du NAS' });
    const cp = h('input', { type: 'number', min: 1, max: 65535, value: f.ct_port, placeholder: 'Port du conteneur' });
    const pr = h('select', {}, h('option', { value: 'tcp' }, 'TCP'), h('option', { value: 'udp' }, 'UDP'));
    pr.value = f.proto;
    const entry = { hp, cp, pr };
    const row = h('div', { class: 'row' },
      h('div', { style: { flex: '1' } }, hp), '→', h('div', { style: { flex: '1' } }, cp), h('div', { style: { width: '90px' } }, pr),
      h('button', { type: 'button', class: 'sm danger', onclick: () => { fwd.splice(fwd.indexOf(entry), 1); row.remove(); } }, '✕'));
    fwd.push(entry);
    rows.append(row);
  };
  (cur.forwards || []).forEach(addRow);

  const linkField = field('Interface du NAS', link, ifaces.length ? 'Le conteneur apparaîtra sur ce réseau comme une machine à part' : 'Aucune interface détectée');
  const staticBox = h('div', { style: { display: 'grid', gap: '12px' } },
    // Aides non vides : leur texte est remplacé selon le mode par sync().
    field('Adresse IP', address, ' '),
    field('Passerelle', gateway, ' '),
    field('DNS', dns, 'Séparés par des espaces ; vide = la passerelle'));
  const fwdBox = h('fieldset', {}, h('legend', {}, 'Redirection de ports'),
    h('div', { class: 'muted small' }, 'Rend un service du conteneur accessible via l\'adresse du NAS (ex. 8096 → 8096 pour Jellyfin). Demande une adresse fixe.'),
    rows,
    h('div', {}, h('button', { type: 'button', class: 'sm', onclick: () => addRow() }, '+ Ajouter un port')));

  const sync = () => {
    const lan = mode.value === 'lan';
    const fixed = ipv4.value === 'static';
    linkField.style.display = lan ? '' : 'none';
    staticBox.style.display = fixed ? 'grid' : 'none';
    fwdBox.style.display = lan ? 'none' : '';
    address.placeholder = lan ? '192.168.1.60/24' : '10.0.3.50/24';
    gateway.placeholder = lan ? '192.168.1.254 (ta box)' : '10.0.3.1 (par défaut)';
    staticBox.firstChild.querySelector('.hint').textContent = lan
      ? 'Format CIDR, dans le réseau de ta box et hors de sa plage DHCP'
      : 'Format CIDR, entre 10.0.3.2 et 10.0.3.254 (/24)';
    staticBox.children[1].querySelector('.hint').textContent = lan ? 'Adresse de ta box' : 'Vide = 10.0.3.1 (le NAS)';
  };
  mode.addEventListener('change', sync);
  ipv4.addEventListener('change', sync);
  sync();

  return {
    el: h('fieldset', {}, h('legend', {}, 'Réseau'),
      field('Connexion', mode, 'Interne : le conteneur sort sur Internet via le NAS. Local : il a sa propre adresse sur ton réseau (le NAS lui-même ne peut pas le joindre).'),
      linkField,
      field('Adresse IPv4', ipv4),
      staticBox,
      check('Autoriser un VPN (WireGuard, OpenVPN, Tailscale…)', tun, 'Donne au conteneur l\'accès à /dev/net/tun'),
      fwdBox),
    value: () => ({
      mode: mode.value,
      link: mode.value === 'lan' ? link.value : '',
      ipv4: ipv4.value,
      address: ipv4.value === 'static' ? address.value.trim() : '',
      gateway: ipv4.value === 'static' ? gateway.value.trim() : '',
      dns: dns.value.trim().split(/[\s,]+/).filter(Boolean),
      tun: tun.checked,
      forwards: mode.value === 'nat'
        ? fwd.filter((e) => e.hp.value && e.cp.value).map((e) => ({ host_port: Number(e.hp.value), ct_port: Number(e.cp.value), proto: e.pr.value }))
        : [],
    }),
  };
}

function templatesCard(templates) {
  const file = h('input', { type: 'file', accept: '.tar.zst,.tar.xz,.tar.gz,.tgz' });
  const progress = h('div', { class: 'muted small' });
  const url = h('input', { type: 'text', placeholder: 'http://download.proxmox.com/images/system/<modèle>.tar.zst' });

  const upload = () => {
    const f = file.files[0];
    if (!f) return toast('Choisis un fichier', 'error');
    // XHR pour suivre la progression d'un gros fichier.
    const xhr = new XMLHttpRequest();
    xhr.open('PUT', '/api/templates/' + encodeURIComponent(f.name));
    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable) progress.textContent = `Envoi : ${Math.round((e.loaded / e.total) * 100)} % (${fmtSize(e.loaded)} / ${fmtSize(e.total)})`;
    };
    xhr.onload = () => {
      let msg = '';
      try { msg = JSON.parse(xhr.responseText).error || ''; } catch { /* vide */ }
      if (xhr.status >= 200 && xhr.status < 300) {
        toast('Modèle ajouté', 'ok');
        rerender();
      } else {
        progress.textContent = '';
        toast(msg || 'Échec de l\'envoi (' + xhr.status + ')', 'error');
      }
    };
    xhr.onerror = () => { progress.textContent = ''; toast("Échec de l'envoi (connexion interrompue)", 'error'); };
    xhr.send(f);
  };

  return h('div', { class: 'card', style: { marginTop: '16px' } },
    h('div', { class: 'card-head' },
      h('div', {}, h('h2', {}, 'Modèles'),
        h('div', { class: 'muted small' }, 'Archives de système (rootfs) au choix pour tes conteneurs, comme les modèles CT de Proxmox.'))),
    templates.length
      ? h('div', { class: 'table-wrap' }, h('table', {},
        h('tbody', {}, templates.map((t) => h('tr', {},
          h('td', {}, h('strong', {}, t.name)),
          h('td', {}, fmtSize(t.size)),
          h('td', {}, fmtDate(t.modified)),
          h('td', {}, h('div', { class: 'actions' }, h('button', {
            class: 'sm danger',
            onclick: async () => {
              if (!(await confirmDialog('Supprimer le modèle', t.name + ' sera supprimé. Les conteneurs déjà créés avec ne sont pas touchés.', 'Supprimer'))) return;
              await action(() => api('DELETE', '/api/templates/' + encodeURIComponent(t.name)), 'Modèle supprimé');
              rerender();
            },
          }, 'Supprimer'))))))))
      : h('div', { class: 'empty' }, 'Aucun modèle local.'),
    h('div', { class: 'grid wide', style: { marginTop: '12px' } },
      h('fieldset', {}, h('legend', {}, 'Envoyer depuis ton PC'),
        file, h('div', {}, h('button', { class: 'primary', onclick: upload }, 'Envoyer')), progress),
      h('fieldset', {}, h('legend', {}, 'Télécharger depuis une URL'),
        url,
        h('div', {}, h('button', {
          class: 'primary',
          onclick: async () => {
            const r = await action(() => api('POST', '/api/templates/download', { url: url.value.trim() }));
            location.hash = '#/jobs/' + r.job;
          },
        }, 'Télécharger')))));
}

Views.proxmox = async (root, arg) => {
  const { servers } = await api('GET', '/api/proxmox');
  const wanted = arg ? decodeURIComponent(arg) : null;
  const st = servers.find((s) => s.id === wanted) || (wanted === 'new' ? null : servers[0]) || null;
  const tabs = h('div', { class: 'tabs' },
    servers.map((s) => h('a', { href: '#/proxmox/' + encodeURIComponent(s.id), class: st && s.id === st.id ? 'active' : '' },
      s.name, s.job ? h('span', { class: 'dot-ok' }, ' ●') : null)),
    h('a', { href: '#/proxmox/new', class: st ? '' : 'active' }, '＋ Ajouter un serveur'));

  if (!st) {
    const name = h('input', { type: 'text', placeholder: servers.length ? 'lune, pve-bureau…' : 'pve' });
    const url = h('input', { type: 'text', placeholder: 'https://192.168.1.5:8006' });
    const tid = h('input', { type: 'text', placeholder: 'root@pam!privanas' });
    const secret = h('input', { type: 'password', autocomplete: 'off' });
    const insecure = h('input', { type: 'checkbox', checked: true });
    const nas = h('input', { type: 'text', placeholder: 'Détectée automatiquement' });
    fill(root,
      pageHead('Proxmox', 'Utilise PrivaNAS comme stockage de sauvegarde pour tes serveurs Proxmox VE'),
      tabs,
      h('div', { class: 'grid wide' },
        h('div', { class: 'card' },
          h('div', { class: 'card-head' }, h('h2', {}, servers.length ? 'Ajouter un serveur Proxmox' : 'Connexion au datacenter')),
          h('form', {
            onsubmit: async (e) => {
              e.preventDefault();
              const r = await action(() => api('POST', '/api/proxmox/servers', {
                name: name.value.trim(), url: url.value.trim(), token_id: tid.value.trim(), token_secret: secret.value.trim(),
                insecure: insecure.checked, nas_address: nas.value.trim(),
              }));
              toast(`Connecté à Proxmox VE ${r.version} (${r.nodes.length} nœud(s))`, 'ok');
              location.hash = '#/proxmox/' + encodeURIComponent(r.id);
            },
          },
          field('Nom', name, 'Pour t\'y retrouver (ex. le nom du serveur)'),
          field('Adresse de Proxmox', url, "N'importe quel nœud du cluster"),
          field('Identifiant du jeton API', tid),
          field('Secret du jeton', secret),
          check('Certificat auto-signé', insecure, 'Coché par défaut : Proxmox utilise un certificat auto-signé'),
          field('Adresse IP du NAS vue par Proxmox', nas, 'Laisse vide pour la détecter'),
          h('div', {}, h('button', { class: 'primary' }, 'Se connecter')))),
        h('div', { class: 'card' },
          h('div', { class: 'card-head' }, h('h2', {}, 'Créer le jeton sur Proxmox')),
          h('p', { class: 'muted' }, 'Sur un nœud Proxmox, en shell :'),
          h('pre', { class: 'log' }, 'pveum user token add root@pam privanas --privsep 0'),
          h('p', { class: 'muted small' }, 'Copie le « value » affiché : c\'est le secret, il n\'est montré qu\'une fois. Le jeton doit pouvoir créer un stockage, un job de sauvegarde et lancer vzdump.'),
          h('p', { class: 'muted' }, 'PrivaNAS fera ensuite tout seul :'),
          h('ol', { class: 'muted' },
            h('li', {}, 'un partage NFS « proxmox-backup » réservé aux nœuds du cluster ;'),
            h('li', {}, 'le stockage « privanas » dans Datacenter → Stockage ;'),
            h('li', {}, 'un job de sauvegarde de toutes les VM et CT.')))));
    return;
  }

  const base = '/api/proxmox/servers/' + encodeURIComponent(st.id);
  const schedule = h('input', { type: 'text', value: st.job ? st.job.schedule : '02:00' });
  const keep = h('input', { type: 'number', min: 1, max: 365, value: st.job ? st.job.keep_last : 7 });
  const listCard = h('div', { class: 'card', style: { marginTop: '16px' } });
  // Sélection des machines : remplie par la carte « Machines à sauvegarder ».
  const pick = { all: true, ids: new Set(), loaded: false };
  const guestsCard = h('div', { class: 'card', style: { marginTop: '16px' } },
    h('div', { class: 'card-head' }, h('h2', {}, 'Machines à sauvegarder')), h('p', { class: 'muted' }, 'Chargement des VM et CT…'));
  keep.addEventListener('input', () => pick.refresh && pick.refresh());

  fill(root,
    pageHead('Proxmox', 'Sauvegardes de tes serveurs Proxmox sur PrivaNAS',
      st.job ? h('button', {
        class: 'primary',
        onclick: async () => {
          const r = await action(() => api('POST', base + '/backup-now'));
          toast(`Sauvegarde lancée sur ${r.tasks.length} nœud(s) de ${st.name} : suis-la dans Proxmox`, 'ok');
        },
      }, 'Sauvegarder ' + st.name + ' maintenant') : null),
    tabs,
    h('div', { class: 'grid wide' },
      h('div', { class: 'card' },
        h('div', { class: 'card-head' }, h('h2', {}, st.name), badge('Connecté', 'ok')),
        h('dl', { class: 'kv' },
          h('dt', {}, 'Proxmox'), h('dd', {}, st.url),
          h('dt', {}, 'Jeton'), h('dd', {}, st.token_id),
          h('dt', {}, 'Adresse du NAS'), h('dd', {}, st.nas_address),
          h('dt', {}, 'Stockage Proxmox'), h('dd', {}, st.job ? st.storage_id : '— pas encore créé'),
          h('dt', {}, 'Export NFS'), h('dd', {}, st.export)),
        h('div', { class: 'row', style: { marginTop: '14px' } },
          h('button', {
            class: 'sm danger',
            onclick: async () => {
              if (!(await confirmDialog('Retirer ' + st.name, 'PrivaNAS oublie ce serveur et lui retire l\'accès NFS. Son stockage et son job restent dans Proxmox (à supprimer là-bas), et ses sauvegardes déjà faites restent sur le NAS.', 'Retirer'))) return;
              await action(() => api('DELETE', base), 'Serveur retiré');
              // Réassigner le même hash ne déclenche pas hashchange : on redessine nous-mêmes.
              if (location.hash === '#/proxmox') rerender();
              else location.hash = '#/proxmox';
            },
          }, 'Retirer ce serveur'))),
      h('div', { class: 'card' },
        h('div', { class: 'card-head' }, h('h2', {}, 'Sauvegarde automatique'), st.job ? badge('Active', 'ok') : badge('À configurer', 'warn')),
        h('form', {
          onsubmit: async (e) => {
            e.preventDefault();
            if (pick.loaded && !pick.all && !pick.ids.size) return toast('Coche au moins une machine, ou « Tout sauvegarder »', 'error');
            const vmids = pick.all ? [] : [...pick.ids];
            const r = await action(() => api('POST', base + '/setup', { schedule: schedule.value.trim(), keep_last: Number(keep.value), vmids }));
            toast(`Sauvegarde configurée : ${vmids.length ? vmids.length + ' machine(s)' : 'toutes les machines'}`, 'ok');
            rerender();
          },
        },
        field('Planification', schedule, 'Format Proxmox : 02:00 (chaque jour), sun 03:00, mon..fri 22:30'),
        field('Sauvegardes à garder par VM/CT', keep),
        h('p', { class: 'muted small' }, 'Les machines cochées ci-dessous, en mode snapshot, compressées en zstd.'),
        h('div', {}, h('button', { class: 'primary' }, st.job ? 'Mettre à jour' : 'Configurer la sauvegarde'))))),
    guestsCard,
    listCard);

  // Liste des VM/CT avec cases à cocher et estimation de l'espace nécessaire.
  api('GET', base + '/guests').then((g) => {
    pick.all = g.all;
    pick.ids = new Set(g.guests.filter((x) => x.selected).map((x) => x.vmid));
    pick.loaded = true;
    const allCb = h('input', { type: 'checkbox', checked: pick.all });
    const total = h('div', { class: 'small' });
    const boxes = new Map();
    const sizeOf = (x) => x.last_backup ?? x.disk * 0.5;

    pick.refresh = () => {
      boxes.forEach((cb, id) => {
        cb.disabled = pick.all;
        cb.checked = pick.all || pick.ids.has(id);
      });
      const chosen = g.guests.filter((x) => pick.all || pick.ids.has(x.vmid));
      const one = chosen.reduce((a, x) => a + sizeOf(x), 0);
      const need = one * Math.max(1, Number(keep.value) || 1);
      const tooBig = g.pool_free != null && need > g.pool_free;
      fill(total,
        h('strong', {}, `${chosen.length} machine(s) sélectionnée(s)`),
        ` · une sauvegarde ≈ ${fmtSize(one)} · avec ${keep.value || 1} conservée(s) ≈ `,
        h('strong', { style: { color: tooBig ? 'var(--danger)' : 'inherit' } }, fmtSize(need)),
        g.pool_free != null ? ` · libre sur le NAS : ${fmtSize(g.pool_free)}` : '',
        tooBig ? h('div', { style: { color: 'var(--danger)', marginTop: '4px' } }, "⚠ Pas assez de place : décoche des machines ou garde moins de sauvegardes.") : null);
    };
    allCb.addEventListener('change', () => {
      pick.all = allCb.checked;
      if (!pick.all && !pick.ids.size) g.guests.forEach((x) => pick.ids.add(x.vmid));
      pick.refresh();
    });

    fill(guestsCard,
      h('div', { class: 'card-head' },
        h('div', {}, h('h2', {}, 'Machines à sauvegarder'),
          h('div', { class: 'muted small' }, 'Pas assez de place pour tout ? Ne coche que les machines importantes, puis « Mettre à jour ».')),
        check('Tout sauvegarder', allCb, 'Y compris les machines créées plus tard')),
      g.guests.length
        ? h('div', { class: 'table-wrap' }, h('table', {},
          h('thead', {}, h('tr', {}, ['', 'Machine', 'Nœud', 'État', 'Disque', 'Dernière sauvegarde'].map((t) => h('th', {}, t)))),
          h('tbody', {}, g.guests.map((x) => {
            const cb = h('input', { type: 'checkbox' });
            cb.addEventListener('change', () => {
              if (cb.checked) pick.ids.add(x.vmid); else pick.ids.delete(x.vmid);
              pick.refresh();
            });
            boxes.set(x.vmid, cb);
            return h('tr', {},
              h('td', { style: { width: '36px' } }, cb),
              h('td', {}, h('strong', {}, `${x.vmid} · ${x.name || '(sans nom)'}`), h('div', { class: 'sub' }, x.type)),
              h('td', {}, x.node),
              h('td', {}, x.status === 'running' ? badge('En marche', 'ok') : x.status === 'stopped' ? badge('Arrêtée') : badge(x.status || '—')),
              h('td', {}, fmtSize(x.disk)),
              h('td', {}, x.last_backup != null ? fmtSize(x.last_backup) : h('span', { class: 'sub' }, 'aucune')));
          }))))
        : h('div', { class: 'empty' }, 'Aucune VM ni CT trouvé dans Proxmox.'),
      h('div', { style: { marginTop: '12px' } }, total),
      h('p', { class: 'muted small' }, "Estimation : taille de la dernière sauvegarde, sinon la moitié du disque (zstd compresse et ignore l'espace vide)."));
    pick.refresh();
  }).catch((e) => fill(guestsCard, h('p', { class: 'error' }, e.message)));

  if (st.job) {
    fill(listCard, h('div', { class: 'card-head' }, h('h2', {}, 'Sauvegardes présentes')), h('p', { class: 'muted' }, 'Chargement…'));
    try {
      const b = await api('GET', base + '/backups');
      fill(listCard, h('div', { class: 'card-head' }, h('h2', {}, 'Sauvegardes présentes'), h('span', { class: 'muted' }, b.length + ' fichier(s)')),
        b.length
          ? h('div', { class: 'table-wrap' }, h('table', {},
            h('thead', {}, h('tr', {}, ['VM / CT', 'Date', 'Taille', 'Fichier'].map((t) => h('th', {}, t)))),
            h('tbody', {}, b.map((x) => h('tr', {},
              h('td', {}, h('strong', {}, String(x.vmid)), h('div', { class: 'sub' }, (x.volid || '').includes('qemu') ? 'VM' : 'CT')),
              h('td', {}, fmtDate(x.ctime)),
              h('td', {}, fmtSize(x.size)),
              h('td', {}, h('span', { class: 'sub' }, (x.volid || '').split('/').pop())))))))
          : h('div', { class: 'empty' }, 'Aucune sauvegarde pour le moment.'));
    } catch (e) {
      fill(listCard, h('p', { class: 'error' }, e.message));
    }
  } else {
    listCard.remove();
  }
};

Views.services = async (root) => {
  const svc = await api('GET', '/api/services');
  const act = async (name, a) => {
    await action(() => api('POST', `/api/services/${name}/${a}`), 'Fait');
    rerender();
  };
  fill(root, 
    pageHead('Services', 'Démons système gérés par PrivaNAS'),
    h('div', { class: 'card' }, h('div', { class: 'table-wrap' }, h('table', {},
      h('thead', {}, h('tr', {}, ['Service', 'État', 'Au démarrage', ''].map((t) => h('th', {}, t)))),
      h('tbody', {}, svc.map((s) => h('tr', {},
        h('td', {}, h('strong', {}, s.name), h('div', { class: 'sub' }, s.description)),
        h('td', {}, s.active === 'active' ? badge('Actif', 'ok') : s.active === 'failed' ? badge('En échec', 'danger') : badge(s.active || 'inconnu')),
        h('td', {}, s.enabled === 'enabled' ? badge('Activé', 'accent') : badge(s.enabled || '—')),
        h('td', {}, h('div', { class: 'actions' },
          s.active === 'active'
            ? [h('button', { class: 'sm', onclick: () => act(s.name, 'restart') }, 'Redémarrer'),
              h('button', { class: 'sm', onclick: () => act(s.name, 'stop') }, 'Arrêter')]
            : h('button', { class: 'sm', onclick: () => act(s.name, 'start') }, 'Démarrer'),
          s.enabled === 'enabled'
            ? h('button', { class: 'sm danger', onclick: () => act(s.name, 'disable') }, 'Désactiver')
            : h('button', { class: 'sm', onclick: () => act(s.name, 'enable') }, 'Activer'))))))))));
};

Views.jobs = async (root, id) => {
  if (id) return jobDetail(root, id);
  const draw = async () => {
    const jobs = await api('GET', '/api/jobs');
    fill(root, 
      pageHead('Tâches', 'Opérations longues lancées depuis PrivaNAS'),
      h('div', { class: 'card' },
        jobs.length
          ? h('div', { class: 'table-wrap' }, h('table', {},
            h('thead', {}, h('tr', {}, ['Tâche', 'Début', 'État', ''].map((t) => h('th', {}, t)))),
            h('tbody', {}, jobs.map((j) => h('tr', {},
              h('td', {}, h('strong', {}, j.name), h('div', { class: 'sub' }, h('code', {}, j.command))),
              h('td', {}, fmtDate(j.started)),
              h('td', {}, j.ok == null ? badge('En cours', 'accent') : j.ok ? badge('Réussie', 'ok') : badge('Échec', 'danger')),
              h('td', {}, h('div', { class: 'actions' }, h('a', { class: 'btn sm', href: '#/jobs/' + j.id }, 'Journal'))))))))
          : h('div', { class: 'empty' }, 'Aucune tâche depuis le démarrage du service.')));
    return jobs.some((j) => j.ok == null);
  };
  await draw();
  if (!root.isConnected) return;
  state.timer = setInterval(() => draw().catch(() => {}), 3000);
};

async function jobDetail(root, id) {
  const log = h('pre', { class: 'log' });
  const status = h('span');
  const head = h('div');
  fill(root, head, h('div', { class: 'card' }, h('div', { class: 'card-head' }, h('h2', {}, 'Journal'), status), log));
  // Référence locale : ne jamais effacer state.timer, qui peut déjà appartenir à une autre page.
  let timer = null;
  let done = false;
  const stop = () => { done = true; clearInterval(timer); };
  const draw = async () => {
    const j = await api('GET', '/api/jobs/' + id);
    head.replaceChildren(pageHead(j.name, 'Démarrée le ' + fmtDate(j.started), h('a', { class: 'btn', href: '#/jobs' }, '← Toutes les tâches')));
    status.replaceChildren(j.ok == null ? badge('En cours', 'accent') : j.ok ? badge('Réussie', 'ok') : badge('Échec', 'danger'));
    const atBottom = log.scrollTop + log.clientHeight >= log.scrollHeight - 20;
    log.textContent = j.log || '(pas encore de sortie)';
    if (atBottom) log.scrollTop = log.scrollHeight;
    if (j.ok != null) stop();
  };
  await draw();
  if (!root.isConnected || done) return;
  timer = setInterval(() => draw().catch(stop), 1500);
  state.timer = timer;
}

Views.system = async (root) => {
  const sys = await api('GET', '/api/system');
  const hostname = h('input', { type: 'text', value: sys.hostname, maxlength: 63 });
  const tz = h('input', { type: 'text', value: sys.timezone || 'Europe/Paris', list: 'tzlist' });
  const tzList = h('datalist', { id: 'tzlist' },
    ['Europe/Paris', 'Europe/Brussels', 'Europe/Zurich', 'Europe/London', 'America/Montreal', 'Africa/Casablanca', 'Indian/Reunion', 'America/Guadeloupe', 'UTC']
      .map((z) => h('option', { value: z })));
  const cur = h('input', { type: 'password', autocomplete: 'current-password' });
  const nw = h('input', { type: 'password', autocomplete: 'new-password', minlength: MIN_PASSWORD });

  const power = async (what) => {
    const label = what === 'reboot' ? 'Redémarrer' : 'Éteindre';
    if (!(await confirmDialog(label + ' le NAS', 'Les partages seront indisponibles pendant ce temps.', label))) return;
    await action(() => api('POST', '/api/system/' + what), what === 'reboot' ? 'Redémarrage en cours…' : 'Extinction en cours…');
  };

  fill(root, 
    pageHead('Système', `PrivaNAS ${sys.version} · ${sys.os}`),
    h('div', { class: 'grid wide' },
      h('div', { class: 'card' },
        h('div', { class: 'card-head' }, h('h2', {}, 'Identité')),
        h('form', {
          onsubmit: async (e) => {
            e.preventDefault();
            await action(() => api('POST', '/api/system/hostname', { hostname: hostname.value.trim() }), "Nom d'hôte changé");
          },
        }, field("Nom d'hôte", hostname, 'Nom du NAS sur le réseau'), h('div', {}, h('button', { class: 'primary' }, 'Enregistrer'))),
        h('form', {
          style: { marginTop: '18px' },
          onsubmit: async (e) => {
            e.preventDefault();
            await action(() => api('POST', '/api/system/timezone', { timezone: tz.value.trim() }), 'Fuseau horaire changé');
          },
        }, field('Fuseau horaire', tz), tzList, h('div', {}, h('button', { class: 'primary' }, 'Enregistrer')))),
      h('div', { class: 'card' },
        h('div', { class: 'card-head' }, h('h2', {}, 'Compte administrateur')),
        h('form', {
          onsubmit: async (e) => {
            e.preventDefault();
            await action(() => api('POST', '/api/auth/password', { current: cur.value, new: nw.value }), 'Mot de passe changé');
            cur.value = nw.value = '';
          },
        }, field('Mot de passe actuel', cur), field('Nouveau mot de passe', nw, MIN_PASSWORD + ' caractères minimum'),
        h('div', {}, h('button', { class: 'primary' }, 'Changer le mot de passe')))),
      h('div', { class: 'card' },
        h('div', { class: 'card-head' }, h('h2', {}, 'Mises à jour')),
        h('p', { class: 'muted' }, 'Installe les mises à jour Debian (sécurité, noyau, Samba…).'),
        h('button', {
          class: 'primary',
          onclick: async () => {
            const r = await action(() => api('POST', '/api/system/update'));
            location.hash = '#/jobs/' + r.job;
          },
        }, 'Mettre à jour le système')),
      h('div', { class: 'card' },
        h('div', { class: 'card-head' }, h('h2', {}, 'Alimentation')),
        h('div', { class: 'row' },
          h('button', { onclick: () => power('reboot') }, 'Redémarrer'),
          h('button', { class: 'danger', onclick: () => power('shutdown') }, 'Éteindre')))),
    devicesCard(),
    updatesCard(),
    selfUpdateCard(sys.version),
    sshKeysCard());
};

function devicesCard() {
  const body = h('div', {}, h('p', { class: 'muted' }, 'Chargement…'));
  const load = async () => {
    const list = await api('GET', '/api/devices');
    fill(body, list.length
      ? h('div', { class: 'table-wrap' }, h('table', {},
        h('thead', {}, h('tr', {}, ['Appareil', 'Système', 'Jumelé le', 'Dernière activité', ''].map((t) => h('th', {}, t)))),
        h('tbody', {}, list.map((d) => h('tr', {},
          h('td', {}, h('strong', {}, d.name)),
          h('td', {}, d.platform || '—'),
          h('td', {}, fmtDate(d.created)),
          h('td', {}, fmtDate(d.last_seen)),
          h('td', {}, h('div', { class: 'actions' }, h('button', {
            class: 'sm danger',
            onclick: async () => {
              if (!(await confirmDialog('Révoquer ' + d.name, "L'application de cet appareil sera déconnectée du NAS.", 'Révoquer'))) return;
              await action(() => api('DELETE', '/api/devices/' + encodeURIComponent(d.id)), 'Appareil révoqué');
              load();
            },
          }, 'Révoquer'))))))))
      : h('div', { class: 'empty' }, "Aucun appareil. Installe l'application PrivaNAS sur ton PC ou ton Mac et connecte-toi."));
  };
  load().catch((e) => fill(body, h('p', { class: 'error' }, e.message)));
  return h('div', { class: 'card', style: { marginTop: '14px' } },
    h('div', { class: 'card-head' }, h('h2', {}, 'Appareils connectés'),
      h('span', { class: 'muted small' }, 'Application PrivaNAS pour PC et Mac')),
    body);
}

function updatesCard() {
  const url = h('input', { type: 'text', placeholder: 'http://serveur-de-maj:8000' });
  const result = h('div', { class: 'muted small' });
  const install = h('button', { class: 'primary', style: { display: 'none' } }, 'Installer la mise à jour');
  const auto = h('input', { type: 'checkbox' });
  api('GET', '/api/system/updates').then((c) => { url.value = c.url || ''; auto.checked = !!c.auto; }).catch(() => {});
  auto.addEventListener('change', async () => {
    const wanted = auto.checked;
    try {
      await action(() => api('POST', '/api/system/updates', { url: url.value.trim(), auto: wanted }),
        wanted ? 'Mises à jour automatiques activées' : 'Mises à jour automatiques désactivées');
    } catch {
      // Échec de l'enregistrement (toast déjà affiché) : la case revient à l'état réellement enregistré.
      auto.checked = !wanted;
    }
  });

  const checkNow = async () => {
    await action(() => api('POST', '/api/system/updates', { url: url.value.trim(), auto: auto.checked }));
    result.textContent = 'Vérification…';
    try {
      const r = await api('POST', '/api/system/updates/check');
      result.textContent = r.available
        ? `Version ${r.latest} disponible (actuelle : ${r.current}). ${r.notes || ''}`
        : `PrivaNAS est à jour (${r.current}).`;
      install.style.display = r.available ? '' : 'none';
    } catch (e) {
      result.textContent = e.message;
    }
  };
  install.addEventListener('click', async () => {
    if (!(await confirmDialog('Installer la mise à jour', "PrivaNAS va télécharger la nouvelle version, vérifier son empreinte SHA-256 puis redémarrer son service (quelques secondes). Tes réglages et fichiers ne sont pas touchés.", 'Installer', false))) return;
    result.textContent = 'Téléchargement et vérification…';
    try {
      const r = await api('POST', '/api/system/updates/install');
      result.textContent = `Version ${r.version} installée, redémarrage…`;
      setTimeout(() => location.reload(), 6000);
    } catch (e) {
      result.textContent = e.message;
    }
  });

  return h('div', { class: 'card', style: { marginTop: '14px' } },
    h('div', { class: 'card-head' }, h('h2', {}, 'Mises à jour'), h('span', { class: 'muted small' }, 'Sans clé USB')),
    h('p', { class: 'muted' }, "PrivaNAS se met à jour depuis un serveur qui publie latest.json et le binaire. Les mises à jour Debian (sécurité, noyau) restent dans « Mettre à jour le système »."),
    h('div', { class: 'row' }, h('div', { style: { flex: '1', minWidth: '240px' } }, url),
      h('button', { onclick: checkNow }, 'Vérifier'), install),
    h('div', { style: { marginTop: '10px' } }, check('Installer automatiquement les nouvelles versions', auto, 'Vérification toutes les 6 heures, empreinte SHA-256 contrôlée avant installation')),
    result);
}

function sshKeysCard() {
  const body = h('div', {}, h('p', { class: 'muted' }, 'Chargement…'));
  const keyIn = h('input', { type: 'text', placeholder: 'ssh-ed25519 AAAA… commentaire' });
  const load = async () => {
    const keys = await api('GET', '/api/system/ssh-keys');
    fill(body, keys.length
      ? h('div', { class: 'table-wrap' }, h('table', {}, h('tbody', {}, keys.map((k) => h('tr', {},
        h('td', {}, h('strong', {}, k.comment || '(sans nom)'), h('div', { class: 'sub' }, `${k.type} · ${k.fingerprint}`)),
        h('td', {}, h('div', { class: 'actions' }, h('button', {
          class: 'sm danger',
          onclick: async () => {
            if (!(await confirmDialog('Retirer la clé', `« ${k.comment || k.fingerprint} » ne pourra plus se connecter en SSH au NAS.`, 'Retirer'))) return;
            await action(() => api('DELETE', '/api/system/ssh-keys?fingerprint=' + encodeURIComponent(k.fingerprint)), 'Clé retirée');
            load();
          },
        }, 'Retirer'))))))))
      : h('div', { class: 'empty' }, 'Aucune clé autorisée : la connexion SSH root se fait seulement par mot de passe.'));
  };
  load().catch((e) => fill(body, h('p', { class: 'error' }, e.message)));
  return h('div', { class: 'card', style: { marginTop: '14px' } },
    h('div', { class: 'card-head' }, h('h2', {}, 'Accès SSH (root)'), h('span', { class: 'muted small' }, 'Clés publiques autorisées')),
    body,
    h('div', { class: 'row', style: { marginTop: '10px' } }, h('div', { style: { flex: '1', minWidth: '240px' } }, keyIn),
      h('button', {
        class: 'primary',
        onclick: async () => {
          await action(() => api('POST', '/api/system/ssh-keys', { key: keyIn.value.trim() }), 'Clé ajoutée');
          keyIn.value = '';
          load();
        },
      }, 'Autoriser')));
}

function selfUpdateCard(version) {
  const file = h('input', { type: 'file' });
  const status = h('div', { class: 'muted small' });
  const unsigned = 'Binaire non signé : n\'envoie qu\'un fichier que tu as compilé toi-même. Contrairement aux mises à jour automatiques, aucune signature n\'est vérifiée et ce programme tournera en root sur le NAS.';
  const send = async () => {
    const f = file.files[0];
    if (!f) return toast('Choisis le fichier privanasd', 'error');
    if (!(await confirmDialog('Installer un binaire non signé ?', `${unsigned} Fichier : « ${f.name} ».`, 'Installer quand même'))) return;
    const xhr = new XMLHttpRequest();
    xhr.open('PUT', '/api/system/self-update');
    xhr.upload.onprogress = (e) => { if (e.lengthComputable) status.textContent = `Envoi : ${Math.round((e.loaded / e.total) * 100)} %`; };
    xhr.onload = () => {
      let msg = '';
      try { msg = JSON.parse(xhr.responseText).error || ''; } catch { /* vide */ }
      if (xhr.status >= 200 && xhr.status < 300) {
        status.textContent = 'Installé, redémarrage de PrivaNAS…';
        setTimeout(() => location.reload(), 5000);
      } else {
        status.textContent = '';
        toast(msg || 'Échec (' + xhr.status + ')', 'error');
      }
    };
    xhr.onerror = () => { status.textContent = ''; toast("Échec de l'envoi (connexion interrompue)", 'error'); };
    xhr.send(f);
  };
  return h('div', { class: 'card', style: { marginTop: '14px' } },
    h('div', { class: 'card-head' }, h('h2', {}, 'Mettre à jour PrivaNAS'), badge('Version ' + version, 'accent')),
    h('p', { class: 'muted' }, 'Envoie un nouveau binaire privanasd (Linux) : il remplace l\'actuel et le service redémarre. Tes réglages sont conservés.'),
    h('div', { class: 'banner' }, '⚠ ' + unsigned),
    h('div', { class: 'row' }, file, h('button', { class: 'primary', onclick: send }, 'Installer')),
    status);
}

boot();
