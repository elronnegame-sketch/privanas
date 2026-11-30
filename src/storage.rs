//! Pool de stockage : disques de données fusionnés par mergerfs + parité SnapRAID.
//!
//! Disposition sur le système :
//!   /srv/disks/dataN    disques de données (montés par UUID)
//!   /srv/disks/parityN  disques de parité
//!   /srv/pool           vue fusionnée mergerfs de tous les disques de données

use std::collections::HashMap;

use anyhow::Result;
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::disks::{list_disks, Partition};
use crate::error::{bad, ApiResult};
use crate::{exec, AppState};

pub const POOL: &str = "/srv/pool";
const CONFIG: &str = "/etc/privanas/storage.json";
const SNAPRAID_CONF: &str = "/etc/snapraid.conf";
/// `noforget` + `inodecalc=path-hash` : sans eux, FUSE oublie les inodes des dossiers et un client NFS
/// qui a monté un sous-dossier du pool (ex. Proxmox sur proxmox-backup/<serveur>) finit en
/// « Stale file handle » ; c'est la configuration que mergerfs recommande pour un export NFS.
const MERGERFS_OPTS: &str = "defaults,nofail,allow_other,cache.files=off,category.create=mfs,\
                             moveonenospc=true,minfreespace=10G,noforget,inodecalc=path-hash,fsname=privanas-pool";
const SYNC_TIMER: &str = "privanas-snapraid-sync.timer";
const SCRUB_TIMER: &str = "privanas-snapraid-scrub.timer";
/// Drop-ins systemd qui empêchent Samba et NFS de démarrer (et donc d'écrire sur le disque système)
/// tant que le pool n'est pas monté.
const POOL_DROPINS: [&str; 2] = [
    "/etc/systemd/system/smbd.service.d/privanas-pool.conf",
    "/etc/systemd/system/nfs-server.service.d/privanas-pool.conf",
];

#[derive(Serialize, Deserialize, Clone)]
pub struct Member {
    pub uuid: String,
    pub mount: String,
    pub fstype: String,
    pub label: Option<String>,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Schedule {
    pub sync_daily: bool,
    pub scrub_weekly: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct StorageConfig {
    pub data: Vec<Member>,
    pub parity: Vec<Member>,
    #[serde(default)]
    pub schedule: Schedule,
}

impl StorageConfig {
    pub fn role_of(&self, uuid: &str) -> Option<&'static str> {
        if self.data.iter().any(|m| m.uuid == uuid) {
            Some("data")
        } else if self.parity.iter().any(|m| m.uuid == uuid) {
            Some("parity")
        } else {
            None
        }
    }

    fn members(&self) -> impl Iterator<Item = &Member> {
        self.data.iter().chain(self.parity.iter())
    }
}

pub fn load() -> Result<StorageConfig> {
    Ok(exec::read_json(CONFIG)?.unwrap_or_default())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/storage", get(get_storage).put(put_storage))
        .route("/api/storage/schedule", post(set_schedule))
        .route("/api/storage/snapraid/{action}", post(snapraid))
}

/// Partitions utilisables dans le pool : ext4/xfs, hors disque système.
async fn candidates() -> Result<Vec<(Partition, String, Option<String>)>> {
    let mut out = Vec::new();
    for d in list_disks().await? {
        if d.system {
            continue;
        }
        for p in d.partitions {
            let fs_ok = matches!(p.fstype.as_deref(), Some("ext4") | Some("xfs"));
            if fs_ok && p.uuid.is_some() {
                out.push((p, d.name.clone(), d.model.clone()));
            }
        }
    }
    Ok(out)
}

/// Taille / utilisé / libre pour chaque point de montage (via df).
async fn usage(paths: &[String]) -> HashMap<String, (u64, u64, u64)> {
    let mut map = HashMap::new();
    if paths.is_empty() {
        return map;
    }
    if exec::dry_run() {
        for p in paths {
            let total: u64 = if p.contains("parity") { 8_001_561_296_896 } else { 4_000_785_104_896 };
            map.insert(p.clone(), (total, total * 37 / 100, total * 63 / 100));
        }
        if paths.iter().any(|p| p == POOL) {
            let pool: u64 = 8_001_570_209_792;
            map.insert(POOL.to_string(), (pool, pool * 37 / 100, pool * 63 / 100));
        }
        return map;
    }
    let mut args = vec!["-B1", "--output=target,size,used,avail"];
    args.extend(paths.iter().map(String::as_str));
    if let Ok(o) = exec::run("df", &args).await {
        for line in o.stdout.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() == 4 {
                let num = |s: &str| s.parse::<u64>().unwrap_or(0);
                map.insert(f[0].to_string(), (num(f[1]), num(f[2]), num(f[3])));
            }
        }
    }
    map
}

/// Vrai si `path` est un point de montage dans un contenu au format /proc/self/mountinfo
/// (5e champ ; les espaces y sont encodés en `\040`).
fn mountinfo_has(mountinfo: &str, path: &str) -> bool {
    let wanted = path.replace(' ', "\\040");
    mountinfo.lines().any(|l| l.split_whitespace().nth(4) == Some(wanted.as_str()))
}

/// Le pool mergerfs est-il monté ? (toujours vrai en simulation)
pub fn pool_mounted() -> bool {
    if exec::dry_run() {
        return true;
    }
    std::fs::read_to_string("/proc/self/mountinfo").map(|s| mountinfo_has(&s, POOL)).unwrap_or(false)
}

/// Contenu des drop-ins systemd liant Samba et NFS au montage du pool.
pub fn pool_dropin() -> String {
    format!("[Unit]\nRequiresMountsFor={POOL}\n")
}

/// Drop-ins à écrire (chemin, contenu) pour une configuration : aucun sans disque de données.
fn pool_dropins(cfg: &StorageConfig) -> Vec<(&'static str, String)> {
    if cfg.data.is_empty() {
        return Vec::new();
    }
    POOL_DROPINS.iter().map(|p| (*p, pool_dropin())).collect()
}

/// Écrit (pool présent) ou retire (pool supprimé) les drop-ins. Le `daemon-reload` est fait par
/// `start_mounts`, appelé juste après dans `apply`.
fn write_pool_dropins(cfg: &StorageConfig) -> Result<()> {
    let wanted = pool_dropins(cfg);
    for p in POOL_DROPINS {
        match wanted.iter().find(|(w, _)| *w == p) {
            // Réécrire un fichier identique ferait croire à systemd qu'il a changé.
            Some((_, content)) if std::fs::read_to_string(exec::path(p)).ok().as_deref() == Some(content.as_str()) => {}
            Some((_, content)) => exec::write_file(p, content)?,
            None => match std::fs::remove_file(exec::path(p)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(anyhow::Error::new(e).context(format!("suppression de {p}"))),
            },
        }
    }
    Ok(())
}

/// Au démarrage : pose (ou retire) les drop-ins selon la configuration enregistrée, pour que les
/// NAS déjà configurés soient protégés sans attendre une modification du stockage.
pub async fn sync_pool_dropins_at_boot() {
    let Ok(cfg) = load() else { return };
    let before: Vec<Option<String>> = POOL_DROPINS.iter().map(|p| std::fs::read_to_string(exec::path(p)).ok()).collect();
    if let Err(e) = write_pool_dropins(&cfg) {
        tracing::warn!("drop-ins du pool : {e:#}");
        return;
    }
    let after: Vec<Option<String>> = POOL_DROPINS.iter().map(|p| std::fs::read_to_string(exec::path(p)).ok()).collect();
    if before != after {
        let _ = exec::run("systemctl", &["daemon-reload"]).await;
    }
}

/// Crée un point de montage s'il manque. /srv/pool peut avoir été rendu immuable (chattr +i) par
/// privanas-pool-guard tant que le pool n'est pas monté : un dossier déjà présent suffit, on ne
/// tente alors aucune écriture (monter par-dessus un dossier immuable reste possible).
fn ensure_mountpoint(p: &str) -> Result<()> {
    if exec::path(p).is_dir() {
        return Ok(());
    }
    exec::mkdir(p)
}

/// Espace libre du pool en octets (None si le pool n'existe pas).
pub async fn pool_free() -> Option<u64> {
    if load().ok()?.data.is_empty() {
        return None;
    }
    usage(&[POOL.to_string()]).await.get(POOL).map(|(_, _, avail)| *avail)
}

async fn get_storage() -> ApiResult<Value> {
    let cfg = load()?;
    let mut mounts: Vec<String> = cfg.members().map(|m| m.mount.clone()).collect();
    if !cfg.data.is_empty() {
        mounts.push(POOL.to_string());
    }
    let use_map = usage(&mounts).await;
    let use_of = |p: &str| {
        use_map.get(p).map(|(t, u, a)| json!({ "total": t, "used": u, "avail": a })).unwrap_or(Value::Null)
    };
    let members = |list: &[Member]| -> Vec<Value> {
        list.iter()
            .map(|m| {
                let mut v = serde_json::to_value(m).unwrap();
                v["usage"] = use_of(&m.mount);
                v
            })
            .collect()
    };
    let cands: Vec<Value> = candidates()
        .await?
        .into_iter()
        .map(|(p, disk, model)| {
            let role = p.uuid.as_deref().and_then(|u| cfg.role_of(u)).unwrap_or("none");
            json!({
                "uuid": p.uuid, "partition": p.name, "disk": disk, "model": model,
                "size": p.size, "fstype": p.fstype, "label": p.label, "role": role,
                "mountpoint": p.mountpoint,
            })
        })
        .collect();
    Ok(Json(json!({
        "pool": { "mount": POOL, "usage": use_of(POOL) },
        "data": members(&cfg.data),
        "parity": members(&cfg.parity),
        "schedule": cfg.schedule,
        "candidates": cands,
        "snapraid_configured": !cfg.parity.is_empty() && !cfg.data.is_empty(),
    })))
}

#[derive(Deserialize)]
struct PutStorage {
    data: Vec<String>,
    parity: Vec<String>,
}

async fn put_storage(State(s): State<AppState>, Json(req): Json<PutStorage>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    if s.jobs.running("SnapRAID") {
        return Err(bad("Une opération SnapRAID est en cours, attends qu'elle se termine"));
    }
    let cands = candidates().await?;
    let find = |uuid: &str| cands.iter().find(|(p, _, _)| p.uuid.as_deref() == Some(uuid)).map(|(p, _, _)| p);

    let mut seen = std::collections::HashSet::new();
    for u in req.data.iter().chain(req.parity.iter()) {
        if !seen.insert(u) {
            return Err(bad("Un disque ne peut avoir qu'un seul rôle"));
        }
    }
    if req.parity.len() > 6 {
        return Err(bad("SnapRAID gère 6 disques de parité au maximum"));
    }
    if !req.parity.is_empty() && req.data.is_empty() {
        return Err(bad("Ajoute au moins un disque de données avant la parité"));
    }

    let build = |list: &[String], prefix: &str| -> Result<Vec<Member>, crate::error::AppError> {
        list.iter()
            .enumerate()
            .map(|(i, u)| {
                let p = find(u).ok_or_else(|| bad(format!("Partition {u} introuvable ou non éligible")))?;
                Ok(Member {
                    uuid: u.clone(),
                    mount: format!("/srv/disks/{prefix}{}", i + 1),
                    fstype: p.fstype.clone().unwrap_or_default(),
                    label: p.label.clone(),
                    size: p.size,
                })
            })
            .collect()
    };
    let data = build(&req.data, "data")?;
    let parity = build(&req.parity, "parity")?;

    // SnapRAID : chaque parité doit être au moins aussi grande que le plus gros disque de données.
    let biggest = data.iter().map(|m| m.size).max().unwrap_or(0);
    if let Some(small) = parity.iter().find(|m| m.size < biggest) {
        return Err(bad(format!(
            "Le disque de parité {} est plus petit que le plus gros disque de données",
            small.label.as_deref().unwrap_or(&small.uuid)
        )));
    }

    let old = load()?;
    // Sans parité, plus de sync/scrub planifiés : la configuration enregistrée doit le refléter
    // (sinon l'interface afficherait des planifications actives alors que les minuteurs sont coupés).
    let schedule = if parity.is_empty() { Schedule::default() } else { old.schedule.clone() };
    let cfg = StorageConfig { data, parity, schedule };
    apply(&old, &cfg).await?;
    exec::write_json(CONFIG, &cfg)?;
    if cfg.parity.is_empty() {
        let _ = apply_schedule(&Schedule::default()).await;
    }
    Ok(Json(json!({ "ok": true })))
}

pub fn fstab_block(cfg: &StorageConfig) -> String {
    let mut body = String::new();
    for m in cfg.members() {
        body.push_str(&format!("UUID={} {} {} defaults,nofail,noatime 0 2\n", m.uuid, m.mount, m.fstype));
    }
    if !cfg.data.is_empty() {
        let branches: Vec<&str> = cfg.data.iter().map(|m| m.mount.as_str()).collect();
        body.push_str(&format!("{} {POOL} fuse.mergerfs {MERGERFS_OPTS} 0 0\n", branches.join(":")));
    }
    body
}

pub fn snapraid_conf(cfg: &StorageConfig) -> String {
    let mut c = String::from("# Généré par PrivaNAS — modifier depuis l'interface web.\n\n");
    for (i, p) in cfg.parity.iter().enumerate() {
        let key = if i == 0 { "parity".to_string() } else { format!("{}-parity", i + 1) };
        c.push_str(&format!("{key} {}/snapraid.parity\n", p.mount));
    }
    c.push_str("\ncontent /var/snapraid/snapraid.content\n");
    for d in &cfg.data {
        c.push_str(&format!("content {}/.snapraid.content\n", d.mount));
    }
    // SnapRAID refuse de démarrer avec moins de (niveaux de parité + 1) fichiers « content » sur des
    // disques différents : avec peu de disques de données (ex. 1 donnée + 2 parités), on complète
    // avec les disques de parité.
    let mut count = 1 + cfg.data.len();
    for p in &cfg.parity {
        if count >= cfg.parity.len() + 1 {
            break;
        }
        c.push_str(&format!("content {}/snapraid.content\n", p.mount));
        count += 1;
    }
    c.push('\n');
    for (i, d) in cfg.data.iter().enumerate() {
        c.push_str(&format!("data d{} {}/\n", i + 1, d.mount));
    }
    c.push_str(
        "\nexclude *.unrecoverable\nexclude /tmp/\nexclude /lost+found/\nexclude .Trash-*/\n\
         exclude .recycle/\nexclude *.!sync\nexclude .DS_Store\nexclude ._*\nexclude Thumbs.db\n\
         \nautosave 500\n",
    );
    c
}

/// Montages à démonter avant d'appliquer `new` : le pool, et chaque disque de `old` dont le couple
/// (UUID, point de montage) n'existe plus. Comparer seulement l'UUID ou seulement le chemin ne suffit
/// pas : si data1 et data2 échangent leurs disques, le disque resterait monté sur l'ancien chemin et
/// systemd, voyant ce chemin déjà monté, n'y monterait jamais le bon disque.
fn mounts_to_release(old: &StorageConfig, new: &StorageConfig) -> Vec<String> {
    let mut out = vec![POOL.to_string()];
    for m in old.members() {
        if !new.members().any(|n| n.uuid == m.uuid && n.mount == m.mount) && !out.contains(&m.mount) {
            out.push(m.mount.clone());
        }
    }
    out
}

/// Chemins à monter, dans l'ordre : les disques puis le pool (qui en dépend).
fn mounts_to_start(cfg: &StorageConfig) -> Vec<&str> {
    let mut paths: Vec<&str> = cfg.members().map(|m| m.mount.as_str()).collect();
    if !cfg.data.is_empty() {
        paths.push(POOL);
    }
    paths
}

/// Monte les chemins via systemd (unités .mount générées depuis fstab) et non par privanasd :
/// sinon mergerfs devient un processus du service et disparaît à chaque redémarrage de PrivaNAS.
async fn start_mounts(paths: &[&str]) -> Result<()> {
    let _ = exec::run("systemctl", &["daemon-reload"]).await;
    for p in paths {
        let unit = exec::check("systemd-escape", &["-p", "--suffix=mount", p]).await?;
        let unit = unit.trim();
        if !unit.is_empty() {
            exec::check("systemctl", &["start", unit]).await?;
        }
    }
    Ok(())
}

/// Un export NFS d'un pool remonté garde une référence à l'ancien montage : on relance le serveur
/// NFS (s'il tourne) une fois le pool remonté, pour que Proxmox puisse remonter le partage.
/// Avec les drop-ins (RequiresMountsFor implique Requires= sur srv-pool.mount), démonter le pool
/// peut aussi arrêter smbd et nfs-server : on les relance s'ils sont activés.
async fn restart_nfs() {
    let active = exec::run("systemctl", &["is-active", "--quiet", "nfs-server"]).await.map(|o| o.ok).unwrap_or(false);
    if active {
        let _ = exec::run("systemctl", &["try-restart", "nfs-server"]).await;
    } else if exec::run("systemctl", &["is-enabled", "--quiet", "nfs-server"]).await.map(|o| o.ok).unwrap_or(false) {
        let _ = exec::run("systemctl", &["start", "nfs-server"]).await;
    }
    if exec::run("systemctl", &["is-enabled", "--quiet", "smbd"]).await.map(|o| o.ok).unwrap_or(false) {
        // Sans effet si smbd tourne déjà.
        let _ = exec::run("systemctl", &["start", "smbd"]).await;
    }
}

/// Applique la nouvelle disposition. En cas d'échec du montage, fstab est remis dans son état
/// d'origine et l'ancienne disposition remontée (au mieux) : fstab reste cohérent avec storage.json,
/// qui n'est écrit par l'appelant qu'après un succès.
async fn apply(old: &StorageConfig, new: &StorageConfig) -> Result<()> {
    // 1. Démonter le pool et les disques retirés ou déplacés.
    for m in mounts_to_release(old, new) {
        let _ = exec::run("umount", &["-l", &m]).await;
    }

    // 2. fstab (l'original est gardé pour le retour arrière).
    let fstab = exec::read_file("/etc/fstab")?.unwrap_or_default();
    exec::write_file("/etc/fstab", &exec::replace_block(&fstab, &fstab_block(new)))?;

    // 3. Drop-ins systemd, points de montage puis montage (start_mounts fait le daemon-reload).
    let mounted = async {
        write_pool_dropins(new)?;
        for m in new.members() {
            ensure_mountpoint(&m.mount)?;
        }
        if !new.data.is_empty() {
            ensure_mountpoint(POOL)?;
        }
        start_mounts(&mounts_to_start(new)).await
    }
    .await;
    if let Err(e) = mounted {
        tracing::error!("montage du pool impossible, retour à l'ancienne disposition : {e:#}");
        let _ = exec::run("umount", &["-l", POOL]).await;
        for m in mounts_to_release(new, old) {
            if m != POOL {
                let _ = exec::run("umount", &["-l", &m]).await;
            }
        }
        if let Err(w) = exec::write_file("/etc/fstab", &fstab) {
            tracing::error!("restauration de /etc/fstab impossible : {w:#}");
        }
        if let Err(w) = write_pool_dropins(old) {
            tracing::error!("restauration des drop-ins systemd du pool : {w:#}");
        }
        if let Err(w) = start_mounts(&mounts_to_start(old)).await {
            tracing::error!("remontage de l'ancienne disposition : {w:#}");
        }
        restart_nfs().await;
        return Err(e.context("montage des disques (ancienne configuration rétablie)"));
    }
    restart_nfs().await;

    // 4. SnapRAID.
    if new.parity.is_empty() {
        exec::write_file(SNAPRAID_CONF, "# SnapRAID non configuré : ajoute un disque de parité dans PrivaNAS.\n")?;
    } else {
        exec::mkdir("/var/snapraid")?;
        exec::write_file(SNAPRAID_CONF, &snapraid_conf(new))?;
    }
    Ok(())
}

async fn apply_schedule(s: &Schedule) -> Result<()> {
    for (timer, on) in [(SYNC_TIMER, s.sync_daily), (SCRUB_TIMER, s.scrub_weekly)] {
        let action = if on { "enable" } else { "disable" };
        exec::check("systemctl", &[action, "--now", timer]).await?;
    }
    Ok(())
}

async fn set_schedule(State(s): State<AppState>, Json(sched): Json<Schedule>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let mut cfg = load()?;
    if cfg.parity.is_empty() && (sched.sync_daily || sched.scrub_weekly) {
        return Err(bad("Configure d'abord un disque de parité"));
    }
    apply_schedule(&sched).await?;
    cfg.schedule = sched;
    exec::write_json(CONFIG, &cfg)?;
    Ok(Json(json!({ "ok": true })))
}

async fn snapraid(State(s): State<AppState>, Path(action): Path<String>) -> ApiResult<Value> {
    let cfg = load()?;
    if cfg.parity.is_empty() {
        return Err(bad("SnapRAID n'est pas configuré : ajoute un disque de parité"));
    }
    // Les noms « SnapRAID : sync » et « SnapRAID : vérif… » servent au verrou ci-dessous.
    let (label, args): (&str, Vec<&str>) = match action.as_str() {
        "sync" => ("sync", vec!["sync"]),
        "scrub" => ("vérification (scrub)", vec!["scrub", "-p", "10"]),
        "status" => ("état", vec!["status"]),
        "diff" => ("différences", vec!["diff"]),
        "smart" => ("rapport SMART", vec!["smart"]),
        _ => return Err(bad("Action SnapRAID inconnue")),
    };
    // status/diff/smart sont en lecture seule ; sync et scrub ne doivent pas se chevaucher.
    if matches!(action.as_str(), "sync" | "scrub") && (s.jobs.running("SnapRAID : sync") || s.jobs.running("SnapRAID : vérif")) {
        return Err(bad("Une synchronisation ou vérification SnapRAID est déjà en cours"));
    }
    let name = format!("SnapRAID : {label}");
    let id = s.jobs.spawn(&name, "snapraid", args.into_iter().map(String::from).collect());
    Ok(Json(json!({ "job": id })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(uuid: &str, mount: &str) -> Member {
        Member { uuid: uuid.into(), mount: mount.into(), fstype: "ext4".into(), label: None, size: 1 }
    }

    #[test]
    fn generates_configs() {
        let cfg = StorageConfig {
            data: vec![m("a", "/srv/disks/data1"), m("b", "/srv/disks/data2")],
            parity: vec![m("p", "/srv/disks/parity1"), m("q", "/srv/disks/parity2")],
            schedule: Schedule::default(),
        };
        let f = fstab_block(&cfg);
        assert!(f.contains("UUID=a /srv/disks/data1 ext4"));
        assert!(f.contains("/srv/disks/data1:/srv/disks/data2 /srv/pool fuse.mergerfs"));
        let s = snapraid_conf(&cfg);
        assert!(s.contains("parity /srv/disks/parity1/snapraid.parity"));
        assert!(s.contains("2-parity /srv/disks/parity2/snapraid.parity"));
        assert!(s.contains("data d2 /srv/disks/data2/"));
        assert!(s.contains("content /srv/disks/data1/.snapraid.content"));
    }

    fn content_files(conf: &str) -> usize {
        conf.lines().filter(|l| l.starts_with("content ")).count()
    }

    #[test]
    fn snapraid_multi_parity() {
        // 3 données + 3 parités : clés « parity », « 2-parity », « 3-parity » dans l'ordre.
        let cfg = StorageConfig {
            data: vec![m("a", "/srv/disks/data1"), m("b", "/srv/disks/data2"), m("c", "/srv/disks/data3")],
            parity: vec![m("p", "/srv/disks/parity1"), m("q", "/srv/disks/parity2"), m("r", "/srv/disks/parity3")],
            schedule: Schedule::default(),
        };
        let s = snapraid_conf(&cfg);
        let keys: Vec<&str> = s.lines().filter(|l| l.contains("snapraid.parity")).map(|l| l.split(' ').next().unwrap()).collect();
        assert_eq!(keys, vec!["parity", "2-parity", "3-parity"]);
        assert!(s.contains("3-parity /srv/disks/parity3/snapraid.parity\n"));
        assert!(s.contains("data d1 /srv/disks/data1/\ndata d2 /srv/disks/data2/\ndata d3 /srv/disks/data3/\n"));
        // Assez de fichiers content (/var + 3 données ≥ 3 parités + 1) : aucun sur la parité.
        assert_eq!(content_files(&s), 4);
        assert!(!s.contains("content /srv/disks/parity"));
        // Aucun disque de parité déclaré comme donnée et inversement.
        assert!(!s.lines().any(|l| l.starts_with("data ") && l.contains("parity")));

        // 1 donnée + 2 parités : SnapRAID exige 3 fichiers content, le 3e va sur une parité.
        let small = StorageConfig {
            data: vec![m("a", "/srv/disks/data1")],
            parity: vec![m("p", "/srv/disks/parity1"), m("q", "/srv/disks/parity2")],
            schedule: Schedule::default(),
        };
        let s = snapraid_conf(&small);
        assert_eq!(content_files(&s), 3);
        assert!(s.contains("content /srv/disks/parity1/snapraid.content\n"));
        assert!(!s.contains("content /srv/disks/parity2/"));

        // 6 parités (maximum SnapRAID) : jusqu'à « 6-parity ».
        let six = StorageConfig {
            data: vec![m("a", "/srv/disks/data1")],
            parity: (1..=6).map(|i| m(&format!("p{i}"), &format!("/srv/disks/parity{i}"))).collect(),
            schedule: Schedule::default(),
        };
        let s = snapraid_conf(&six);
        assert!(s.contains("6-parity /srv/disks/parity6/snapraid.parity"));
        assert!(content_files(&s) >= 7);
    }

    #[test]
    fn fstab_multi_parity() {
        let cfg = StorageConfig {
            data: vec![m("a", "/srv/disks/data1"), m("b", "/srv/disks/data2")],
            parity: vec![m("p", "/srv/disks/parity1"), m("q", "/srv/disks/parity2")],
            schedule: Schedule::default(),
        };
        let f = fstab_block(&cfg);
        let lines: Vec<&str> = f.lines().collect();
        // Une ligne par disque (données puis parités), puis le pool en dernier.
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[2], "UUID=p /srv/disks/parity1 ext4 defaults,nofail,noatime 0 2");
        assert_eq!(lines[3], "UUID=q /srv/disks/parity2 ext4 defaults,nofail,noatime 0 2");
        assert!(lines[4].starts_with("/srv/disks/data1:/srv/disks/data2 /srv/pool fuse.mergerfs "));
        // Les parités ne font jamais partie du pool.
        assert!(!lines[4].contains("parity"));
        assert!(lines[4].contains("nofail") && lines[4].ends_with(" 0 0"));
        // Le bloc s'insère et se remplace dans fstab sans toucher au reste.
        let base = "UUID=root / ext4 defaults 0 1\n";
        let once = exec::replace_block(base, &f);
        assert_eq!(exec::replace_block(&once, &f), once);
        assert!(once.starts_with(base));
        // Sans disque : bloc vide, fstab rendu intact.
        let empty = fstab_block(&StorageConfig::default());
        assert!(empty.is_empty());
        assert_eq!(exec::replace_block(&once, &empty), base);
    }

    #[test]
    fn release_and_start_order() {
        let old = StorageConfig {
            data: vec![m("a", "/srv/disks/data1"), m("b", "/srv/disks/data2")],
            parity: vec![m("p", "/srv/disks/parity1")],
            schedule: Schedule::default(),
        };
        // Disques inchangés : seul le pool est démonté.
        assert_eq!(mounts_to_release(&old, &old), vec![POOL.to_string()]);
        // data1 et data2 échangent leurs disques : les deux doivent être démontés.
        let swapped = StorageConfig { data: vec![m("b", "/srv/disks/data1"), m("a", "/srv/disks/data2")], ..old.clone() };
        let r = mounts_to_release(&old, &swapped);
        assert!(r.contains(&"/srv/disks/data1".to_string()) && r.contains(&"/srv/disks/data2".to_string()));
        assert!(!r.contains(&"/srv/disks/parity1".to_string()));
        // Parité retirée : démontée.
        let no_parity = StorageConfig { parity: vec![], ..old.clone() };
        assert_eq!(mounts_to_release(&old, &no_parity), vec![POOL.to_string(), "/srv/disks/parity1".to_string()]);
        // Montage : les disques d'abord, le pool en dernier ; pas de pool sans disque de données.
        let start = mounts_to_start(&old);
        assert_eq!(start.last(), Some(&POOL));
        assert_eq!(start.len(), 4);
        let only_parity = StorageConfig { data: vec![], ..old };
        assert!(!mounts_to_start(&only_parity).contains(&POOL));
    }

    #[test]
    fn pool_dropins_generation() {
        assert_eq!(pool_dropin(), "[Unit]\nRequiresMountsFor=/srv/pool\n");
        // Pool présent : un drop-in pour smbd et un pour nfs-server, même contenu.
        let cfg = StorageConfig { data: vec![m("a", "/srv/disks/data1")], ..Default::default() };
        let d = pool_dropins(&cfg);
        let paths: Vec<&str> = d.iter().map(|(p, _)| *p).collect();
        assert_eq!(
            paths,
            vec![
                "/etc/systemd/system/smbd.service.d/privanas-pool.conf",
                "/etc/systemd/system/nfs-server.service.d/privanas-pool.conf",
            ]
        );
        assert!(d.iter().all(|(_, c)| c == "[Unit]\nRequiresMountsFor=/srv/pool\n"));
        // Pas de disque de données (aucun disque, ou parité seule) : aucun drop-in, ils sont retirés.
        assert!(pool_dropins(&StorageConfig::default()).is_empty());
        let only_parity = StorageConfig { parity: vec![m("p", "/srv/disks/parity1")], ..Default::default() };
        assert!(pool_dropins(&only_parity).is_empty());
    }

    #[test]
    fn mountinfo_parsing() {
        let mi = "22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
                  40 22 0:45 / /srv/pool rw,relatime shared:20 - fuse.mergerfs privanas-pool rw\n\
                  41 22 8:17 / /srv/disks/data1 rw shared:21 - ext4 /dev/sdb1 rw\n\
                  42 22 8:33 / /mnt/a\\040b rw shared:22 - ext4 /dev/sdc1 rw\n";
        assert!(mountinfo_has(mi, POOL));
        assert!(mountinfo_has(mi, "/srv/disks/data1"));
        assert!(mountinfo_has(mi, "/mnt/a b"));
        assert!(!mountinfo_has(mi, "/srv"));
        assert!(!mountinfo_has(mi, "/srv/pool/Films"));
        // La source « privanas-pool » ne doit pas être prise pour un point de montage.
        assert!(!mountinfo_has(mi, "privanas-pool"));
        assert!(!mountinfo_has("22 1 8:1 / / rw - ext4 /dev/sda1 rw\n", POOL));
    }

    #[test]
    fn roles() {
        let cfg = StorageConfig { data: vec![m("a", "/srv/disks/data1")], parity: vec![m("p", "/srv/disks/parity1")], schedule: Schedule::default() };
        assert_eq!(cfg.role_of("a"), Some("data"));
        assert_eq!(cfg.role_of("p"), Some("parity"));
        assert_eq!(cfg.role_of("z"), None);
    }
}
