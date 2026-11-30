//! Application PrivaNAS pour PC et Mac : trouve le NAS sur le réseau, se jumelle avec lui,
//! puis permet de parcourir, envoyer et télécharger les fichiers, et de monter un partage SMB.
//!
//! Toutes les requêtes HTTP partent de Rust (pas du webview) : le jeton ne quitte jamais ce processus.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tokio::io::AsyncWriteExt;

type R<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[derive(Serialize, Deserialize, Clone)]
struct Conn {
    url: String,
    /// Jeton d'appareil. Normalement dans le trousseau du système et absent du fichier ;
    /// présent dans le fichier seulement pour l'ancien format (migré au démarrage) ou en repli.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    token: String,
    hostname: String,
    user: String,
    /// « admin » ou « user », donné par le NAS au jumelage.
    #[serde(default)]
    role: String,
}

struct AppState {
    conn: Mutex<Option<Conn>>,
    http: reqwest::Client,
    /// Avertissement à montrer une fois (trousseau indisponible, etc.).
    warning: Mutex<Option<String>>,
}

static TRANSFER_ID: AtomicU64 = AtomicU64::new(1);

fn conf_file(app: &AppHandle) -> R<PathBuf> {
    Ok(app.path().app_config_dir().map_err(err)?.join("connexion.json"))
}

/* ---------- Stockage du jeton (trousseau du système) ---------- */

const KEYRING_SERVICE: &str = "PrivaNAS";
const KEYRING_USER: &str = "device-token";

const FALLBACK_WARN: &str = "Le trousseau du système est indisponible : le jeton de cet appareil est enregistré \
     dans un fichier dont l'accès est réservé à ton compte";

/// Trousseau natif : Gestionnaire d'identification (Windows), Trousseau (macOS), Secret Service (Linux).
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod secret {
    fn entry() -> keyring::Result<keyring::Entry> {
        keyring::Entry::new(super::KEYRING_SERVICE, super::KEYRING_USER)
    }

    pub fn set(token: &str) -> Result<(), String> {
        let e = entry().map_err(|e| e.to_string())?;
        e.set_password(token).map_err(|e| e.to_string())?;
        // Relecture : on n'efface jamais le fichier sans être sûr que le trousseau a gardé le jeton.
        match e.get_password() {
            Ok(t) if t == token => Ok(()),
            Ok(_) => Err("le trousseau a renvoyé une valeur différente".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn get() -> Result<Option<String>, String> {
        match entry().and_then(|e| e.get_password()) {
            Ok(t) => Ok(Some(t)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn delete() {
        if let Ok(e) = entry() {
            let _ = e.delete_credential();
        }
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod secret {
    pub fn set(_: &str) -> Result<(), String> {
        Err("trousseau non pris en charge sur ce système".into())
    }
    pub fn get() -> Result<Option<String>, String> {
        Err("trousseau non pris en charge sur ce système".into())
    }
    pub fn delete() {}
}

/// Restreint le fichier au seul compte courant (repli quand il contient le jeton).
fn restrict_perms(f: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(windows)]
    {
        // Le profil (AppData) est déjà réservé à l'utilisateur ; on retire en plus l'héritage des droits.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(user) = std::env::var("USERNAME") {
            let who = match std::env::var("USERDOMAIN") {
                Ok(d) if !d.is_empty() => format!("{d}\\{user}"),
                _ => user,
            };
            let _ = std::process::Command::new("icacls")
                .arg(f)
                .args(["/inheritance:r", "/grant:r", &format!("{who}:F")])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
    }
}

/// Écrit le fichier de connexion de façon atomique (temporaire puis renommage).
/// Le jeton n'y figure que si `keep_token` (repli sans trousseau).
fn write_conf(f: &Path, c: &Conn, keep_token: bool) -> R<()> {
    let mut c = c.clone();
    if !keep_token {
        c.token.clear();
    }
    let data = serde_json::to_vec_pretty(&c).map_err(err)?;
    std::fs::create_dir_all(f.parent().ok_or("Dossier de configuration invalide")?).map_err(err)?;
    let tmp = f.with_extension("json.tmp");
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        use std::io::Write;
        let mut file = o.open(&tmp).map_err(err)?;
        file.write_all(&data).map_err(err)?;
        file.sync_all().map_err(err)?;
    }
    if keep_token {
        restrict_perms(&tmp);
    }
    std::fs::rename(&tmp, f).map_err(err)
}

/// Enregistre le jumelage ; renvoie un avertissement si le trousseau n'a pas pu être utilisé.
fn save_conn(app: &AppHandle, c: &Conn) -> R<Option<String>> {
    let f = conf_file(app)?;
    match secret::set(&c.token) {
        Ok(()) => write_conf(&f, c, false).map(|_| None),
        Err(e) => write_conf(&f, c, true).map(|_| Some(format!("{FALLBACK_WARN} ({e})."))),
    }
}

/// Relit le jumelage. Un jeton trouvé dans le fichier (ancien format) est déplacé dans le
/// trousseau puis effacé du fichier ; si le trousseau échoue, le fichier est gardé mais restreint.
fn load_conn(app: &AppHandle) -> (Option<Conn>, Option<String>) {
    let Ok(f) = conf_file(app) else { return (None, None) };
    let Some(mut c) = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<Conn>(&b).ok()) else {
        return (None, None);
    };
    if !c.token.is_empty() {
        return match secret::set(&c.token) {
            Ok(()) => {
                // Si la réécriture échoue, le jeton reste aussi dans le fichier : on réessaiera au prochain lancement.
                let _ = write_conf(&f, &c, false);
                (Some(c), None)
            }
            Err(e) => {
                restrict_perms(&f);
                (Some(c), Some(format!("{FALLBACK_WARN} ({e}).")))
            }
        };
    }
    match secret::get() {
        Ok(Some(t)) if !t.is_empty() => {
            c.token = t;
            (Some(c), None)
        }
        Ok(_) => (None, None),
        Err(e) => (None, Some(format!("Impossible de lire le jeton dans le trousseau du système ({e}) : reconnecte cet ordinateur au NAS."))),
    }
}

fn conn(st: &State<'_, AppState>) -> R<Conn> {
    st.conn.lock().unwrap().clone().ok_or_else(|| "Non connecté".to_string())
}

fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

/// Erreur d'envoi d'une requête : le NAS ne répond pas (l'interface reconnaît ce préfixe).
fn net_err(e: reqwest::Error) -> String {
    format!("NAS injoignable : {e}")
}

/// Nom de fichier utilisable localement (surtout sous Windows) : caractères interdits,
/// caractères de contrôle, noms réservés et point/espace final remplacés par « _ ».
fn safe_local_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    let kept = s.trim_end_matches(['.', ' ']).len();
    if kept < s.len() {
        let n = s.len() - kept;
        s.truncate(kept);
        s.push_str(&"_".repeat(n));
    }
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    if reserved {
        s.insert(0, '_');
    }
    if s.is_empty() {
        s = "fichier".into();
    }
    s
}

/// Nom local d'un chemin du NAS.
fn local_name_of(path: &str) -> String {
    safe_local_name(path.rsplit('/').next().unwrap_or("fichier"))
}

/// Extensions qu'on n'ouvre jamais directement (exécutables, scripts, raccourcis).
const EXEC_EXT: &[&str] = &[
    "exe", "bat", "cmd", "com", "msi", "msp", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "lnk",
    "scr", "pif", "cpl", "reg", "jar", "app", "command", "sh", "url", "appref-ms",
];

fn is_executable(name: &str) -> bool {
    let n = name.trim_end_matches(['.', ' ', '_']).to_ascii_lowercase();
    n.rsplit_once('.').is_some_and(|(_, ext)| EXEC_EXT.contains(&ext))
}

async fn check(r: reqwest::Response) -> R<Value> {
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if status.as_u16() == 401 {
        return Err("SESSION".into());
    }
    if !status.is_success() {
        return Err(v["error"].as_str().map(String::from).unwrap_or_else(|| format!("Erreur {status}")));
    }
    Ok(v)
}

fn normalize_url(u: &str) -> String {
    let u = u.trim().trim_end_matches('/');
    if u.starts_with("http://") || u.starts_with("https://") { u.to_string() } else { format!("http://{u}") }
}

fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).split(['/', ':']).next().unwrap_or("").to_string()
}

fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| {
            std::process::Command::new("scutil").args(["--get", "ComputerName"]).output().ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "Mon ordinateur".into())
}

/* ---------- Connexion ---------- */

/// Cherche les NAS PrivaNAS sur le réseau local (balayage du /24 de la machine).
#[tauri::command]
async fn discover(st: State<'_, AppState>) -> R<Vec<Value>> {
    let local = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:80").map(|_| s))
        .and_then(|s| s.local_addr())
        .map_err(|_| "Impossible de déterminer le réseau local".to_string())?;
    let std::net::IpAddr::V4(ip) = local.ip() else { return Ok(vec![]) };
    let o = ip.octets();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(600))
        .timeout(Duration::from_millis(1500))
        .build()
        .map_err(err)?;
    let mut set = tokio::task::JoinSet::new();
    for last in 1..=254u8 {
        let url = format!("http://{}.{}.{}.{last}", o[0], o[1], o[2]);
        let c = client.clone();
        set.spawn(async move {
            let v: Value = c.get(format!("{url}/api/auth/status")).send().await.ok()?.json().await.ok()?;
            let is_nas = v["product"] == "privanas" || v.get("setup_required").is_some();
            is_nas.then(|| json!({ "url": url, "hostname": v["hostname"], "version": v["version"] }))
        });
    }
    let mut out = Vec::new();
    while let Some(r) = set.join_next().await {
        if let Ok(Some(v)) = r {
            out.push(v);
        }
    }
    out.sort_by(|a, b| a["url"].as_str().cmp(&b["url"].as_str()));
    let _ = st; // l'état n'est pas utilisé ici
    Ok(out)
}

#[tauri::command]
async fn pair(app: AppHandle, st: State<'_, AppState>, url: String, username: String, password: String) -> R<Value> {
    let url = normalize_url(&url);
    let r = st
        .http
        .post(format!("{url}/api/devices/pair"))
        .json(&json!({
            "username": username,
            "password": password,
            "name": computer_name(),
            "platform": match std::env::consts::OS { "windows" => "Windows", "macos" => "macOS", o => o },
        }))
        .send()
        .await
        .map_err(|e| format!("NAS injoignable : {e}"))?;
    let v = match check(r).await {
        Err(e) if e == "SESSION" => return Err("Identifiants invalides".into()),
        other => other?,
    };
    let c = Conn {
        url,
        token: v["token"].as_str().unwrap_or_default().to_string(),
        hostname: v["hostname"].as_str().unwrap_or("PrivaNAS").to_string(),
        user: username,
        role: v["role"].as_str().unwrap_or("user").to_string(),
    };
    if c.token.is_empty() {
        return Err("Le NAS n'a pas fourni de jeton".into());
    }
    let warning = save_conn(&app, &c)?;
    *st.conn.lock().unwrap() = Some(c.clone());
    Ok(json!({ "url": c.url, "hostname": c.hostname, "user": c.user, "role": c.role, "warning": warning }))
}

/// Jumelage en cours (null sinon). `warning` : avertissement de stockage à afficher une fois.
#[tauri::command]
fn current(st: State<'_, AppState>) -> Value {
    let warning = st.warning.lock().unwrap().take();
    match st.conn.lock().unwrap().as_ref() {
        Some(c) => json!({ "url": c.url, "hostname": c.hostname, "user": c.user, "role": c.role, "warning": warning }),
        None if warning.is_some() => json!({ "none": true, "warning": warning }),
        None => Value::Null,
    }
}

/// Oublie le NAS : révoque le jeton côté NAS (DELETE /api/devices/self, erreurs ignorées :
/// NAS injoignable, jeton déjà révoqué…) puis efface le jeton local (trousseau et fichier).
/// `revoke: false` saute l'appel réseau (jeton déjà refusé par le NAS).
#[tauri::command]
async fn forget(app: AppHandle, st: State<'_, AppState>, revoke: Option<bool>) -> R<()> {
    let c = st.conn.lock().unwrap().take();
    if let Some(c) = c.filter(|c| revoke.unwrap_or(true) && !c.token.is_empty()) {
        let _ = st
            .http
            .delete(format!("{}/api/devices/self", c.url))
            .bearer_auth(&c.token)
            .timeout(Duration::from_secs(4))
            .send()
            .await;
    }
    secret::delete();
    let f = conf_file(&app)?;
    if f.exists() {
        std::fs::remove_file(f).map_err(err)?;
    }
    Ok(())
}

/* ---------- Fichiers ---------- */

#[tauri::command]
async fn list(st: State<'_, AppState>, path: String) -> R<Value> {
    let c = conn(&st)?;
    let r = st.http.get(format!("{}/api/files?path={}", c.url, enc(&path))).bearer_auth(&c.token).send().await.map_err(net_err)?;
    check(r).await
}

#[tauri::command]
async fn mkdir(st: State<'_, AppState>, path: String) -> R<Value> {
    let c = conn(&st)?;
    let r = st.http.post(format!("{}/api/files/mkdir", c.url)).bearer_auth(&c.token).json(&json!({ "path": path })).send().await.map_err(net_err)?;
    check(r).await
}

#[tauri::command]
async fn rename(st: State<'_, AppState>, from: String, to: String) -> R<Value> {
    let c = conn(&st)?;
    let r = st.http.post(format!("{}/api/files/rename", c.url)).bearer_auth(&c.token).json(&json!({ "from": from, "to": to })).send().await.map_err(net_err)?;
    check(r).await
}

#[tauri::command]
async fn remove(st: State<'_, AppState>, path: String) -> R<Value> {
    let c = conn(&st)?;
    let r = st.http.delete(format!("{}/api/files?path={}", c.url, enc(&path))).bearer_auth(&c.token).send().await.map_err(net_err)?;
    check(r).await
}

fn emit_progress(app: &AppHandle, id: u64, name: &str, kind: &str, done: u64, total: u64, state: &str) {
    let _ = app.emit("transfer", json!({ "id": id, "name": name, "kind": kind, "done": done, "total": total, "state": state }));
}

/// Nom libre dans un dossier : « fichier (2).ext » si besoin.
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap()
}

/// Télécharge `path` vers `dest` en passant par un fichier temporaire unique ;
/// émet toujours un état final (done ou error) et supprime le temporaire en cas d'échec.
async fn fetch_to(app: &AppHandle, st: &State<'_, AppState>, path: &str, dest: &Path) -> R<()> {
    let c = conn(st)?;
    let name = path.rsplit('/').next().unwrap_or("fichier").to_string();
    let id = TRANSFER_ID.fetch_add(1, Ordering::Relaxed);
    let part = {
        let mut s = dest.as_os_str().to_os_string();
        s.push(format!(".{id}.privanas-part"));
        PathBuf::from(s)
    };
    emit_progress(app, id, &name, "download", 0, 0, "running");
    let mut done = 0u64;
    match fetch_inner(app, &st.http, &c, path, &part, dest, id, &name, &mut done).await {
        Ok(total) => {
            emit_progress(app, id, &name, "download", done, total.max(done), "done");
            Ok(())
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            emit_progress(app, id, &name, "download", done, 0, "error");
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_inner(
    app: &AppHandle,
    http: &reqwest::Client,
    c: &Conn,
    path: &str,
    part: &Path,
    dest: &Path,
    id: u64,
    name: &str,
    done: &mut u64,
) -> R<u64> {
    let r = http.get(format!("{}/api/files/download?path={}", c.url, enc(path))).bearer_auth(&c.token).send().await.map_err(net_err)?;
    if !r.status().is_success() {
        return Err(check(r).await.err().unwrap_or_else(|| "Téléchargement refusé".into()));
    }
    let total = r.content_length().unwrap_or(0);
    let mut f = tokio::fs::File::create(part).await.map_err(err)?;
    let mut stream = r.bytes_stream();
    let mut last = 0u64;
    emit_progress(app, id, name, "download", 0, total, "running");
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Transfert interrompu : {e}"))?;
        f.write_all(&chunk).await.map_err(err)?;
        *done += chunk.len() as u64;
        if *done - last > 512 * 1024 {
            last = *done;
            emit_progress(app, id, name, "download", *done, total, "running");
        }
    }
    f.flush().await.map_err(err)?;
    drop(f);
    if total > 0 && *done != total {
        return Err("Transfert incomplet".into());
    }
    tokio::fs::rename(part, dest).await.map_err(err)?;
    Ok(total)
}

/// Télécharge dans le dossier Téléchargements et renvoie le chemin local.
#[tauri::command]
async fn download(app: AppHandle, st: State<'_, AppState>, path: String) -> R<String> {
    let dir = dirs::download_dir().ok_or("Dossier Téléchargements introuvable")?;
    let dest = unique_path(&dir, &local_name_of(&path));
    fetch_to(&app, &st, &path, &dest).await?;
    Ok(dest.to_string_lossy().into_owned())
}

/// Ouvre un fichier du NAS avec l'application par défaut (copie temporaire).
/// Les exécutables sont refusés (erreur « EXECUTABLE ») : l'interface propose de les télécharger.
#[tauri::command]
async fn open_remote(app: AppHandle, st: State<'_, AppState>, path: String) -> R<()> {
    let name = local_name_of(&path);
    if is_executable(&name) {
        return Err("EXECUTABLE".into());
    }
    let dir = std::env::temp_dir().join("privanas");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let dest = dir.join(&name);
    fetch_to(&app, &st, &path, &dest).await?;
    app.opener().open_path(dest.to_string_lossy(), None::<&str>).map_err(err)
}

enum Put {
    Done,
    /// Le fichier existe déjà sur le NAS (409) : rien n'a été remplacé.
    Exists,
}

/// Envoie un fichier ; émet toujours un état final (done, skipped ou error).
async fn put_file(app: &AppHandle, st: &State<'_, AppState>, local: &Path, remote: &str, overwrite: bool) -> R<Put> {
    let c = conn(st)?;
    let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let id = TRANSFER_ID.fetch_add(1, Ordering::Relaxed);
    emit_progress(app, id, &name, "upload", 0, 0, "running");
    let res = put_inner(app, &st.http, &c, local, remote, overwrite, id, &name).await;
    match &res {
        Ok((Put::Done, total)) => emit_progress(app, id, &name, "upload", *total, *total, "done"),
        Ok((Put::Exists, total)) => emit_progress(app, id, &name, "upload", 0, *total, "skipped"),
        Err(_) => emit_progress(app, id, &name, "upload", 0, 0, "error"),
    }
    res.map(|(p, _)| p)
}

#[allow(clippy::too_many_arguments)]
async fn put_inner(
    app: &AppHandle,
    http: &reqwest::Client,
    c: &Conn,
    local: &Path,
    remote: &str,
    overwrite: bool,
    id: u64,
    name: &str,
) -> R<(Put, u64)> {
    let total = tokio::fs::metadata(local).await.map_err(err)?.len();
    let file = tokio::fs::File::open(local).await.map_err(err)?;
    let app2 = app.clone();
    let name2 = name.to_string();
    let mut done = 0u64;
    let mut last = 0u64;
    let stream = tokio_util::io::ReaderStream::with_capacity(file, 256 * 1024).map(move |chunk| {
        if let Ok(c) = &chunk {
            done += c.len() as u64;
            if done - last > 512 * 1024 || done == total {
                last = done;
                emit_progress(&app2, id, &name2, "upload", done, total, "running");
            }
        }
        chunk
    });
    emit_progress(app, id, name, "upload", 0, total, "running");
    // Le NAS lit `overwrite` comme un booléen serde : « true » (et non « 1 »).
    let r = http
        .put(format!("{}/api/files/upload?path={}{}", c.url, enc(remote), if overwrite { "&overwrite=true" } else { "" }))
        .bearer_auth(&c.token)
        .header(reqwest::header::CONTENT_LENGTH, total)
        .body(reqwest::Body::wrap_stream(stream))
        .send()
        .await
        .map_err(net_err)?;
    if r.status() == reqwest::StatusCode::CONFLICT && !overwrite {
        return Ok((Put::Exists, total));
    }
    check(r).await.map(|_| (Put::Done, total))
}

/// Noms des fichiers (pas des dossiers) d'un dossier du NAS ; vide si illisible.
async fn remote_files(http: &reqwest::Client, c: &Conn, dir: &str) -> R<HashSet<String>> {
    let r = http.get(format!("{}/api/files?path={}", c.url, enc(dir))).bearer_auth(&c.token).send().await.map_err(net_err)?;
    let v = match check(r).await {
        Ok(v) => v,
        Err(e) if e == "SESSION" => return Err(e),
        Err(_) => return Ok(HashSet::new()),
    };
    Ok(v["entries"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|e| e["dir"] != true)
                .filter_map(|e| e["name"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default())
}

/// Envoie des fichiers et dossiers (récursivement) dans un dossier du NAS.
/// Une erreur sur un fichier n'arrête pas le lot. Sans `overwrite`, les fichiers déjà présents
/// sont ignorés et renvoyés dans `conflicts` (chemin local + dossier du NAS) pour un second envoi.
#[tauri::command]
async fn upload(app: AppHandle, st: State<'_, AppState>, paths: Vec<String>, dir: String, overwrite: Option<bool>) -> R<Value> {
    let overwrite = overwrite.unwrap_or(false);
    let c = conn(&st)?;
    let mut stack: Vec<(PathBuf, String)> = paths.into_iter().rev().map(|p| (PathBuf::from(p), dir.clone())).collect();
    let mut sent = 0u32;
    let mut failed: Vec<Value> = Vec::new();
    let mut conflicts: Vec<Value> = Vec::new();
    let mut existing: HashMap<String, HashSet<String>> = HashMap::new();
    while let Some((local, remote_dir)) = stack.pop() {
        let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let remote = format!("{}/{}", remote_dir.trim_end_matches('/'), name);
        if local.is_dir() {
            let _ = mkdir(st.clone(), remote.clone()).await; // existe peut-être déjà
            match std::fs::read_dir(&local) {
                Ok(rd) => {
                    let mut kids: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
                    kids.sort();
                    stack.extend(kids.into_iter().rev().map(|p| (p, remote.clone())));
                }
                Err(e) => failed.push(json!({ "name": local.to_string_lossy(), "error": e.to_string() })),
            }
            continue;
        }
        // Vérification préalable : le NAS répond 409 avant de lire le corps, ce qui peut couper l'envoi.
        if !overwrite {
            if !existing.contains_key(&remote_dir) {
                let set = remote_files(&st.http, &c, &remote_dir).await?;
                existing.insert(remote_dir.clone(), set);
            }
            if existing[&remote_dir].contains(&name) {
                conflicts.push(json!({ "local": local.to_string_lossy(), "dir": remote_dir, "name": name }));
                continue;
            }
        }
        match put_file(&app, &st, &local, &remote, overwrite).await {
            Ok(Put::Done) => sent += 1,
            Ok(Put::Exists) => conflicts.push(json!({ "local": local.to_string_lossy(), "dir": remote_dir, "name": name })),
            Err(e) if e == "SESSION" => return Err(e),
            Err(e) => failed.push(json!({ "name": name, "error": e })),
        }
    }
    Ok(json!({ "sent": sent, "failed": failed, "conflicts": conflicts }))
}

/* ---------- Système ---------- */

#[tauri::command]
fn reveal(app: AppHandle, path: String) -> R<()> {
    app.opener().reveal_item_in_dir(path).map_err(err)
}

#[tauri::command]
fn open_downloads(app: AppHandle) -> R<()> {
    let d = dirs::download_dir().ok_or("Dossier Téléchargements introuvable")?;
    app.opener().open_path(d.to_string_lossy(), None::<&str>).map_err(err)
}

#[tauri::command]
fn open_web(app: AppHandle, st: State<'_, AppState>) -> R<()> {
    let c = conn(&st)?;
    app.opener().open_url(c.url, None::<&str>).map_err(err)
}

/// Monte un partage SMB comme lecteur réseau (Windows) ou dans le Finder (macOS).
#[tauri::command]
async fn mount(app: AppHandle, st: State<'_, AppState>, share: String, user: String, password: String) -> R<String> {
    let c = conn(&st)?;
    let host = host_of(&c.url);
    if share.is_empty() || share.contains(['/', '\\', '"']) || user.contains(['"', ' ']) {
        return Err("Paramètres invalides".into());
    }
    #[cfg(target_os = "windows")]
    {
        // Appel direct de l'API Windows : le mot de passe ne passe par aucune ligne de commande
        // (net use / cmdkey le rendraient visible dans la liste des processus).
        let unc = format!(r"\\{host}\{share}");
        let letter = tokio::task::spawn_blocking(move || win_mount(&host, &share, &user, password))
            .await
            .map_err(err)??;
        if !letter.is_empty() {
            let _ = app.opener().open_path(format!("{letter}\\"), None::<&str>);
        }
        return Ok(if letter.is_empty() { unc } else { letter });
    }
    #[cfg(not(target_os = "windows"))]
    {
        drop(password); // le Finder demande le mot de passe lui-même (jamais sur une ligne de commande)
        let url = format!("smb://{}@{host}/{}", enc(&user), enc(&share));
        app.opener().open_url(url.clone(), None::<&str>).map_err(err)?;
        Ok(url)
    }
}

#[cfg(target_os = "windows")]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Connecte \\hote\partage à la première lettre libre et renvoie cette lettre (« Z: »).
/// Les identifiants sont aussi enregistrés dans le Gestionnaire d'identification (équivalent
/// de « cmdkey /add », via CredWriteW) pour que Windows reconnecte le lecteur au démarrage.
#[cfg(target_os = "windows")]
fn win_mount(host: &str, share: &str, user: &str, password: String) -> R<String> {
    use windows_sys::Win32::NetworkManagement::WNet::{
        WNetUseConnectionW, CONNECT_REDIRECT, CONNECT_UPDATE_PROFILE, NETRESOURCEW, RESOURCETYPE_DISK,
    };
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredWriteW, CREDENTIALW, CRED_PERSIST_ENTERPRISE, CRED_TYPE_DOMAIN_PASSWORD,
    };

    let mut target = wide(host);
    let mut wuser = wide(user);
    let mut pw = wide(&password);
    drop(password);
    let blob_len = (pw.len() - 1) * 2; // sans le zéro final
    let cred = CREDENTIALW {
        Type: CRED_TYPE_DOMAIN_PASSWORD,
        TargetName: target.as_mut_ptr(),
        UserName: wuser.as_mut_ptr(),
        CredentialBlobSize: blob_len as u32,
        CredentialBlob: pw.as_mut_ptr() as *mut u8,
        Persist: CRED_PERSIST_ENTERPRISE,
        ..Default::default()
    };
    // SAFETY : tous les pointeurs désignent des tampons vivants jusqu'à la fin de la fonction.
    let saved = unsafe { CredWriteW(&cred, 0) } != 0;

    let mut remote = wide(&format!(r"\\{host}\{share}"));
    let res = NETRESOURCEW { dwType: RESOURCETYPE_DISK, lpRemoteName: remote.as_mut_ptr(), ..Default::default() };
    let mut access = [0u16; 260];
    let mut size = access.len() as u32;
    let mut result = 0u32;
    // SAFETY : idem ; `access`/`size` décrivent un tampon valide.
    let rc = unsafe {
        WNetUseConnectionW(
            std::ptr::null_mut(),
            &res,
            pw.as_ptr(),
            wuser.as_ptr(),
            CONNECT_UPDATE_PROFILE | CONNECT_REDIRECT,
            access.as_mut_ptr(),
            &mut size,
            &mut result,
        )
    };
    pw.iter_mut().for_each(|c| *c = 0);
    if rc != 0 {
        if saved {
            // Identifiants refusés ou partage absent : on ne garde pas un identifiant inutile.
            unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_DOMAIN_PASSWORD, 0) };
        }
        let msg = std::io::Error::from_raw_os_error(rc as i32);
        return Err(format!("Montage refusé par Windows : {msg}"));
    }
    let n = access.iter().position(|&c| c == 0).unwrap_or(access.len());
    Ok(String::from_utf16_lossy(&access[..n]))
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let (saved, warning) = load_conn(app.handle());
            app.manage(AppState {
                conn: Mutex::new(saved),
                warning: Mutex::new(warning),
                http: reqwest::Client::builder().connect_timeout(Duration::from_secs(5)).build()?,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            discover, pair, current, forget, list, mkdir, rename, remove, download, open_remote, upload,
            reveal, open_downloads, open_web, mount
        ])
        .run(tauri::generate_context!())
        .expect("erreur au lancement de PrivaNAS");
}
