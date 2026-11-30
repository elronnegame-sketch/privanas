//! Conteneurs LXC : création depuis les images officielles (template « download »),
//! démarrage/arrêt, démarrage automatique, limite mémoire et dossiers partagés montés dedans.
//!
//! Chaque conteneur vit dans /var/lib/lxc/<nom>. PrivaNAS ne gère que le bloc
//! « # BEGIN privanas … # END privanas » de son fichier config.

use anyhow::Result;
use axum::{
    extract::{Path, State},
    routing::{get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{bad, ApiResult, AppError};
use crate::{ctnet, exec, images, shares, storage, AppState};

const LXC_DIR: &str = "/var/lib/lxc";
const META: &str = "/etc/privanas/containers.json";
const MOCK_STATE: &str = "/etc/privanas/mock-containers-state.json";

#[derive(Serialize, Deserialize, Clone)]
pub struct Meta {
    pub name: String,
    pub image: String,
    #[serde(default)]
    pub autostart: bool,
    /// Limite mémoire en Mio, 0 = sans limite.
    #[serde(default)]
    pub memory_mb: u64,
    /// Partages montés dans /mnt/<partage>.
    #[serde(default)]
    pub mounts: Vec<String>,
    /// Réseau : interne (NAT) ou local (macvlan), IP, DNS, VPN, ports.
    #[serde(default)]
    pub net: ctnet::NetCfg,
}

fn load() -> Result<Vec<Meta>> {
    Ok(exec::read_json(META)?.unwrap_or_default())
}

fn save(list: &[Meta]) -> Result<()> {
    exec::write_json(META, &list)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/containers", get(list).post(create))
        .route("/api/containers/interfaces", get(interfaces))
        .route("/api/containers/{name}", put(update))
        .route("/api/containers/{name}/{action}", post(control))
}

async fn interfaces() -> ApiResult<Value> {
    Ok(Json(json!(ctnet::host_interfaces())))
}

/// Réapplique les redirections de ports de tous les conteneurs (démarrage du NAS, changements).
pub async fn apply_all_forwards() -> Result<()> {
    let metas = load()?;
    ctnet::apply_forwards(metas.iter().map(|m| &m.net)).await
}

/// État (RUNNING/STOPPED…) et adresses IPv4 d'un conteneur.
async fn info(name: &str) -> (String, Vec<String>) {
    if exec::dry_run() {
        let states: std::collections::HashMap<String, String> =
            exec::read_json(MOCK_STATE).ok().flatten().unwrap_or_default();
        let st = states.get(name).cloned().unwrap_or_else(|| "STOPPED".into());
        let ip = if st == "RUNNING" { vec![format!("10.0.3.{}", 10 + name.len())] } else { vec![] };
        return (st, ip);
    }
    let out = match exec::run("lxc-info", &["-n", name, "-s", "-i"]).await {
        Ok(o) => o.stdout,
        Err(_) => return ("UNKNOWN".into(), vec![]),
    };
    let mut state = "UNKNOWN".to_string();
    let mut ips = Vec::new();
    for line in out.lines() {
        if let Some((k, v)) = line.split_once(':') {
            match k.trim() {
                "State" => state = v.trim().to_string(),
                "IP" if !v.contains(':') || v.trim().contains('.') => ips.push(v.trim().to_string()),
                _ => {}
            }
        }
    }
    (state, ips)
}

async fn list() -> ApiResult<Value> {
    let metas = load()?;
    let names: Vec<String> = if exec::dry_run() {
        metas.iter().map(|m| m.name.clone()).collect()
    } else {
        let o = exec::run("lxc-ls", &["-1"]).await?;
        o.stdout.split_whitespace().map(String::from).collect()
    };
    let mut out = Vec::new();
    for n in names {
        let (state, ips) = info(&n).await;
        let meta = metas.iter().find(|m| m.name == n);
        let label = meta.map(|m| images::label(&m.image)).unwrap_or_else(|| "Créé hors PrivaNAS".into());
        out.push(json!({
            "name": n,
            "state": state,
            "ipv4": ips,
            "image": label,
            "managed": meta.is_some(),
            "autostart": meta.map(|m| m.autostart).unwrap_or(false),
            "memory_mb": meta.map(|m| m.memory_mb).unwrap_or(0),
            "mounts": meta.map(|m| m.mounts.clone()).unwrap_or_default(),
            "net": meta.map(|m| m.net.clone()),
        }));
    }
    Ok(Json(json!(out)))
}

/// Le conteneur existe-t-il (nom valide et dossier présent, ou connu de PrivaNAS) ?
pub fn exists(name: &str) -> bool {
    valid_name(name)
        && (exec::path(&format!("{LXC_DIR}/{name}/config")).exists()
            || load().map(|m| m.iter().any(|x| x.name == name)).unwrap_or(false))
}

fn valid_name(n: &str) -> bool {
    // « images » et « interfaces » sont des routes de l'API : un conteneur de ce nom serait ingérable.
    exec::is_simple_name(n, 32) && n.starts_with(|c: char| c.is_ascii_alphabetic()) && !["images", "interfaces"].contains(&n)
}

fn validate(m: &Meta, all: &[Meta]) -> Result<(), AppError> {
    let others: Vec<&ctnet::NetCfg> = all.iter().filter(|o| o.name != m.name).map(|o| &o.net).collect();
    ctnet::validate(&m.net, &others)?;
    if !valid_name(&m.name) {
        return Err(bad("Nom invalide : commence par une lettre, puis lettres, chiffres, _ et - (32 max)"));
    }
    if m.memory_mb != 0 && !(128..=262_144).contains(&m.memory_mb) {
        return Err(bad("Limite mémoire invalide (0 = illimitée, sinon entre 128 et 262144 Mio)"));
    }
    let known = shares::load()?;
    if let Some(s) = m.mounts.iter().find(|s| !known.iter().any(|k| &k.name == *s)) {
        return Err(bad(format!("Partage inconnu : {s}")));
    }
    Ok(())
}

/// Lignes de configuration LXC gérées par PrivaNAS.
pub fn config_block(m: &Meta) -> String {
    let mut c = String::new();
    c.push_str(&format!("lxc.start.auto = {}\n", if m.autostart { 1 } else { 0 }));
    if m.memory_mb > 0 {
        c.push_str(&format!("lxc.cgroup2.memory.max = {}M\n", m.memory_mb));
    }
    for s in &m.mounts {
        c.push_str(&format!("lxc.mount.entry = {}/{s} mnt/{s} none bind,create=dir 0 0\n", storage::POOL));
    }
    c.push_str(&ctnet::lxc_lines(&m.name, &m.net));
    c
}

/// Réécrit le bloc PrivaNAS de la config LXC (le réseau d'origine est remplacé par le nôtre)
/// et la configuration IP à l'intérieur du conteneur.
fn write_config(m: &Meta) -> Result<()> {
    let p = format!("{LXC_DIR}/{}/config", m.name);
    let cur = exec::read_file(&p)?.unwrap_or_default();
    let base = ctnet::strip_net_lines(&exec::replace_block(&cur, ""));
    exec::write_file(&p, &exec::replace_block(&base, &config_block(m)))?;
    ctnet::write_guest_config(&format!("{LXC_DIR}/{}/rootfs", m.name), &m.net)
}

async fn set_mock_state(name: &str, state: Option<&str>) -> Result<()> {
    let mut states: std::collections::HashMap<String, String> = exec::read_json(MOCK_STATE)?.unwrap_or_default();
    match state {
        Some(s) => states.insert(name.to_string(), s.to_string()),
        None => states.remove(name),
    };
    exec::write_json(MOCK_STATE, &states)
}

async fn start(name: &str) -> Result<()> {
    if exec::dry_run() {
        return set_mock_state(name, Some("RUNNING")).await;
    }
    exec::check("lxc-start", &["-n", name]).await.map(|_| ())
}

async fn stop(name: &str) -> Result<()> {
    if exec::dry_run() {
        return set_mock_state(name, Some("STOPPED")).await;
    }
    exec::check("lxc-stop", &["-n", name]).await.map(|_| ())
}

#[derive(Deserialize)]
struct CreateReq {
    name: String,
    image: String,
    #[serde(default)]
    autostart: bool,
    #[serde(default)]
    memory_mb: u64,
    #[serde(default)]
    mounts: Vec<String>,
    #[serde(default)]
    net: ctnet::NetCfg,
    #[serde(default = "yes")]
    start: bool,
}

fn yes() -> bool {
    true
}

/// Source d'une image, validée.
enum Source {
    /// Template LXC « download » : distribution, version.
    Catalog(String, String),
    /// Archive rootfs locale (chemin système).
    Template(String),
}

async fn resolve_image(id: &str) -> Result<Source, AppError> {
    if let Some(rest) = id.strip_prefix("lxc:") {
        let (d, r) = rest.split_once(':').ok_or_else(|| bad("Image invalide"))?;
        if !images::valid_token(d) || !images::valid_token(r) {
            return Err(bad("Image invalide"));
        }
        // Vérifie qu'elle existe au catalogue quand il est joignable.
        if let Ok(cat) = images::catalog().await {
            if !cat.iter().any(|e| e.id == id) {
                return Err(bad("Cette image n'existe pas dans le catalogue"));
            }
        }
        return Ok(Source::Catalog(d.into(), r.into()));
    }
    if let Some(f) = id.strip_prefix("tpl:") {
        if !images::valid_template_name(f) || !exec::path(&images::template_path(f)).exists() {
            return Err(bad("Modèle introuvable"));
        }
        return Ok(Source::Template(images::template_path(f)));
    }
    Err(bad("Image inconnue"))
}

/// Configuration complète d'un conteneur créé depuis une archive (équivalent de ce que fait lxc-create).
fn base_config(name: &str) -> String {
    use rand::RngCore;
    let mut b = [0u8; 3];
    rand::rngs::OsRng.fill_bytes(&mut b);
    format!(
        "# Conteneur créé par PrivaNAS depuis un modèle local\n\
         lxc.include = /usr/share/lxc/config/common.conf\n\
         lxc.arch = linux64\n\
         lxc.rootfs.path = dir:{LXC_DIR}/{name}/rootfs\n\
         lxc.uts.name = {name}\n\
         lxc.net.0.type = veth\n\
         lxc.net.0.link = lxcbr0\n\
         lxc.net.0.flags = up\n\
         lxc.net.0.hwaddr = 00:16:3e:{:02x}:{:02x}:{:02x}\n\
         lxc.apparmor.profile = generated\n\
         lxc.apparmor.allow_nesting = 1\n",
        b[0], b[1], b[2]
    )
}

async fn create(State(s): State<AppState>, Json(r): Json<CreateReq>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let source = resolve_image(&r.image).await?;
    let label = images::label(&r.image);
    let meta = Meta { name: r.name, image: r.image, autostart: r.autostart, memory_mb: r.memory_mb, mounts: r.mounts, net: r.net };
    let mut metas = load()?;
    validate(&meta, &metas)?;
    let exists_on_disk = !exec::dry_run() && exec::path(&format!("{LXC_DIR}/{}", meta.name)).exists();
    if exists_on_disk || metas.iter().any(|m| m.name == meta.name) {
        return Err(bad("Un conteneur porte déjà ce nom"));
    }
    if s.jobs.running(&format!("Conteneur {} :", meta.name)) {
        return Err(bad("Ce conteneur est déjà en cours de création"));
    }
    metas.push(meta.clone());
    save(&metas)?;

    let name = meta.name.clone();
    let start_after = r.start;
    let from_template = matches!(source, Source::Template(_));
    let after: crate::jobs::After = Box::pin(async move {
        if from_template {
            // Nom d'hôte dans le système du conteneur.
            // Écrit sans suivre de lien : l'archive du modèle peut contenir un lien etc/hostname → /etc/…
            let root = exec::path(&format!("{LXC_DIR}/{}/rootfs", meta.name));
            let _ = crate::safefs::write_beneath(&root, "etc/hostname", format!("{}\n", meta.name).as_bytes(), 0o644);
        }
        write_config(&meta)?;
        apply_all_forwards().await?;
        if start_after {
            start(&meta.name).await?;
            Ok(format!("Conteneur {} configuré et démarré", meta.name))
        } else {
            Ok(format!("Conteneur {} configuré", meta.name))
        }
    });
    let job_name = format!("Conteneur {name} : création ({label})");
    let id = match source {
        Source::Catalog(dist, release) => {
            let args = ["-n", &name, "-t", "download", "--", "-d", &dist, "-r", &release, "-a", "amd64"];
            s.jobs.spawn_then(&job_name, "lxc-create", args.iter().map(|a| a.to_string()).collect(), Some(after))
        }
        Source::Template(path) => {
            // Config écrite avant l'extraction : lxc-destroy peut nettoyer même si l'extraction échoue.
            let dir = format!("{LXC_DIR}/{name}");
            exec::mkdir(&format!("{dir}/rootfs"))?;
            exec::write_file(&format!("{dir}/config"), &base_config(&name))?;
            let rootfs = exec::path(&format!("{dir}/rootfs")).to_string_lossy().into_owned();
            let archive = exec::path(&path).to_string_lossy().into_owned();
            let args = vec!["-xpf".into(), archive, "-C".into(), rootfs, "--numeric-owner".into()];
            s.jobs.spawn_then(&job_name, "tar", args, Some(after))
        }
    };
    Ok(Json(json!({ "job": id })))
}

#[derive(Deserialize)]
struct UpdateReq {
    autostart: bool,
    memory_mb: u64,
    mounts: Vec<String>,
    /// Absent = réseau inchangé.
    #[serde(default)]
    net: Option<ctnet::NetCfg>,
}

async fn update(State(s): State<AppState>, Path(name): Path<String>, Json(r): Json<UpdateReq>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let mut metas = load()?;
    let m = metas
        .iter_mut()
        .find(|m| m.name == name)
        .ok_or_else(|| bad("Conteneur non géré par PrivaNAS"))?;
    m.autostart = r.autostart;
    m.memory_mb = r.memory_mb;
    m.mounts = r.mounts;
    if let Some(n) = r.net {
        m.net = n;
    }
    let m = m.clone();
    validate(&m, &metas)?;
    write_config(&m)?;
    save(&metas)?;
    apply_all_forwards().await?;
    Ok(Json(json!({ "ok": true, "restart_needed": info(&name).await.0 == "RUNNING" })))
}

async fn control(State(s): State<AppState>, Path((name, action)): Path<(String, String)>) -> ApiResult<Value> {
    if !valid_name(&name) {
        return Err(bad("Nom invalide"));
    }
    match action.as_str() {
        "start" => start(&name).await?,
        "stop" => stop(&name).await?,
        "restart" => {
            let _ = stop(&name).await;
            start(&name).await?;
        }
        "destroy" => {
            let _g = s.cfg_lock.lock().await;
            let _ = stop(&name).await;
            if exec::dry_run() {
                set_mock_state(&name, None).await?;
            } else {
                exec::check("lxc-destroy", &["-n", &name]).await?;
            }
            let mut metas = load()?;
            metas.retain(|m| m.name != name);
            save(&metas)?;
            let _ = apply_all_forwards().await;
        }
        _ => return Err(bad("Action inconnue")),
    }
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_block_contents() {
        let m = Meta {
            name: "jellyfin".into(),
            image: "debian-trixie".into(),
            autostart: true,
            memory_mb: 2048,
            mounts: vec!["Films".into()],
            net: ctnet::NetCfg::default(),
        };
        let c = config_block(&m);
        assert!(c.contains("lxc.start.auto = 1"));
        assert!(c.contains("lxc.cgroup2.memory.max = 2048M"));
        assert!(c.contains("lxc.mount.entry = /srv/pool/Films mnt/Films none bind,create=dir 0 0"));
        assert!(valid_name("jellyfin"));
        assert!(!valid_name("1abc"));
        assert!(!valid_name("a/b"));
    }
}
