'use strict';

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);

/* ---------- Outils ---------- */

function h(tag, attrs, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === false || v == null) continue;
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'class') el.className = v;
    else if (k === 'style') Object.assign(el.style, v);
    else if (k === 'value') el.value = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const c of kids.flat(Infinity)) if (c != null && c !== false) el.append(c instanceof Node ? c : String(c));
  return el;
}

const fmtSize = (n) => {
  if (!n) return '—';
  const u = ['o', 'Ko', 'Mo', 'Go', 'To'];
  const i = Math.min(Math.floor(Math.log(n) / Math.log(1000)), u.length - 1);
  return (n / 1000 ** i).toLocaleString('fr-FR', { maximumFractionDigits: i ? 1 : 0 }) + ' ' + u[i];
};
const fmtDate = (t) => (t ? new Date(t * 1000).toLocaleString('fr-FR', { dateStyle: 'short', timeStyle: 'short' }) : '—');
const join = (dir, name) => (dir === '/' ? '/' + name : dir.replace(/\/$/, '') + '/' + name);

function toast(msg, kind = '') {
  const t = h('div', { class: 'toast ' + kind }, msg);
  document.getElementById('toasts').append(t);
  setTimeout(() => t.remove(), 4000);
}

function icon(e) {
  if (e.share) return '🗄️';
  if (e.dir) return '📁';
  const ext = e.name.split('.').pop().toLowerCase();
  if (['jpg', 'jpeg', 'png', 'gif', 'webp', 'heic', 'bmp', 'svg'].includes(ext)) return '🖼️';
  if (['mp4', 'mkv', 'avi', 'mov', 'webm', 'm4v'].includes(ext)) return '🎬';
  if (['mp3', 'flac', 'wav', 'ogg', 'm4a', 'aac'].includes(ext)) return '🎵';
  if (['zip', 'rar', '7z', 'gz', 'zst', 'xz', 'tar', 'iso'].includes(ext)) return '🗜️';
  if (['pdf'].includes(ext)) return '📕';
  if (['doc', 'docx', 'odt', 'txt', 'md', 'rtf'].includes(ext)) return '📄';
  if (['xls', 'xlsx', 'ods', 'csv'].includes(ext)) return '📊';
  return '📄';
}

function modal(title, body, actions) {
  return new Promise((resolve) => {
    const close = (v) => { ov.remove(); resolve(v); };
    const ov = h('div', { class: 'overlay', onclick: (e) => { if (e.target === ov) close(null); } },
      h('form', {
        class: 'modal',
        onsubmit: (e) => { e.preventDefault(); close(actions.at(-1).value()); },
      },
      h('h2', {}, title), body,
      h('div', { class: 'foot' }, actions.map((a, i) => h('button', {
        type: i === actions.length - 1 ? 'submit' : 'button',
        class: a.class || '',
        onclick: i === actions.length - 1 ? null : () => close(null),
      }, a.label)))));
    document.body.append(ov);
    const f = ov.querySelector('input');
    if (f) { f.focus(); f.select(); }
  });
}

async function ask(title, label, value = '') {
  const input = h('input', { type: 'text', value });
  return modal(title, h('label', { class: 'field' }, label, input), [
    { label: 'Annuler' }, { label: 'Valider', class: 'primary', value: () => input.value.trim() },
  ]);
}

async function confirmBox(title, text, label = 'Supprimer') {
  return modal(title, h('p', { class: 'muted', style: { margin: 0 } }, text), [
    { label: 'Annuler' }, { label, class: 'primary', value: () => true },
  ]);
}

/* ---------- État ---------- */

const state = { conn: null, path: '/', entries: [], selected: null, shares: [] };

async function boot() {
  const cur = await invoke('current');
  // Avertissement de stockage du jeton (trousseau du système indisponible, etc.).
  if (cur && cur.warning) toast(cur.warning, 'error');
  state.conn = cur && !cur.none ? cur : null;
  if (!state.conn) return welcome();
  try {
    await openMain();
  } catch (e) {
    if (e === 'SESSION') {
      // Appareil révoqué sur le NAS : on oublie le jumelage (jeton déjà refusé, pas de révocation).
      toast('Cet appareil a été déconnecté du NAS', 'error');
      await invoke('forget', { revoke: false }).catch(() => {});
      return welcome();
    }
    // NAS éteint, hors réseau ou autre erreur : on garde le jumelage.
    unreachable(e);
  }
}

/** Écran affiché quand le NAS jumelé ne répond pas au démarrage. */
function unreachable(e) {
  const c = state.conn;
  const msg = String(e);
  const offline = msg.startsWith('NAS injoignable');
  const retry = h('button', { class: 'primary', type: 'button' }, '⟳ Réessayer');
  const status = h('div', { class: 'muted small' });
  retry.addEventListener('click', async () => {
    retry.disabled = true;
    status.replaceChildren(h('span', { class: 'spin' }), ' Connexion au NAS…');
    try {
      await openMain();
    } catch (ex) {
      if (ex === 'SESSION') return boot();
      status.textContent = String(ex);
      retry.disabled = false;
    }
  });
  document.getElementById('app').replaceChildren(
    h('div', { class: 'welcome' },
      h('div', { class: 'box' },
        h('div', { class: 'head' },
          h('div', { class: 'logo big' }, h('span'), h('span'), h('span')),
          h('h1', { class: 'brand' }, 'Priva', h('b', {}, 'NAS'))),
        h('div', { class: 'card', style: { display: 'grid', gap: '12px' } },
          h('h2', { style: { margin: 0 } }, offline ? 'NAS injoignable' : 'Le NAS ne répond pas correctement'),
          h('p', { class: 'muted', style: { margin: 0 } },
            `Impossible de joindre « ${c.hostname} » (${c.url.replace(/^https?:\/\//, '')}). `
            + 'Vérifie qu\'il est allumé et que cet ordinateur est sur le même réseau.'),
          offline ? null : h('p', { class: 'muted small', style: { margin: 0 } }, msg),
          status,
          h('div', { class: 'row', style: { justifyContent: 'space-between' } },
            h('button', {
              class: 'ghost',
              type: 'button',
              onclick: async () => {
                if (await confirmBox('Oublier ce NAS', 'Cet ordinateur oubliera le NAS ; il faudra le jumeler à nouveau.', 'Oublier')) {
                  await invoke('forget').catch(() => {});
                  welcome();
                }
              },
            }, 'Oublier ce NAS'),
            retry)))));
  retry.focus();
}

function handleError(e) {
  if (e === 'SESSION') {
    toast('Cet appareil a été déconnecté du NAS', 'error');
    invoke('forget', { revoke: false }).catch(() => {}).then(welcome);
    return;
  }
  toast(String(e), 'error');
}

/* ---------- Connexion ---------- */

function welcome() {
  state.conn = null;
  const list = h('div', { class: 'nas-list' });
  const status = h('div', { class: 'muted small' });
  const url = h('input', { type: 'text', placeholder: '192.168.1.42' });
  const user = h('input', { type: 'text', placeholder: 'admin ou ton nom d\'utilisateur', autocomplete: 'off' });
  const pass = h('input', { type: 'password' });
  const errBox = h('div', { class: 'error' });
  const go = h('button', { class: 'primary', type: 'submit' }, 'Se connecter');

  const select = (u, btn) => {
    url.value = u;
    list.querySelectorAll('.nas').forEach((b) => b.classList.toggle('sel', b === btn));
    user.focus();
  };

  const scan = async () => {
    list.replaceChildren();
    status.replaceChildren(h('span', { class: 'spin' }), ' Recherche de ton NAS sur le réseau…');
    try {
      const found = await invoke('discover');
      // Pas de sélection automatique : un appareil du réseau peut se faire passer pour un NAS.
      // L'utilisateur choisit lui-même, en vérifiant l'adresse IP.
      list.replaceChildren(...found.map((n) => {
        const ip = n.url.replace(/^https?:\/\//, '');
        const b = h('button', { class: 'nas', type: 'button', title: 'Adresse IP : ' + ip, onclick: () => select(n.url, b) },
          h('span', { class: 'srv' }, '▤'),
          h('div', {},
            h('strong', {}, String(n.hostname || 'PrivaNAS')),
            h('span', { class: 'small', style: { display: 'block', fontFamily: 'ui-monospace, Consolas, monospace' } }, 'Adresse IP : ' + ip),
            n.version ? h('span', { class: 'muted small' }, 'version ' + n.version) : null));
        return b;
      }));
      status.textContent = found.length
        ? `${found.length} NAS trouvé(s) : clique sur le tien (vérifie son adresse IP).`
        : 'Aucun NAS trouvé automatiquement : saisis son adresse ci-dessous.';
    } catch (e) {
      status.textContent = String(e);
    }
  };

  document.getElementById('app').replaceChildren(
    h('div', { class: 'welcome' },
      h('div', { class: 'box' },
        h('div', { class: 'head' },
          h('div', { class: 'logo big' }, h('span'), h('span'), h('span')),
          h('h1', { class: 'brand' }, 'Priva', h('b', {}, 'NAS')),
          h('div', { class: 'muted' }, 'Connecte cet ordinateur à ton NAS pour retrouver tes fichiers.')),
        h('div', { class: 'card' },
          h('div', { class: 'row', style: { justifyContent: 'space-between' } }, status, h('button', { class: 'ghost', type: 'button', onclick: scan }, '⟳ Rechercher')),
          list),
        h('form', {
          class: 'card',
          onsubmit: async (e) => {
            e.preventDefault();
            errBox.textContent = '';
            go.disabled = true;
            try {
              state.conn = await invoke('pair', { url: url.value.trim(), username: user.value.trim(), password: pass.value });
              if (state.conn.warning) toast(state.conn.warning, 'error');
              await openMain();
            } catch (ex) {
              errBox.textContent = String(ex);
            } finally {
              go.disabled = false;
            }
          },
        },
        h('label', { class: 'field' }, 'Adresse du NAS', url),
        h('label', { class: 'field' }, 'Utilisateur', user, h('span', { class: 'hint' }, "Le compte admin voit tout ; un compte NAS voit son dossier perso et ses partages.")),
        h('label', { class: 'field' }, 'Mot de passe', pass),
        errBox, go))));
  scan();
}

/* ---------- Écran principal ---------- */

async function openMain() {
  const root = await invoke('list', { path: '/' });
  state.shares = root.entries;
  renderShell();
  await navigate('/');
}

function renderShell() {
  const c = state.conn;
  document.getElementById('app').replaceChildren(
    h('div', { class: 'shell' },
      h('header', { class: 'top' },
        h('div', { class: 'brand' }, h('div', { class: 'logo' }, h('span'), h('span'), h('span')), h('span', {}, 'Priva', h('b', {}, 'NAS'))),
        h('div', { class: 'nasname' }, h('span', { class: 'dot', id: 'dot' }), `${c.hostname} · ${c.user}`),
        h('div', { class: 'spacer' }),
        h('button', { class: 'ghost', onclick: () => invoke('open_downloads').catch(handleError) }, '⬇ Téléchargements'),
        c.role === 'admin' ? h('button', { class: 'ghost', onclick: () => invoke('open_web').catch(handleError) }, '⚙ Administration') : null,
        h('button', {
          class: 'ghost',
          onclick: async () => {
            if (await confirmBox('Se déconnecter', 'Cet ordinateur oubliera le NAS. Tes fichiers restent sur le NAS.', 'Se déconnecter')) {
              // Révoque le jeton sur le NAS (ignoré s'il est injoignable) puis l'efface localement.
              await invoke('forget').catch((e) => toast(String(e), 'error'));
              welcome();
            }
          },
        }, '⏻')),
      h('aside', { class: 'side', id: 'side' }),
      h('main', { class: 'main' },
        h('div', { class: 'bar' },
          h('div', { class: 'crumbs', id: 'crumbs' }),
          h('button', { onclick: pickAndUpload, id: 'btn-up' }, '⇪ Envoyer'),
          h('button', { onclick: newFolder, id: 'btn-mk' }, '＋ Dossier'),
          h('button', { onclick: () => navigate(state.path) }, '⟳'),
          h('button', { onclick: mountDialog, id: 'btn-mount' }, '🖧 Monter comme lecteur')),
        h('div', { class: 'list', id: 'list' }))));
  renderSide();
}

function shareOf(path) {
  return path.split('/').filter(Boolean)[0] || null;
}

function renderSide() {
  const cur = shareOf(state.path);
  document.getElementById('side').replaceChildren(
    h('h3', {}, 'Mon NAS'),
    h('a', { class: state.path === '/' ? 'active' : '', onclick: () => navigate('/') }, h('span', { class: 'ico' }, '⌂'), 'Accueil'),
    h('h3', {}, 'Dossiers'),
    state.shares.map((s) => h('a', { class: cur === s.name && state.path !== '/' ? 'active' : '', onclick: () => navigate('/' + s.name) },
      h('span', { class: 'ico' }, s.personal ? '👤' : '🗄️'), s.label || s.name)));
}

async function navigate(path) {
  try {
    const r = await invoke('list', { path });
    state.path = path;
    state.entries = r.entries;
    state.selected = null;
    document.getElementById('dot').classList.remove('off');
  } catch (e) {
    document.getElementById('dot')?.classList.add('off');
    return handleError(e);
  }
  renderSide();
  renderCrumbs();
  renderList();
  const atRoot = state.path === '/';
  document.getElementById('btn-up').disabled = atRoot;
  document.getElementById('btn-mk').disabled = atRoot;
}

function renderCrumbs() {
  const parts = state.path.split('/').filter(Boolean);
  const label = (name, i) => (i === 0 ? (state.shares.find((s) => s.name === name)?.label || name) : name);
  const crumbs = [h('a', { onclick: () => navigate('/') }, 'Mon NAS')];
  parts.forEach((p, i) => {
    crumbs.push(h('span', { class: 'sep' }, '›'));
    crumbs.push(h('a', { onclick: () => navigate('/' + parts.slice(0, i + 1).join('/')) }, label(p, i)));
  });
  document.getElementById('crumbs').replaceChildren(...crumbs);
}

function renderList() {
  const list = document.getElementById('list');
  if (!state.entries.length) {
    list.replaceChildren(h('div', { class: 'empty' }, h('div', { class: 'big' }, '📂'),
      state.path === '/' ? 'Aucun dossier accessible.' : 'Dossier vide. Glisse des fichiers ici pour les envoyer.'));
    return;
  }
  const atRoot = state.path === '/';
  list.replaceChildren(h('table', {},
    h('thead', {}, h('tr', {}, h('th', {}, 'Nom'), h('th', {}, 'Taille'), h('th', {}, 'Modifié'), h('th', {}, ''))),
    h('tbody', {}, state.entries.map((e) => {
      const full = join(state.path, e.name);
      const tr = h('tr', {
        class: 'item',
        onclick: () => {
          state.selected = full;
          list.querySelectorAll('tr.item').forEach((r) => r.classList.toggle('sel', r === tr));
        },
        ondblclick: () => (e.dir ? navigate(full) : openFile(full)),
      },
      h('td', { class: 'name', title: e.name }, h('span', { class: 'fi' }, icon(e)), e.label || e.name),
      h('td', {}, e.dir ? '—' : fmtSize(e.size)),
      h('td', {}, fmtDate(e.modified)),
      h('td', { class: 'acts' },
        !e.dir ? h('button', { onclick: (ev) => { ev.stopPropagation(); downloadFile(full); } }, '⬇') : null,
        !atRoot ? h('button', { onclick: (ev) => { ev.stopPropagation(); renameItem(full, e.name); } }, '✎') : null,
        !atRoot ? h('button', { class: 'danger', onclick: (ev) => { ev.stopPropagation(); removeItem(full, e); } }, '🗑') : null));
      return tr;
    }))));
}

/* ---------- Actions ---------- */

async function openFile(path) {
  try {
    await invoke('open_remote', { path });
  } catch (e) {
    if (e === 'EXECUTABLE') {
      const name = path.split('/').pop();
      const ok = await confirmBox('Fichier exécutable',
        `« ${name} » est un programme ou un script : par sécurité, PrivaNAS ne l'ouvre pas directement. Tu peux le télécharger, puis l'ouvrir toi-même si tu lui fais confiance.`,
        'Télécharger');
      if (ok) downloadFile(path);
      return;
    }
    handleError(e);
  }
}

async function downloadFile(path) {
  try {
    const local = await invoke('download', { path });
    toast('Téléchargé : ' + local.split(/[\\/]/).pop(), 'ok');
    invoke('reveal', { path: local }).catch(() => {});
  } catch (e) { handleError(e); }
}

async function newFolder() {
  const name = await ask('Nouveau dossier', 'Nom du dossier', 'Nouveau dossier');
  if (!name) return;
  try {
    await invoke('mkdir', { path: join(state.path, name) });
    navigate(state.path);
  } catch (e) { handleError(e); }
}

async function renameItem(path, name) {
  const nn = await ask('Renommer', 'Nouveau nom', name);
  if (!nn || nn === name) return;
  try {
    await invoke('rename', { from: path, to: join(state.path, nn) });
    navigate(state.path);
  } catch (e) { handleError(e); }
}

async function removeItem(path, e) {
  if (!(await confirmBox('Supprimer ' + e.name, e.dir ? 'Le dossier et tout son contenu seront supprimés du NAS.' : 'Le fichier sera supprimé du NAS.'))) return;
  try {
    await invoke('remove', { path });
    navigate(state.path);
  } catch (err) { handleError(err); }
}

async function uploadPaths(paths) {
  if (state.path === '/') return toast('Ouvre d\'abord un dossier', 'error');
  const dir = state.path;
  try {
    const r = await invoke('upload', { paths, dir, overwrite: false });
    let sent = r.sent;
    const failed = [...r.failed];
    if (r.conflicts.length) {
      const names = r.conflicts.map((c) => c.name);
      const shown = names.slice(0, 5).map((n) => '« ' + n + ' »').join(', ') + (names.length > 5 ? ` et ${names.length - 5} autre(s)` : '');
      const replace = await confirmBox('Remplacer ?',
        `${names.length === 1 ? 'Ce fichier existe' : 'Ces fichiers existent'} déjà sur le NAS : ${shown}. Remplacer ${names.length === 1 ? 'le fichier existant' : 'les fichiers existants'} ?`,
        'Remplacer');
      if (replace) {
        // Second envoi, groupé par dossier du NAS, avec remplacement.
        const byDir = new Map();
        for (const c of r.conflicts) byDir.set(c.dir, [...(byDir.get(c.dir) || []), c.local]);
        for (const [d, locals] of byDir) {
          const r2 = await invoke('upload', { paths: locals, dir: d, overwrite: true });
          sent += r2.sent;
          failed.push(...r2.failed);
        }
      } else {
        toast(`${names.length} fichier(s) existant(s) ignoré(s)`);
      }
    }
    if (sent) toast(`${sent} fichier(s) envoyé(s)`, 'ok');
    if (failed.length) {
      const first = failed[0];
      toast(`${failed.length} échec(s) : ${first.name} (${first.error})${failed.length > 1 ? '…' : ''}`, 'error');
    }
    if (state.path === dir) navigate(dir);
  } catch (e) { handleError(e); }
}

async function pickAndUpload() {
  const picked = await T.dialog.open({ multiple: true, title: 'Fichiers à envoyer sur le NAS' });
  if (!picked) return;
  uploadPaths(Array.isArray(picked) ? picked : [picked]);
}

async function mountDialog() {
  // Seuls les dossiers réellement partagés en SMB (pas « ~homes », qui n'a pas de smb_name).
  const mountable = state.shares.filter((s) => s.smb !== false && s.smb_name && s.name !== '~homes');
  if (!mountable.length) return toast('Aucun partage SMB à monter', 'error');
  const cur = shareOf(state.path);
  const def = mountable.find((s) => s.name === cur) || mountable.find((s) => !s.personal) || mountable[0];
  const pick = h('select', {}, mountable.map((s) => {
    const o = h('option', { value: s.name }, s.label || s.name);
    if (s === def) o.selected = true;
    return o;
  }));
  const user = h('input', { type: 'text', value: state.conn.role === 'admin' ? '' : state.conn.user });
  const pass = h('input', { type: 'password' });
  const isMac = navigator.userAgent.includes('Mac');
  const res = await modal('Monter comme lecteur',
    h('div', { style: { display: 'grid', gap: '12px' } },
      h('p', { class: 'muted small', style: { margin: 0 } }, isMac
        ? 'Le partage s\'ouvrira dans le Finder, qui te demandera ton mot de passe.'
        : 'Le partage apparaîtra comme un lecteur réseau dans l\'Explorateur, et sera reconnecté au démarrage.'),
      h('label', { class: 'field' }, 'Dossier', pick),
      h('label', { class: 'field' }, 'Utilisateur NAS', user, h('span', { class: 'hint' }, 'Un compte créé dans la page Utilisateurs du NAS')),
      isMac ? null : h('label', { class: 'field' }, 'Mot de passe', pass)),
    [{ label: 'Annuler' }, { label: 'Monter', class: 'primary', value: () => ({ share: pick.value, user: user.value.trim(), password: pass.value }) }]);
  if (!res) return;
  const s = mountable.find((x) => x.name === res.share);
  if (!s) return;
  try {
    const where = await invoke('mount', { share: s.smb_name, user: res.user, password: res.password });
    toast('Partage monté : ' + where, 'ok');
  } catch (e) { handleError(e); }
}

/* ---------- Glisser-déposer et transferts ---------- */

const transfers = new Map();

function renderTransfers() {
  const box = document.getElementById('transfers');
  const items = [...transfers.values()].slice(-8);
  if (!items.length) return box.classList.add('hidden');
  box.classList.remove('hidden');
  box.replaceChildren(
    h('div', { class: 'th' }, 'Transferts', h('button', {
      class: 'ghost',
      onclick: () => { for (const [k, t] of transfers) if (t.state !== 'running') transfers.delete(k); renderTransfers(); },
    }, 'Effacer')),
    items.reverse().map((t) => {
      const pct = t.total ? Math.round((t.done / t.total) * 100) : 0;
      return h('div', { class: 'tr ' + t.state },
        h('div', { class: 'nm' }, h('span', {}, (t.kind === 'upload' ? '⇪ ' : '⬇ ') + t.name),
          h('span', { class: 'muted' }, t.state === 'done' ? 'terminé' : t.state === 'error' ? 'échec' : t.state === 'skipped' ? 'déjà présent' : pct + ' %')),
        h('div', { class: 'pbar' }, h('i', { style: { width: (t.state === 'done' ? 100 : pct) + '%' } })));
    }));
}

T.event.listen('transfer', (ev) => {
  transfers.set(ev.payload.id, ev.payload);
  renderTransfers();
});

T.webview.getCurrentWebview().onDragDropEvent((ev) => {
  const drop = document.getElementById('drop');
  const p = ev.payload;
  if (!state.conn) return;
  if (p.type === 'over' || p.type === 'enter') {
    if (state.path === '/') return;
    document.getElementById('drop-text').textContent = 'Dépose tes fichiers pour les envoyer dans ' + state.path;
    drop.classList.remove('hidden');
  } else if (p.type === 'drop') {
    drop.classList.add('hidden');
    if (p.paths?.length) uploadPaths(p.paths);
  } else {
    drop.classList.add('hidden');
  }
});

boot();
