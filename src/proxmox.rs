//! Sauvegarde de serveurs Proxmox VE sur PrivaNAS (plusieurs serveurs possibles).
//!
//! Pour chaque serveur, PrivaNAS se connecte avec un jeton API puis :
//!   1. ouvre le partage NFS `proxmox-backup` aux nœuds de tous les serveurs connectés (no_root_squash) ;
//!   2. ajoute le stockage `privanas` dans le datacenter, pointant vers un sous-dossier propre au serveur
//!      (deux serveurs peuvent avoir une VM 100 : leurs sauvegardes ne doivent pas se mélanger,
//!      sinon la rétention « garder les N dernières » de l'un effacerait celles de l'autre) ;
//!   3. crée ou met à jour son job de sauvegarde planifié (toutes les machines ou une sélection).
//!
//! L'ancienne configuration (un seul serveur) est reprise telle quelle, avec son dossier d'origine.

use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use axum::{
    extract::{Path, State},
    routing::{delete, get, post},
    Json, Router,
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{bad, ApiResult, AppError};
use crate::{exec, shares, storage, AppState};

const CONFIG: &str = "/etc/privanas/proxmox.json";
pub const SHARE: &str = "proxmox-backup";
const STORAGE_ID: &str = "privanas";
const JOB_COMMENT: &str = "PrivaNAS";

#[derive(Serialize, Deserialize, Clone)]
struct PveConfig {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    url: String,
    token_id: String,
    token_secret: String,
    insecure: bool,
    nas_address: String,
    /// Sous-dossier de /srv/pool/proxmox-backup ; vide = racine (serveur repris de l'ancienne version).
    #[serde(default)]
    subdir: String,
    /// Adresses des nœuds, mémorisées pour ouvrir le partage NFS sans interroger chaque serveur.
    #[serde(default)]
    node_ips: Vec<String>,
    #[serde(default)]
    job: Option<JobCfg>,
    /// Le stockage Proxmox pointe sur le sous-dossier de ce serveur (vérifié à la configuration) :
    /// il reçoit alors son propre export NFS, limité à ce sous-dossier. Faux (défaut, anciennes
    /// configurations, stockage existant à la racine) : accès par le partage racine, comme avant.
    #[serde(default)]
    isolated: bool,
}

#[derive(Serialize, Deserialize, Clone)]
struct JobCfg {
    schedule: String,
    keep_last: u32,
    /// VM/CT à sauvegarder ; vide = toutes.
    #[serde(default)]
    vmids: Vec<u32>,
}

#[derive(Serialize, Deserialize, Default)]
struct Servers {
    servers: Vec<PveConfig>,
}

fn host_of(url: &str) -> String {
    let rest = url.trim_start_matches("https://");
    let hp = rest.split('/').next().unwrap_or("");
    // IPv6 entre crochets : « [fd00::5]:8006 » → « fd00::5 ».
    let host = match hp.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => hp.split(':').next().unwrap_or(""),
    };
    if host.is_empty() { "proxmox".into() } else { host.to_string() }
}

/// Adresses IP exactes d'une liste de clients NFS (les plages et « * » sont écartées).
fn exact_ips(clients: &str) -> Vec<String> {
    clients.split_whitespace().filter(|ip| ip.parse::<std::net::IpAddr>().is_ok()).map(String::from).collect()
}

/// Migre l'ancien format (un objet PveConfig unique) vers la liste.
///
/// `share_clients` : clients NFS actuels du partage (`None` s'il n'a pas pu être lu). Renvoie aussi
/// si la migration est complète, c.-à-d. enregistrable : si le partage n'a pas pu être lu, on ne
/// fige pas un serveur sans adresses (il perdrait son accès NFS au prochain serveur configuré).
fn migrate_legacy(raw: Value, share_clients: Option<Option<&str>>) -> Result<(PveConfig, bool)> {
    let mut c: PveConfig = serde_json::from_value(raw)?;
    c.id = "pve1".into();
    if c.name.trim().is_empty() {
        c.name = host_of(&c.url);
    }
    // Dossier d'origine : la racine du partage, où se trouvent déjà ses sauvegardes.
    c.subdir = String::new();
    let mut complete = true;
    // Adresses déjà autorisées sur le partage : sans elles, ce serveur perdrait son accès NFS
    // dès qu'on en configurerait un autre.
    if c.node_ips.is_empty() {
        match share_clients {
            Some(Some(clients)) => c.node_ips = exact_ips(clients),
            Some(None) => {}
            None => complete = false,
        }
    }
    Ok((c, complete))
}

/// Charge la liste des serveurs (et migre l'ancien format à un seul serveur).
fn load_all() -> Result<Vec<PveConfig>> {
    let Some(raw) = exec::read_json::<Value>(CONFIG)? else { return Ok(vec![]) };
    if raw.get("servers").is_some() {
        return Ok(serde_json::from_value::<Servers>(raw)?.servers);
    }
    let shares = shares::load().ok();
    let clients = shares.as_ref().map(|all| all.iter().find(|s| s.name == SHARE).map(|s| s.nfs_clients.as_str()));
    let (c, complete) = migrate_legacy(raw, clients)?;
    let list = vec![c];
    if complete {
        save_all(&list)?;
    } else {
        tracing::warn!("Proxmox : partages illisibles, migration de l'ancienne configuration reportée");
    }
    Ok(list)
}

fn save_all(list: &[PveConfig]) -> Result<()> {
    exec::write_json(CONFIG, &Servers { servers: list.to_vec() })?;
    exec::chmod_private(CONFIG)
}

fn find(id: &str) -> Result<PveConfig, AppError> {
    load_all()?.into_iter().find(|c| c.id == id).ok_or_else(|| bad("Serveur Proxmox introuvable"))
}

fn export_path(c: &PveConfig) -> String {
    if c.subdir.is_empty() {
        format!("{}/{SHARE}", storage::POOL)
    } else {
        format!("{}/{SHARE}/{}", storage::POOL, c.subdir)
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/proxmox", get(status))
        .route("/api/proxmox/servers", post(connect))
        .route("/api/proxmox/servers/{id}", delete(disconnect))
        .route("/api/proxmox/servers/{id}/setup", post(setup))
        .route("/api/proxmox/servers/{id}/backup-now", post(backup_now))
        .route("/api/proxmox/servers/{id}/backups", get(backups))
        .route("/api/proxmox/servers/{id}/guests", get(guests))
}

/* ---------- Client API ---------- */

fn mock(method: &Method, path: &str) -> Value {
    match (method.as_str(), path) {
        ("GET", "/version") => json!({ "version": "9.1.1", "release": "9.1" }),
        ("GET", "/nodes") => json!([{ "node": "pve", "status": "online" }, { "node": "pve2", "status": "online" }]),
        ("GET", "/cluster/status") => json!([
            { "type": "cluster", "name": "datacenter" },
            { "type": "node", "name": "pve", "ip": "192.168.1.5", "online": 1 },
            { "type": "node", "name": "pve2", "ip": "192.168.1.24", "online": 1 }
        ]),
        ("GET", "/storage") | ("GET", "/cluster/backup") => json!([]),
        ("GET", p) if p.starts_with("/cluster/resources") => json!([
            { "vmid": 100, "name": "vds-flash", "type": "qemu", "node": "pve", "status": "running", "maxdisk": 1_073_741_824_000u64, "template": 0 },
            { "vmid": 101, "name": "bot-priva", "type": "qemu", "node": "pve", "status": "running", "maxdisk": 19_864_223_744u64, "template": 0 },
            { "vmid": 102, "name": "vps-dgelec", "type": "lxc", "node": "pve2", "status": "running", "maxdisk": 8_589_934_592u64, "template": 0 },
            { "vmid": 103, "name": "vps-kiray", "type": "lxc", "node": "pve2", "status": "stopped", "maxdisk": 8_589_934_592u64, "template": 0 },
            { "vmid": 9003, "name": "tpl-ubuntu", "type": "qemu", "node": "pve", "status": "stopped", "maxdisk": 3_758_096_384u64, "template": 1 }
        ]),
        ("GET", p) if p.contains("/content") => json!([
            { "volid": "privanas:backup/vzdump-qemu-100-2026_11_28-02_00_04.vma.zst", "vmid": 100, "size": 4_831_838_208u64, "ctime": 1_795_831_204u64, "format": "vma.zst" },
            { "volid": "privanas:backup/vzdump-lxc-101-2026_11_28-02_06_41.tar.zst", "vmid": 101, "size": 912_261_120u64, "ctime": 1_795_831_601u64, "format": "tar.zst" }
        ]),
        ("POST", p) if p.ends_with("/vzdump") => json!("UPID:pve:0000ABCD:00000000:00000000:vzdump::root@pam:"),
        _ => Value::Null,
    }
}

async fn call(c: &PveConfig, method: Method, path: &str, form: &[(&str, String)]) -> Result<Value> {
    if exec::dry_run() {
        tracing::info!("[simulation] Proxmox {} {method} {path}", c.id);
        return Ok(mock(&method, path));
    }
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(c.insecure)
        .timeout(Duration::from_secs(20))
        .build()?;
    let url = format!("{}/api2/json{path}", c.url.trim_end_matches('/'));
    let mut req = client
        .request(method.clone(), &url)
        .header("Authorization", format!("PVEAPIToken={}={}", c.token_id, c.token_secret));
    if !form.is_empty() {
        req = req.form(form);
    }
    let resp = req.send().await.map_err(|e| anyhow!("Proxmox injoignable ({url}) : {e}"))?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let detail = if body["errors"].is_object() { body["errors"].to_string() } else { body["message"].as_str().unwrap_or("").to_string() };
        if status.as_u16() == 401 {
            bail!("Jeton API refusé par Proxmox (401)");
        }
        bail!("Proxmox a répondu {status} sur {method} {path} {detail}");
    }
    Ok(body["data"].clone())
}

/* ---------- Validation ---------- */

fn validate_url(u: &str) -> Result<(), AppError> {
    let ok = u.starts_with("https://")
        && u.len() <= 200
        && u[8..].chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]/".contains(c))
        && !u[8..].is_empty();
    if !ok {
        return Err(bad("Adresse invalide, ex. https://192.168.1.5:8006"));
    }
    Ok(())
}

fn validate_token(id: &str, secret: &str) -> Result<(), AppError> {
    let id_ok = id.len() <= 128
        && id.contains('@')
        && id.contains('!')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || "@!._-".contains(c));
    if !id_ok {
        return Err(bad("Identifiant de jeton invalide, ex. root@pam!privanas"));
    }
    if secret.is_empty() || secret.len() > 128 || !secret.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(bad("Secret du jeton invalide"));
    }
    Ok(())
}

/// Identifiant court et unique tiré du nom (ex. « Lune maison » → « lune-maison »).
fn make_id(name: &str, taken: &[String]) -> String {
    let mut base: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    base.truncate(24);
    // La troncature peut laisser un « - » final (« …-b » coupé juste après le tiret).
    base = base.trim_end_matches('-').to_string();
    if base.is_empty() || !base.starts_with(|c: char| c.is_ascii_alphabetic()) {
        base = format!("pve-{base}").trim_end_matches('-').to_string();
    }
    // L'identifiant sert de sous-dossier dans le partage. Un serveur repris de l'ancienne version
    // utilise la racine du partage, où Proxmox range ses dossiers « dump », « images »… : un nouveau
    // serveur nommé « dump » mélangerait ses sauvegardes aux siennes (et la rétention de l'un
    // effacerait celles de l'autre).
    let unavailable = |c: &str| taken.iter().any(|t| t == c) || PVE_STORAGE_DIRS.contains(&c);
    if !unavailable(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(|c| !unavailable(c)).unwrap()
}

/// Dossiers créés par Proxmox à la racine d'un stockage NFS.
const PVE_STORAGE_DIRS: &[&str] = &["dump", "images", "template", "private", "snippets", "import", "lost-found"];

fn host_port(url: &str) -> String {
    let rest = url.trim_start_matches("https://");
    let hp = rest.split('/').next().unwrap_or(rest);
    if hp.contains(':') && !hp.ends_with(']') { hp.to_string() } else { format!("{hp}:8006") }
}

/// Adresse locale que Proxmox utilisera pour joindre le NAS (interface de la route vers Proxmox).
async fn detect_local_ip(url: &str) -> Option<String> {
    let target = tokio::net::lookup_host(host_port(url)).await.ok()?.next()?;
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect(target).ok()?;
    Some(sock.local_addr().ok()?.ip().to_string())
}

/* ---------- Outils ---------- */

async fn list_guests(c: &PveConfig) -> Result<Vec<Value>> {
    let res = call(c, Method::GET, "/cluster/resources?type=vm", &[]).await?;
    let mut out: Vec<Value> = res
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["template"].as_u64().unwrap_or(0) == 0)
        .filter_map(|g| {
            Some(json!({
                "vmid": g["vmid"].as_u64()?,
                "name": g["name"].as_str().unwrap_or(""),
                "type": if g["type"] == "lxc" { "CT" } else { "VM" },
                "node": g["node"].as_str().unwrap_or(""),
                "status": g["status"].as_str().unwrap_or(""),
                "disk": g["maxdisk"].as_u64().unwrap_or(0),
            }))
        })
        .collect();
    out.sort_by_key(|g| g["vmid"].as_u64());
    Ok(out)
}

async fn node_ips(c: &PveConfig) -> Result<Vec<String>> {
    let st = call(c, Method::GET, "/cluster/status", &[]).await?;
    let mut ips: Vec<String> = st
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["type"] == "node")
        .filter_map(|n| n["ip"].as_str().map(String::from))
        // Un serveur compromis ne doit pas pouvoir faire ouvrir le partage root à « * » ou à une plage.
        .filter(|ip| ip.parse::<std::net::IpAddr>().is_ok())
        .collect();
    if ips.is_empty() {
        // Nœud seul : on prend l'adresse résolue de l'URL.
        if let Some(a) = tokio::net::lookup_host(host_port(&c.url)).await?.next() {
            ips.push(a.ip().to_string());
        }
    }
    ips.sort();
    ips.dedup();
    Ok(ips)
}

async fn online_nodes(c: &PveConfig) -> Result<Vec<String>> {
    let nodes = call(c, Method::GET, "/nodes", &[]).await?;
    Ok(nodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["status"] == "online")
        .filter_map(|n| n["node"].as_str().map(String::from))
        .filter(|n| exec::is_simple_name(n, 64))
        .collect())
}

/// Client NFS factice qui « ferme » le partage : shares impose au moins un client à un partage NFS,
/// et un partage sans SMB ni NFS est refusé.
const CLOSED_CLIENT: &str = "127.0.0.1";

/// Clients NFS du partage pour la liste de serveurs donnée.
///
/// - adresses des nœuds de chaque serveur dont la sauvegarde est configurée ;
/// - si l'un d'eux n'a aucune adresse connue (configuration reprise sans adresses), les clients
///   actuels du partage sont conservés : on ne retire jamais l'accès d'un serveur configuré ;
/// - vide si plus aucun serveur n'est configuré (le partage doit alors être fermé).
fn share_clients(list: &[PveConfig], current: Option<&str>) -> Vec<String> {
    let configured: Vec<&PveConfig> = list.iter().filter(|c| c.job.is_some()).collect();
    // Seuls les serveurs exportés à la racine (repris de l'ancienne version) ; les autres ont leur
    // propre export limité à leur sous-dossier (voir `sub_exports`).
    let mut ips: Vec<String> = configured.iter().filter(|c| !is_isolated(c)).flat_map(|c| c.node_ips.iter().cloned()).collect();
    if configured.iter().any(|c| c.node_ips.is_empty()) {
        ips.extend(exact_ips(current.unwrap_or("")).into_iter().filter(|ip| ip != CLOSED_CLIENT));
    }
    ips.retain(|ip| ip.parse::<std::net::IpAddr>().is_ok());
    ips.sort();
    ips.dedup();
    ips
}

fn backup_share(clients: &[String]) -> shares::Share {
    let open = !clients.is_empty();
    shares::Share {
        name: SHARE.into(),
        comment: "Sauvegardes Proxmox".into(),
        smb: false,
        nfs: true,
        nfs_clients: if open { clients.join(" ") } else { CLOSED_CLIENT.into() },
        read_only: false,
        guest: false,
        users: vec![],
        recycle: false,
        fsid: 0,
        // Fermé : plus d'accès root, même pour le client factice.
        nfs_root: open,
    }
}

/// Exports NFS par serveur : chaque serveur n'accède (en root) qu'à son propre sous-dossier,
/// pas aux sauvegardes des autres serveurs.
const SUB_EXPORTS: &str = "/etc/exports.d/privanas-proxmox.exports";

/// Serveur à isoler dans son sous-dossier : stockage vérifié, sous-dossier sûr et adresses connues.
fn is_isolated(c: &PveConfig) -> bool {
    c.isolated
        && !c.subdir.is_empty()
        && c.subdir.chars().all(|ch| ch.is_ascii_alphanumeric() || "-_".contains(ch))
        && c.node_ips.iter().any(|ip| ip.parse::<std::net::IpAddr>().is_ok())
}

fn sub_exports(list: &[PveConfig]) -> String {
    let mut out = String::from("# Généré par PrivaNAS (sauvegardes Proxmox, un export par serveur).\n");
    for c in list.iter().filter(|c| c.job.is_some() && is_isolated(c)) {
        let ips: Vec<&String> = c.node_ips.iter().filter(|ip| ip.parse::<std::net::IpAddr>().is_ok()).collect();
        // fsid stable et distinct par serveur (obligatoire pour exporter un dossier mergerfs).
        let h = Sha256::digest(c.subdir.as_bytes());
        let fsid = 0x5000_0000u32 | (u32::from_be_bytes([0, h[0], h[1], h[2]]));
        let clients: Vec<String> = ips.iter().map(|ip| format!("{ip}(rw,sync,no_subtree_check,fsid={fsid},no_root_squash)")).collect();
        out.push_str(&format!("\"{}\" {}\n", export_path(c), clients.join(" ")));
    }
    out
}

/// Ouvre le partage NFS aux nœuds de tous les serveurs configurés, ou le ferme s'il n'y en a plus
/// (un serveur déconnecté ne doit pas garder un accès root aux sauvegardes).
async fn refresh_share(list: &[PveConfig]) -> Result<(), AppError> {
    for c in list.iter().filter(|c| c.job.is_some() && is_isolated(c)) {
        if storage::pool_mounted() {
            exec::mkdir(&export_path(c))?;
        }
    }
    exec::write_file(SUB_EXPORTS, &sub_exports(list))?;
    let _ = exec::run("exportfs", &["-ra"]).await;
    let existing = shares::load()?.into_iter().find(|s| s.name == SHARE);
    let ips = share_clients(list, existing.as_ref().map(|s| s.nfs_clients.as_str()));
    if ips.is_empty() {
        // Rien à fermer si le partage n'existe pas ou est déjà fermé.
        match existing {
            Some(sh) if sh.nfs && (sh.nfs_root || sh.nfs_clients.trim() != CLOSED_CLIENT) => {
                shares::upsert(backup_share(&[])).await?;
            }
            _ => {}
        }
        return Ok(());
    }
    shares::upsert(backup_share(&ips)).await?;
    let _ = exec::run("systemctl", &["enable", "--now", "nfs-server"]).await;
    Ok(())
}

fn summary(c: &PveConfig) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "url": c.url,
        "token_id": c.token_id,
        "insecure": c.insecure,
        "nas_address": c.nas_address,
        "job": c.job,
        "storage_id": STORAGE_ID,
        "export": export_path(c),
    })
}

/* ---------- Handlers ---------- */

async fn status() -> ApiResult<Value> {
    let list = load_all()?;
    Ok(Json(json!({ "servers": list.iter().map(summary).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
struct ConnectReq {
    #[serde(default)]
    name: String,
    url: String,
    token_id: String,
    token_secret: String,
    #[serde(default)]
    insecure: bool,
    #[serde(default)]
    nas_address: String,
}

async fn connect(State(s): State<AppState>, Json(r): Json<ConnectReq>) -> ApiResult<Value> {
    let url = r.url.trim().trim_end_matches('/').to_string();
    validate_url(&url)?;
    validate_token(r.token_id.trim(), r.token_secret.trim())?;
    let name: String = {
        let n = r.name.trim();
        let n = if n.is_empty() { host_of(&url) } else { n.to_string() };
        n.chars().filter(|c| !c.is_control()).take(40).collect()
    };
    let mut nas = r.nas_address.trim().to_string();
    if nas.is_empty() {
        nas = if exec::dry_run() { "192.168.1.50".into() } else { detect_local_ip(&url).await.unwrap_or_default() };
    }
    if nas.parse::<std::net::IpAddr>().is_err() {
        return Err(bad("Adresse IP du NAS invalide ou introuvable : indique-la à la main"));
    }
    let _g = s.cfg_lock.lock().await;
    let mut list = load_all()?;
    if list.iter().any(|c| c.url == url) {
        return Err(bad("Ce serveur Proxmox est déjà connecté"));
    }
    let taken: Vec<String> = list.iter().map(|c| c.id.clone()).collect();
    let id = make_id(&name, &taken);
    let mut c = PveConfig {
        id: id.clone(),
        name,
        url,
        token_id: r.token_id.trim().into(),
        token_secret: r.token_secret.trim().into(),
        insecure: r.insecure,
        nas_address: nas,
        subdir: id.clone(),
        node_ips: vec![],
        job: None,
        isolated: false,
    };
    let version = call(&c, Method::GET, "/version", &[]).await?;
    let nodes = call(&c, Method::GET, "/nodes", &[]).await?;
    c.node_ips = node_ips(&c).await.unwrap_or_default();
    list.push(c);
    save_all(&list)?;
    Ok(Json(json!({ "id": id, "version": version["version"], "nodes": nodes })))
}

async fn disconnect(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let mut list = load_all()?;
    let before = list.len();
    list.retain(|c| c.id != id);
    if list.len() == before {
        return Err(bad("Serveur Proxmox introuvable"));
    }
    save_all(&list)?;
    // Les autres serveurs gardent leur accès NFS ; celui-ci le perd.
    refresh_share(&list).await?;
    // Son stockage et son job restent dans Proxmox, ses sauvegardes restent sur le NAS.
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct SetupReq {
    schedule: String,
    keep_last: u32,
    /// Machines à sauvegarder ; absent ou vide = toutes.
    #[serde(default)]
    vmids: Vec<u32>,
}

async fn setup(State(s): State<AppState>, Path(id): Path<String>, Json(r): Json<SetupReq>) -> ApiResult<Value> {
    let schedule = r.schedule.trim().to_string();
    let sched_ok = !schedule.is_empty()
        && schedule.len() <= 64
        && schedule.chars().all(|c| c.is_ascii_alphanumeric() || " :*,./-".contains(c));
    if !sched_ok {
        return Err(bad("Planification invalide, ex. 02:00 ou sun 03:00"));
    }
    if !(1..=365).contains(&r.keep_last) {
        return Err(bad("Nombre de sauvegardes à garder : entre 1 et 365"));
    }
    let _g = s.cfg_lock.lock().await;
    let mut list = load_all()?;
    let idx = list.iter().position(|c| c.id == id).ok_or_else(|| bad("Serveur Proxmox introuvable"))?;
    let mut c = list[idx].clone();

    // Sélection : chaque machine doit exister dans le datacenter.
    let mut vmids = r.vmids.clone();
    vmids.sort_unstable();
    vmids.dedup();
    if vmids.len() > 2000 {
        return Err(bad("Trop de machines sélectionnées"));
    }
    if !vmids.is_empty() {
        let known: Vec<u64> = list_guests(&c).await?.iter().filter_map(|g| g["vmid"].as_u64()).collect();
        if let Some(v) = vmids.iter().find(|v| !known.contains(&(**v as u64))) {
            return Err(bad(format!("La machine {v} n'existe pas dans Proxmox")));
        }
    }

    // 1. Partage NFS ouvert aux nœuds de ce serveur (et des autres déjà configurés).
    c.node_ips = node_ips(&c).await?;
    if c.node_ips.is_empty() {
        return Err(bad("Impossible de déterminer les adresses des nœuds Proxmox"));
    }
    c.job = Some(JobCfg { schedule: schedule.clone(), keep_last: r.keep_last, vmids: vmids.clone() });
    // Isolé seulement si le stockage Proxmox pointe déjà sur le sous-dossier de ce serveur (ou s'il
    // va être créé ainsi) : un stockage existant à la racine garde l'accès racine, sinon ses
    // sauvegardes s'arrêteraient.
    let storages = call(&c, Method::GET, "/storage", &[]).await?;
    let existing = storages.as_array().into_iter().flatten().find(|st| st["storage"] == STORAGE_ID).cloned();
    let exists = existing.is_some();
    c.isolated = match &existing {
        None => !c.subdir.is_empty(),
        Some(st) => !c.subdir.is_empty() && st["export"].as_str().map(|e| e.trim_end_matches('/')) == Some(export_path(&c).as_str()),
    };
    list[idx] = c.clone();
    // Sous-dossier propre à ce serveur.
    exec::mkdir(&export_path(&c))?;
    refresh_share(&list).await?;

    // 2. Stockage dans le datacenter.
    let prune = format!("keep-last={}", r.keep_last);
    if exists {
        call(&c, Method::PUT, &format!("/storage/{STORAGE_ID}"), &[("content", "backup".into()), ("prune-backups", prune.clone())]).await?;
    } else {
        call(&c, Method::POST, "/storage", &[
            ("storage", STORAGE_ID.into()),
            ("type", "nfs".into()),
            ("server", c.nas_address.clone()),
            ("export", export_path(&c)),
            ("content", "backup".into()),
            ("prune-backups", prune.clone()),
        ])
        .await?;
    }

    // 3. Job de sauvegarde planifié.
    let mut job_params = vec![
        ("schedule", schedule.clone()),
        ("storage", STORAGE_ID.to_string()),
        ("mode", "snapshot".to_string()),
        ("compress", "zstd".to_string()),
        ("enabled", "1".to_string()),
        ("comment", JOB_COMMENT.to_string()),
    ];
    if vmids.is_empty() {
        job_params.push(("all", "1".to_string()));
    } else {
        job_params.push(("vmid", vmids.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",")));
    }
    let jobs = call(&c, Method::GET, "/cluster/backup", &[]).await?;
    let existing = jobs
        .as_array()
        .into_iter()
        .flatten()
        .find(|j| j["comment"] == JOB_COMMENT)
        .and_then(|j| j["id"].as_str().map(String::from));
    match existing {
        Some(jid) => {
            // En passant de « tout » à une sélection (ou l'inverse), on retire l'ancien réglage.
            let mut params = job_params.clone();
            params.push(("delete", if vmids.is_empty() { "vmid" } else { "all" }.to_string()));
            call(&c, Method::PUT, &format!("/cluster/backup/{jid}"), &params).await?;
        }
        None => {
            call(&c, Method::POST, "/cluster/backup", &job_params).await?;
        }
    }

    save_all(&list)?;
    Ok(Json(json!({ "ok": true, "nodes": c.node_ips })))
}

/// Liste des VM/CT avec : sélection actuelle, taille de la dernière sauvegarde, espace libre du NAS.
async fn guests(Path(id): Path<String>) -> ApiResult<Value> {
    let c = find(&id)?;
    let mut list = list_guests(&c).await?;
    let selected = c.job.as_ref().map(|j| j.vmids.clone()).unwrap_or_default();
    let mut last: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
    if c.job.is_some() {
        if let Some(node) = online_nodes(&c).await.ok().and_then(|n| n.into_iter().next()) {
            if let Ok(content) = call(&c, Method::GET, &format!("/nodes/{node}/storage/{STORAGE_ID}/content?content=backup"), &[]).await {
                let mut items: Vec<&Value> = content.as_array().into_iter().flatten().collect();
                items.sort_by_key(|x| x["ctime"].as_u64());
                for b in items {
                    if let (Some(v), Some(sz)) = (b["vmid"].as_u64(), b["size"].as_u64()) {
                        last.insert(v, sz);
                    }
                }
            }
        }
    }
    for g in list.iter_mut() {
        let v = g["vmid"].as_u64().unwrap_or(0);
        g["selected"] = json!(selected.is_empty() || selected.contains(&(v as u32)));
        g["last_backup"] = json!(last.get(&v));
    }
    let free = storage::pool_free().await;
    Ok(Json(json!({ "all": selected.is_empty(), "guests": list, "pool_free": free })))
}

async fn backup_now(Path(id): Path<String>) -> ApiResult<Value> {
    let c = find(&id)?;
    let job = c.job.clone().ok_or_else(|| bad("Configure d'abord la sauvegarde de ce serveur"))?;
    // Machines sélectionnées, regroupées par nœud (chaque nœud sauvegarde les siennes).
    let guests = if job.vmids.is_empty() { vec![] } else { list_guests(&c).await? };
    let mut tasks = Vec::new();
    for n in online_nodes(&c).await? {
        let mut params: Vec<(&str, String)> = vec![
            ("storage", STORAGE_ID.into()),
            ("mode", "snapshot".into()),
            ("compress", "zstd".into()),
        ];
        if job.vmids.is_empty() {
            params.push(("all", "1".into()));
        } else {
            let on_node: Vec<String> = guests
                .iter()
                .filter(|g| g["node"] == n.as_str())
                .filter_map(|g| g["vmid"].as_u64())
                .filter(|v| job.vmids.contains(&(*v as u32)))
                .map(|v| v.to_string())
                .collect();
            if on_node.is_empty() {
                continue;
            }
            params.push(("vmid", on_node.join(",")));
        }
        let upid = call(&c, Method::POST, &format!("/nodes/{n}/vzdump"), &params).await?;
        tasks.push(json!({ "node": n, "upid": upid }));
    }
    Ok(Json(json!({ "tasks": tasks })))
}

async fn backups(Path(id): Path<String>) -> ApiResult<Value> {
    let c = find(&id)?;
    if c.job.is_none() {
        return Ok(Json(json!([])));
    }
    // Stockage partagé : un seul nœud suffit pour lister.
    let node = online_nodes(&c).await?.into_iter().next().ok_or_else(|| AppError::from(anyhow!("Aucun nœud Proxmox en ligne")))?;
    let mut list = call(&c, Method::GET, &format!("/nodes/{node}/storage/{STORAGE_ID}/content?content=backup"), &[]).await?;
    if let Some(a) = list.as_array_mut() {
        a.sort_by(|x, y| y["ctime"].as_u64().cmp(&x["ctime"].as_u64()));
    }
    Ok(Json(list))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation() {
        assert!(validate_url("https://192.168.1.5:8006").is_ok());
        assert!(validate_url("http://192.168.1.5:8006").is_err());
        assert!(validate_url("https://a b").is_err());
        assert!(validate_token("root@pam!privanas", "0b6c2f3e-1111-2222-3333-444455556666").is_ok());
        assert!(validate_token("root@pam", "x").is_err());
        assert_eq!(host_port("https://pve.local"), "pve.local:8006");
        assert_eq!(host_port("https://10.0.0.1:8007/"), "10.0.0.1:8007");
    }

    #[test]
    fn ids_and_paths() {
        assert_eq!(make_id("Lune maison", &[]), "lune-maison");
        assert_eq!(make_id("pve", &["pve".into()]), "pve-2");
        assert_eq!(make_id("192.168.1.5", &[]), "pve-192-168-1-5");
        let mut c = PveConfig {
            id: "lune".into(), name: "lune".into(), url: "https://192.168.1.5:8006".into(), token_id: "a@pam!b".into(),
            token_secret: "x".into(), insecure: true, nas_address: "192.168.1.42".into(), subdir: "lune".into(),
            node_ips: vec![], job: None, isolated: false,
        };
        assert_eq!(export_path(&c), "/srv/pool/proxmox-backup/lune");
        c.subdir.clear();
        assert_eq!(export_path(&c), "/srv/pool/proxmox-backup");
    }

    fn server(id: &str, ips: &[&str], job: bool) -> PveConfig {
        PveConfig {
            id: id.into(), name: id.into(), url: format!("https://{id}:8006"), token_id: "a@pam!b".into(),
            token_secret: "x".into(), insecure: false, nas_address: "192.168.1.42".into(), subdir: id.into(),
            node_ips: ips.iter().map(|s| s.to_string()).collect(),
            job: job.then(|| JobCfg { schedule: "02:00".into(), keep_last: 7, vmids: vec![] }),
            // Les tests du partage racine portent sur des serveurs non isolés.
            isolated: false,
        }
    }

    #[test]
    fn make_id_cases() {
        let taken = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(make_id("", &[]), "pve");
        assert_eq!(make_id("!!!", &[]), "pve");
        assert_eq!(make_id("Été  Maison", &[]), "t-maison");
        assert_eq!(make_id("--Lune--", &[]), "lune");
        assert_eq!(make_id("pve", &taken(&["pve", "pve-2"])), "pve-3");
        // Troncature à 24 caractères sans tiret final.
        let id = make_id("abcdefghijklmnopqrstuvw-xyz", &[]);
        assert_eq!(id, "abcdefghijklmnopqrstuvw");
        assert!(id.len() <= 24 && !id.ends_with('-'));
        // Jamais un dossier de Proxmox (le serveur repris utilise la racine du partage).
        assert_eq!(make_id("dump", &[]), "dump-2");
        assert_eq!(make_id("Images", &[]), "images-2");
        // Toujours sûr comme nom de dossier et d'URL.
        for n in ["../../etc", "a/b", "x y z", "😀", "123"] {
            let id = make_id(n, &[]);
            assert!(exec::is_simple_name(&id, 40) && id.starts_with(|c: char| c.is_ascii_alphabetic()), "{n} → {id}");
        }
    }

    #[test]
    fn host_of_cases() {
        assert_eq!(host_of("https://192.168.1.5:8006"), "192.168.1.5");
        assert_eq!(host_of("https://pve.local/"), "pve.local");
        assert_eq!(host_of("https://[fd00::5]:8006"), "fd00::5");
        assert_eq!(host_of("https://"), "proxmox");
        assert_eq!(host_port("https://[fd00::5]"), "[fd00::5]:8006");
        assert_eq!(host_port("https://[fd00::5]:8007"), "[fd00::5]:8007");
    }

    #[test]
    fn legacy_migration() {
        let raw = json!({
            "url": "https://192.168.1.5:8006", "token_id": "root@pam!privanas", "token_secret": "s",
            "insecure": true, "nas_address": "192.168.1.42",
            "job": { "schedule": "02:00", "keep_last": 7 }
        });
        // Adresses reprises du partage (les plages et « * » écartées), dossier racine.
        let (c, complete) = migrate_legacy(raw.clone(), Some(Some("192.168.1.5 192.168.1.0/24 * 192.168.1.24"))).unwrap();
        assert!(complete);
        assert_eq!(c.id, "pve1");
        assert_eq!(c.name, "192.168.1.5");
        assert!(c.subdir.is_empty());
        assert_eq!(export_path(&c), "/srv/pool/proxmox-backup");
        assert_eq!(c.node_ips, vec!["192.168.1.5".to_string(), "192.168.1.24".to_string()]);
        assert!(c.job.as_ref().is_some_and(|j| j.vmids.is_empty() && j.keep_last == 7));
        // Pas de partage : migration complète, sans adresses.
        let (c, complete) = migrate_legacy(raw.clone(), Some(None)).unwrap();
        assert!(complete && c.node_ips.is_empty());
        // Partages illisibles : migration non enregistrée.
        let (_, complete) = migrate_legacy(raw.clone(), None).unwrap();
        assert!(!complete);
        // Adresses déjà connues : gardées telles quelles.
        let mut with_ips = raw;
        with_ips["node_ips"] = json!(["10.0.0.9"]);
        let (c, _) = migrate_legacy(with_ips, Some(Some("192.168.1.5"))).unwrap();
        assert_eq!(c.node_ips, vec!["10.0.0.9".to_string()]);
        // Le nouveau format se relit sans perte.
        let s = serde_json::to_value(Servers { servers: vec![c] }).unwrap();
        assert_eq!(serde_json::from_value::<Servers>(s).unwrap().servers[0].id, "pve1");
    }

    #[test]
    fn share_clients_never_drop_configured() {
        let a = server("a", &["192.168.1.5", "192.168.1.6"], true);
        let b = server("b", &["10.0.0.2", "192.168.1.5"], true);
        let idle = server("idle", &["172.16.0.1"], false);
        // Union triée et dédupliquée des serveurs configurés ; un serveur sans job n'a pas d'accès.
        assert_eq!(share_clients(&[a.clone(), b.clone(), idle.clone()], None), vec!["10.0.0.2", "192.168.1.5", "192.168.1.6"]);
        // Configurer ou retirer un serveur ne retire jamais l'accès des autres.
        let without_b = share_clients(&[a.clone(), idle.clone()], Some("10.0.0.2 192.168.1.5 192.168.1.6"));
        assert_eq!(without_b, vec!["192.168.1.5", "192.168.1.6"]);
        // Serveur configuré dont les adresses sont inconnues (repris de l'ancienne version) :
        // les clients actuels du partage sont gardés (sauf plages, « * » et client factice).
        let legacy = server("pve1", &[], true);
        let got = share_clients(&[legacy.clone(), b.clone()], Some("192.168.1.77 192.168.0.0/16 * 127.0.0.1"));
        assert_eq!(got, vec!["10.0.0.2", "192.168.1.5", "192.168.1.77"]);
        // Plus aucun serveur configuré : vide (le partage est fermé).
        assert!(share_clients(&[idle], Some("192.168.1.5")).is_empty());
        assert!(share_clients(&[], None).is_empty());
        // Une adresse invalide mémorisée n'est jamais exportée.
        let weird = server("w", &["*", "192.168.1.0/24", "fd00::5"], true);
        assert_eq!(share_clients(&[weird], None), vec!["fd00::5"]);
    }

    #[test]
    fn per_server_exports() {
        let iso = |id: &str, ip: &str| PveConfig { isolated: true, ..server(id, &[ip], true) };
        let lune = iso("lune", "192.168.1.5");
        // jupiter : sous-dossier mémorisé mais stockage Proxmox à la racine (non isolé).
        let jupiter = server("jupiter", &["192.168.1.24"], true);
        let idle = PveConfig { isolated: true, ..server("idle", &["10.0.0.1"], false) };
        let list = [lune.clone(), jupiter.clone(), idle];
        // lune n'a que son sous-dossier ; jupiter (racine) n'apparaît pas ici ; idle n'a rien.
        let e = sub_exports(&list);
        assert!(e.contains("\"/srv/pool/proxmox-backup/lune\" 192.168.1.5(rw,sync,no_subtree_check,fsid="), "{e}");
        assert!(!e.contains("192.168.1.24") && !e.contains("10.0.0.1"));
        // Le partage racine n'est ouvert qu'aux serveurs non isolés : jupiter garde ses sauvegardes.
        assert_eq!(share_clients(&list, None), vec!["192.168.1.24"]);
        // Isolé sans adresse connue : pas isolé (accès racine conservé).
        assert!(!is_isolated(&PveConfig { isolated: true, ..server("x", &[], true) }));
        // fsid distinct par serveur.
        let other = iso("other", "192.168.1.6");
        let e2 = sub_exports(&[lune, other]);
        let fsids: Vec<&str> = e2.lines().skip(1).map(|l| l.split("fsid=").nth(1).unwrap().split(',').next().unwrap()).collect();
        assert_eq!(fsids.len(), 2);
        assert_ne!(fsids[0], fsids[1]);
    }

    #[test]
    fn closed_share_has_no_root_access() {
        let open = backup_share(&["192.168.1.5".into(), "192.168.1.6".into()]);
        assert!(open.nfs && open.nfs_root && !open.smb);
        assert_eq!(open.nfs_clients, "192.168.1.5 192.168.1.6");
        let closed = backup_share(&[]);
        assert!(closed.nfs && !closed.nfs_root && !closed.smb);
        assert_eq!(closed.nfs_clients, CLOSED_CLIENT);
    }
}
