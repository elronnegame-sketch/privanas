//! Dossiers partagés dans le pool, exposés en SMB (Samba) et/ou NFS.

use anyhow::Result;
use axum::{
    extract::{Path, State},
    routing::{get, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{bad, ApiResult, AppError};
use crate::{exec, storage, users, AppState};

const CONFIG: &str = "/etc/privanas/shares.json";
const SMB_CONF: &str = "/etc/samba/privanas-shares.conf";
const NFS_EXPORTS: &str = "/etc/exports.d/privanas.exports";

#[derive(Serialize, Deserialize, Clone)]
pub struct Share {
    pub name: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default = "yes")]
    pub smb: bool,
    #[serde(default)]
    pub nfs: bool,
    /// Clients NFS autorisés, séparés par des espaces (ex. `192.168.1.0/24`).
    #[serde(default)]
    pub nfs_clients: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub guest: bool,
    /// Utilisateurs autorisés ; vide = tous les membres de `nasusers`.
    #[serde(default)]
    pub users: Vec<String>,
    #[serde(default)]
    pub recycle: bool,
    /// Identifiant NFS stable (obligatoire pour exporter un système FUSE comme mergerfs).
    #[serde(default)]
    pub fsid: u32,
    /// NFS sans « root squash » : nécessaire pour les sauvegardes Proxmox (vzdump écrit en root).
    #[serde(default)]
    pub nfs_root: bool,
}

/// Crée ou met à jour un partage depuis le code (l'appelant tient `cfg_lock`).
pub async fn upsert(mut sh: Share) -> Result<(), AppError> {
    pool_ready()?;
    validate(&sh).await?;
    let mut shares = load()?;
    match shares.iter().position(|x| x.name == sh.name) {
        Some(i) => {
            sh.fsid = shares[i].fsid;
            shares[i] = sh;
        }
        None => {
            sh.fsid = shares.iter().map(|x| x.fsid).max().unwrap_or(0) + 1;
            shares.push(sh);
        }
    }
    apply(&shares).await?;
    exec::write_json(CONFIG, &shares)?;
    Ok(())
}

fn yes() -> bool {
    true
}

impl Share {
    pub fn path(&self) -> String {
        format!("{}/{}", storage::POOL, self.name)
    }
}

pub fn load() -> Result<Vec<Share>> {
    Ok(exec::read_json(CONFIG)?.unwrap_or_default())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/shares", get(list).post(create))
        .route("/api/shares/{name}", put(update).delete(remove))
}

async fn list() -> ApiResult<Vec<Share>> {
    Ok(Json(load()?))
}

async fn validate(sh: &Share) -> Result<(), AppError> {
    if !exec::is_simple_name(&sh.name, 32) {
        return Err(bad("Nom de partage invalide (lettres, chiffres, _ et -, 32 max)"));
    }
    if ["global", "homes", "printers", "print$"].contains(&sh.name.to_lowercase().as_str()) {
        return Err(bad("Ce nom est réservé par Samba"));
    }
    // Dossiers internes du pool (disques des VM, images ISO) : jamais exposés en partage.
    if ["vms", "isos"].contains(&sh.name.to_lowercase().as_str()) {
        return Err(bad("Ce nom est réservé par PrivaNAS (disques des VM, images ISO)"));
    }
    if !exec::is_single_line(&sh.comment, 80) {
        return Err(bad("Commentaire invalide (une ligne, 80 caractères max)"));
    }
    if !sh.smb && !sh.nfs {
        return Err(bad("Active au moins SMB ou NFS"));
    }
    if sh.nfs {
        let ok = !sh.nfs_clients.trim().is_empty()
            && sh.nfs_clients.split_whitespace().all(|c| {
                c.len() <= 64 && c.chars().all(|ch| ch.is_ascii_alphanumeric() || "./:*-_".contains(ch))
            });
        if !ok {
            return Err(bad("Clients NFS invalides (ex. 192.168.1.0/24, séparés par des espaces)"));
        }
        // Accès root (sauvegardes Proxmox) : uniquement des adresses IP précises, jamais « * » ni une plage.
        if sh.nfs_root && !sh.nfs_clients.split_whitespace().all(|c| c.parse::<std::net::IpAddr>().is_ok()) {
            return Err(bad("Partage NFS avec accès root : seules des adresses IP précises sont autorisées"));
        }
    }
    let known = users::list_users().await?;
    if let Some(u) = sh.users.iter().find(|u| !known.contains(u)) {
        return Err(bad(format!("Utilisateur inconnu : {u}")));
    }
    Ok(())
}

pub fn smb_conf(shares: &[Share]) -> String {
    let mut c = String::from("# Généré par PrivaNAS — modifier depuis l'interface web.\n");
    for sh in shares.iter().filter(|s| s.smb) {
        c.push_str(&format!("\n[{}]\n", sh.name));
        c.push_str(&format!("   path = {}\n", sh.path()));
        if !sh.comment.is_empty() {
            c.push_str(&format!("   comment = {}\n", sh.comment));
        }
        c.push_str("   browseable = yes\n");
        c.push_str(&format!("   read only = {}\n", if sh.read_only { "yes" } else { "no" }));
        if sh.guest {
            c.push_str("   guest ok = yes\n   force user = nobody\n");
        } else {
            c.push_str("   guest ok = no\n");
            if sh.users.is_empty() {
                c.push_str(&format!("   valid users = @{}\n", users::GROUP));
            } else {
                c.push_str(&format!("   valid users = {}\n", sh.users.join(" ")));
            }
        }
        c.push_str(&format!("   force group = {}\n", users::GROUP));
        c.push_str("   create mask = 0664\n   directory mask = 2775\n");
        if sh.recycle {
            c.push_str(
                "   vfs objects = catia fruit streams_xattr recycle\n   recycle:repository = .recycle/%U\n   \
                 recycle:keeptree = yes\n   recycle:versions = yes\n   recycle:touch = yes\n",
            );
        }
    }
    // Dossier personnel : chaque utilisateur voit un partage à son nom, privé.
    c.push_str(&format!(
        "\n[homes]\n   comment = Dossier personnel\n   path = {}/%S\n   browseable = no\n   read only = no\n   \
         valid users = %S\n   create mask = 0600\n   directory mask = 0700\n",
        users::HOMES
    ));
    c
}

/// Régénère la configuration (après l'ajout d'un utilisateur, par exemple).
pub async fn reapply() -> Result<()> {
    apply(&load()?).await
}

pub fn nfs_exports(shares: &[Share]) -> String {
    let mut c = String::from("# Généré par PrivaNAS — modifier depuis l'interface web.\n");
    for sh in shares.iter().filter(|s| s.nfs) {
        let mode = if sh.read_only { "ro" } else { "rw" };
        let clients: Vec<String> = sh
            .nfs_clients
            .split_whitespace()
            .map(|cl| {
                let squash = if sh.nfs_root { "no_root_squash" } else { "all_squash,anonuid=65534,anongid=65534" };
                format!("{cl}({mode},sync,no_subtree_check,fsid={},{squash})", sh.fsid)
            })
            .collect();
        c.push_str(&format!("\"{}\" {}\n", sh.path(), clients.join(" ")));
    }
    c
}

async fn apply(shares: &[Share]) -> Result<()> {
    // Pool non monté (suppression d'un partage, reapply après ajout d'un utilisateur…) : la
    // configuration Samba/NFS est régénérée, mais aucun dossier n'est créé dans /srv/pool, qui est
    // alors le point de montage vide et immuable du disque système.
    let mounted = storage::pool_mounted();
    if !mounted {
        tracing::warn!("pool non monté : dossiers de partage non créés dans {}", storage::POOL);
    }
    for sh in shares.iter().filter(|_| mounted) {
        let p = sh.path();
        exec::mkdir(&p)?;
        // Dossier du groupe nasusers, bit setgid pour que les nouveaux fichiers héritent du groupe.
        let _ = exec::run("chgrp", &[users::GROUP, &p]).await;
        let _ = exec::run("chmod", &["2775", &p]).await;
    }
    for u in users::list_users().await.unwrap_or_default() {
        let _ = users::ensure_home(&u).await;
    }
    exec::write_file(SMB_CONF, &smb_conf(shares))?;
    exec::write_file(NFS_EXPORTS, &nfs_exports(shares))?;
    let _ = exec::run("smbcontrol", &["all", "reload-config"]).await;
    if shares.iter().any(|s| s.nfs) {
        let _ = exec::run("systemctl", &["enable", "--now", "nfs-server"]).await;
    }
    let _ = exec::run("exportfs", &["-ra"]).await;
    Ok(())
}

/// Le pool doit exister et être monté : sinon /srv/pool est le dossier vide (rendu immuable par
/// privanas-pool-guard) du disque système, et créer un dossier de partage y échouerait en EPERM.
fn pool_ready() -> Result<(), AppError> {
    if storage::load()?.data.is_empty() {
        return Err(bad("Crée d'abord le pool de stockage (page Stockage)"));
    }
    if !storage::pool_mounted() {
        return Err(bad("Le pool de stockage n'est pas monté : vérifie les disques sur la page Stockage"));
    }
    Ok(())
}

async fn create(State(s): State<AppState>, Json(mut sh): Json<Share>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    pool_ready()?;
    validate(&sh).await?;
    let mut shares = load()?;
    if shares.iter().any(|x| x.name.eq_ignore_ascii_case(&sh.name)) {
        return Err(bad("Un partage porte déjà ce nom"));
    }
    sh.fsid = shares.iter().map(|x| x.fsid).max().unwrap_or(0) + 1;
    sh.nfs_root = false;
    shares.push(sh);
    apply(&shares).await?;
    exec::write_json(CONFIG, &shares)?;
    Ok(Json(json!({ "ok": true })))
}

async fn update(State(s): State<AppState>, Path(name): Path<String>, Json(mut sh): Json<Share>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    pool_ready()?;
    let mut shares = load()?;
    let idx = shares.iter().position(|x| x.name == name).ok_or_else(|| bad("Partage introuvable"))?;
    // Le nom définit le dossier : on ne le renomme pas ici.
    sh.name = name;
    sh.fsid = shares[idx].fsid;
    // Réservé au partage Proxmox : non modifiable depuis le formulaire.
    sh.nfs_root = shares[idx].nfs_root;
    validate(&sh).await?;
    shares[idx] = sh;
    apply(&shares).await?;
    exec::write_json(CONFIG, &shares)?;
    Ok(Json(json!({ "ok": true })))
}

async fn remove(State(s): State<AppState>, Path(name): Path<String>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let mut shares = load()?;
    let before = shares.len();
    shares.retain(|x| x.name != name);
    if shares.len() == before {
        return Err(bad("Partage introuvable"));
    }
    // Les données restent dans /srv/pool/<nom> : seul le partage réseau disparaît.
    apply(&shares).await?;
    exec::write_json(CONFIG, &shares)?;
    Ok(Json(json!({ "ok": true, "kept_data": format!("{}/{}", storage::POOL, name) })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_smb_and_nfs() {
        let sh = Share {
            name: "Films".into(),
            comment: "Vidéos".into(),
            smb: true,
            nfs: true,
            nfs_clients: "192.168.1.0/24".into(),
            read_only: false,
            guest: false,
            users: vec!["alice".into()],
            recycle: true,
            fsid: 3,
            nfs_root: false,
        };
        let smb = smb_conf(std::slice::from_ref(&sh));
        assert!(smb.contains("[Films]"));
        assert!(smb.contains("path = /srv/pool/Films"));
        assert!(smb.contains("valid users = alice"));
        assert!(smb.contains("recycle:repository"));
        let nfs = nfs_exports(&[sh]);
        assert!(nfs.contains("\"/srv/pool/Films\" 192.168.1.0/24(rw,sync,no_subtree_check,fsid=3"));
    }
}
