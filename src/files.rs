//! Accès aux fichiers (application PC/Mac et interface web).
//!
//! Chemins :
//!   `/`                     racine : dossiers accessibles à la personne connectée
//!   `/~/…`                  dossier personnel de l'utilisateur connecté
//!   `/~homes/<user>/…`      dossiers personnels de tous les utilisateurs (admin seulement)
//!   `/<partage>/…`          partage du pool (selon les droits du partage)
//!
//! Le démon tourne en root : tous les accès passent par `safefs`, qui ouvre chaque composant sans
//! suivre de lien symbolique et travaille sur des descripteurs. Un lien placé dans un partage
//! (par NFS, SMB ou depuis un conteneur) ne permet donc ni de lire ni d'écrire hors du dossier.

use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Query},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Extension, Json, Router,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::auth::Identity;
use crate::error::{bad, ApiResult, AppError};
use crate::safefs::Dir;
use crate::{exec, shares, users, AppState};

const HOME_ALIAS: &str = "~";
const HOMES_ALIAS: &str = "~homes";

#[derive(Deserialize)]
struct PathQ {
    path: String,
    #[serde(default)]
    hidden: bool,
    /// Envoi : remplacer un fichier existant (sinon 409).
    #[serde(default)]
    overwrite: bool,
}

#[derive(Serialize)]
struct Entry {
    name: String,
    dir: bool,
    size: u64,
    modified: u64,
}

/// Cible résolue d'un chemin PrivaNAS.
struct Target {
    /// Racine dont on ne doit pas sortir.
    root: PathBuf,
    /// Composants sous la racine.
    comps: Vec<String>,
    writable: bool,
    /// Propriétaire des fichiers créés, et dossier privé (perso) ou partagé.
    owner: Option<String>,
    private: bool,
    /// Identité Unix d'un utilisateur NAS : ses droits sur les fichiers sont vérifiés comme le
    /// ferait Samba (le démon tourne en root). `None` pour l'admin. Lue au premier besoin.
    user: Option<String>,
    cred: std::sync::OnceLock<Option<Cred>>,
}

/// uid et groupes (principal + secondaires) d'un utilisateur NAS.
#[derive(Clone, Debug)]
#[cfg_attr(not(unix), allow(dead_code))]
struct Cred {
    uid: u32,
    gids: Vec<u32>,
}

const R_OK: u32 = 4;
const W_OK: u32 = 2;
const X_OK: u32 = 1;

/// Les bits de droits Unix (propriétaire, groupe ou autres) accordent-ils `want` ?
#[cfg(unix)]
fn may(md: &std::fs::Metadata, c: &Cred, want: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    let m = md.mode();
    let bits = if md.uid() == c.uid {
        (m >> 6) & 7
    } else if c.gids.contains(&md.gid()) {
        (m >> 3) & 7
    } else {
        m & 7
    };
    bits & want == want
}

#[cfg(not(unix))]
fn may(_md: &std::fs::Metadata, _c: &Cred, _want: u32) -> bool {
    true
}

fn denied() -> AppError {
    bad("Accès refusé : tu n'as pas les droits sur ce dossier ou ce fichier")
}

/// Identité Unix d'un utilisateur NAS, lue dans /etc/passwd et /etc/group.
fn cred_of(user: &str) -> Result<Option<Cred>, AppError> {
    if exec::dry_run() {
        return Ok(None);
    }
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let (uid, gid) = passwd
        .lines()
        .find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.first() == Some(&user)).then(|| Some((f.get(2)?.parse::<u32>().ok()?, f.get(3)?.parse::<u32>().ok()?))).flatten()
        })
        .ok_or_else(|| bad("Utilisateur inconnu du système"))?;
    let mut gids = vec![gid];
    for l in std::fs::read_to_string("/etc/group").unwrap_or_default().lines() {
        let f: Vec<&str> = l.split(':').collect();
        if f.get(3).is_some_and(|m| m.split(',').any(|x| x == user)) {
            if let Some(g) = f.get(2).and_then(|g| g.parse::<u32>().ok()) {
                gids.push(g);
            }
        }
    }
    Ok(Some(Cred { uid, gids }))
}

impl Target {
    fn depth(&self) -> usize {
        self.comps.len()
    }

    /// Identité Unix à contrôler (`None` = admin, pas de contrôle).
    fn cred(&self) -> Result<Option<&Cred>, AppError> {
        let Some(u) = &self.user else { return Ok(None) };
        if self.cred.get().is_none() {
            let c = cred_of(u)?;
            let _ = self.cred.set(c);
        }
        Ok(self.cred.get().and_then(|c| c.as_ref()))
    }

    /// Ouvre la racine puis chaque composant ; chaque dossier traversé doit être franchissable (x).
    fn open_checked(&self, comps: &[String]) -> Result<Dir, AppError> {
        let mut d = Dir::open(&self.root, &[]).map_err(io_err)?;
        self.need_dir(&d, X_OK)?;
        for c in comps {
            d = d.open_dir(c).map_err(io_err)?;
            self.need_dir(&d, X_OK)?;
        }
        Ok(d)
    }

    /// Droits de l'utilisateur sur un dossier ouvert.
    fn need_dir(&self, d: &Dir, want: u32) -> Result<(), AppError> {
        if let Some(c) = self.cred()? {
            let md = std::fs::metadata(d.path()).map_err(io_err)?;
            if !may(&md, c, want) {
                return Err(denied());
            }
        }
        Ok(())
    }

    /// Droits de l'utilisateur sur une entrée d'un dossier (sans suivre de lien).
    fn need_child(&self, d: &Dir, name: &str, want: u32) -> Result<(), AppError> {
        if let Some(c) = self.cred()? {
            let md = std::fs::symlink_metadata(d.child_path(name)).map_err(io_err)?;
            if !may(&md, c, want) {
                return Err(denied());
            }
        }
        Ok(())
    }

    /// Pour supprimer un dossier entier : l'utilisateur doit pouvoir vider chaque sous-dossier
    /// (lecture, écriture, traversée), comme `rm -r` lancé sous son compte.
    fn need_tree(&self, d: &Dir, name: &str) -> Result<(), AppError> {
        let Some(c) = self.cred()? else { return Ok(()) };
        let mut stack = vec![d.child_path(name)];
        let mut seen = 0usize;
        while let Some(p) = stack.pop() {
            let md = std::fs::symlink_metadata(&p).map_err(io_err)?;
            if !md.is_dir() {
                continue;
            }
            if !may(&md, c, R_OK | W_OK | X_OK) {
                return Err(denied());
            }
            for e in std::fs::read_dir(&p).map_err(io_err)?.flatten() {
                seen += 1;
                if seen > 200_000 {
                    return Err(bad("Dossier trop volumineux pour être supprimé ici"));
                }
                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    stack.push(e.path());
                }
            }
        }
        Ok(())
    }

    /// Le dossier désigné (lui-même).
    fn dir(&self) -> Result<Dir, AppError> {
        self.open_checked(&self.comps)
    }

    /// Le dossier parent et le nom du dernier composant.
    fn parent(&self) -> Result<(Dir, String), AppError> {
        let (name, dirs) = self.comps.split_last().ok_or_else(|| bad("Chemin invalide"))?;
        Ok((self.open_checked(dirs)?, name.clone()))
    }
}

/// Erreur d'accès disque → message clair (un lien symbolique donne « refusé »).
///
/// Les codes errno bruts ne sont interprétés que sous Linux (ailleurs, 20 et 40 veulent dire autre chose).
fn io_err(e: std::io::Error) -> AppError {
    use std::io::ErrorKind as K;
    if cfg!(target_os = "linux") && e.raw_os_error() == Some(40) {
        return bad("Accès refusé : lien symbolique"); // ELOOP (O_NOFOLLOW sur un lien)
    }
    match e.kind() {
        K::NotADirectory => bad("Ce n'est pas un dossier"),
        K::IsADirectory => bad("C'est un dossier"),
        K::NotFound => bad("Fichier ou dossier introuvable"),
        K::AlreadyExists => AppError::new(StatusCode::CONFLICT, "Ce nom existe déjà"),
        K::DirectoryNotEmpty => AppError::new(StatusCode::CONFLICT, "Le dossier n'est pas vide"),
        // 400 et non 403 : l'interface réserve 401/403 à la session.
        K::PermissionDenied => bad("Accès refusé par le système de fichiers"),
        K::CrossesDevices => bad("Déplacement impossible entre ces deux dossiers (disques différents) : copie puis supprime"),
        K::StorageFull | K::QuotaExceeded => bad("Plus assez d'espace disque"),
        K::InvalidInput | K::InvalidFilename => bad(e.to_string()),
        _ => AppError::from(anyhow::anyhow!(e)),
    }
}

/// Chemin sans les « / » de début et de fin. Les espaces sont gardés : « notes » et « notes » suivi
/// d'une espace sont deux fichiers différents, qu'il faut pouvoir ouvrir et supprimer.
fn trim_path(path: &str) -> &str {
    path.trim_matches('/')
}

fn split(path: &str) -> Result<Vec<&str>, AppError> {
    let trimmed = trim_path(path);
    if trimmed.is_empty() {
        return Ok(vec![]);
    }
    trimmed
        .split('/')
        .map(|c| {
            if c.is_empty() || c == "." || c == ".." || c.contains('\\') || c.contains('\0') || c.len() > 255 {
                Err(bad("Chemin invalide"))
            } else {
                Ok(c)
            }
        })
        .collect()
}

/// L'utilisateur a-t-il accès à ce partage (et en écriture ?).
fn share_access(sh: &shares::Share, who: &Identity) -> Option<bool> {
    match who {
        Identity::Admin => Some(true),
        Identity::User(u) => {
            let allowed = sh.smb && (sh.guest || sh.users.is_empty() || sh.users.contains(u));
            allowed.then_some(!sh.read_only)
        }
    }
}

fn resolve(who: &Identity, path: &str) -> Result<Option<Target>, AppError> {
    let parts = split(path)?;
    let Some(first) = parts.first() else { return Ok(None) };
    let (root, rest, writable, owner, private) = match (*first, who) {
        (HOME_ALIAS, Identity::User(u)) => {
            (exec::path(&format!("{}/{u}", users::HOMES)), &parts[1..], true, Some(u.clone()), true)
        }
        (HOME_ALIAS, Identity::Admin) => return Err(bad("Le compte admin n'a pas de dossier personnel")),
        (HOMES_ALIAS, Identity::Admin) => {
            // L'admin peut entrer dans le dossier perso de chacun ; les fichiers créés restent à leur propriétaire.
            let owner = parts.get(1).map(|u| u.to_string());
            (exec::path(users::HOMES), &parts[1..], true, owner, true)
        }
        (HOMES_ALIAS, Identity::User(_)) => return Err(bad("Accès refusé")),
        (share, _) => {
            let all = shares::load()?;
            let sh = all.iter().find(|s| s.name == share).ok_or_else(|| bad(format!("Dossier inconnu : {share}")))?;
            let writable = share_access(sh, who).ok_or_else(|| bad("Tu n'as pas accès à ce partage"))?;
            let owner = match who {
                Identity::User(u) => Some(u.clone()),
                Identity::Admin => None,
            };
            (exec::path(&sh.path()), &parts[1..], writable, owner, false)
        }
    };
    let user = match who {
        Identity::User(u) => Some(u.clone()),
        Identity::Admin => None,
    };
    Ok(Some(Target {
        root,
        comps: rest.iter().map(|s| s.to_string()).collect(),
        writable,
        owner,
        private,
        user,
        cred: std::sync::OnceLock::new(),
    }))
}

fn need(who: &Identity, path: &str) -> Result<Target, AppError> {
    resolve(who, path)?.ok_or_else(|| bad("Action impossible à la racine : ouvre un dossier"))
}

fn writable(t: &Target) -> Result<(), AppError> {
    if !t.writable {
        return Err(bad("Ce partage est en lecture seule"));
    }
    Ok(())
}

/// Profondeur minimale pour écrire : dans un partage (1), ou dans le dossier perso de quelqu'un (2 sous ~homes).
fn min_depth(path: &str) -> usize {
    if trim_path(path).split('/').next() == Some(HOMES_ALIAS) { 2 } else { 1 }
}

fn mtime(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

/// uid/gid du propriétaire et gid du groupe nasusers.
fn ids(owner: Option<&str>) -> (Option<(u32, u32)>, Option<u32>) {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let user = owner.and_then(|o| {
        passwd.lines().find(|l| l.starts_with(&format!("{o}:"))).and_then(|l| {
            let f: Vec<&str> = l.split(':').collect();
            Some((f.get(2)?.parse::<u32>().ok()?, f.get(3)?.parse::<u32>().ok()?))
        })
    });
    let nas_gid = std::fs::read_to_string("/etc/group").ok().and_then(|g| {
        g.lines()
            .find(|l| l.starts_with(&format!("{}:", users::GROUP)))
            .and_then(|l| l.split(':').nth(2))
            .and_then(|x| x.parse::<u32>().ok())
    });
    (user, nas_gid)
}

/// Propriétaire et droits d'un élément créé (sans suivre de lien) :
/// - dossier perso : à l'utilisateur, privé (0600/0700) ;
/// - partage : à l'utilisateur (ou root), groupe nasusers, modifiable par le groupe (0664/2775).
fn fix_owner(dir: &Dir, name: &str, is_dir: bool, owner: Option<&str>, private: bool) {
    let (user, nas_gid) = ids(owner);
    let uid = user.map(|u| u.0).unwrap_or(0);
    let gid = if private { user.map(|u| u.1) } else { nas_gid };
    let mode = match (private, is_dir) {
        (true, true) => 0o700,
        (true, false) => 0o600,
        (false, true) => 0o2775,
        (false, false) => 0o664,
    };
    let _ = dir.set_owner_mode(name, Some(uid), gid, mode);
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/files", get(list).delete(remove))
        .route("/api/files/download", get(download))
        .route("/api/files/upload", put(upload).layer(DefaultBodyLimit::disable()))
        .route("/api/files/mkdir", post(mkdir))
        .route("/api/files/rename", post(rename))
}

fn root_entries(who: &Identity) -> Result<Vec<Value>, AppError> {
    let mut out = Vec::new();
    let md_of = |p: &PathBuf| std::fs::symlink_metadata(p).ok().as_ref().map(mtime).unwrap_or(0);
    match who {
        Identity::User(u) => {
            let home = exec::path(&format!("{}/{u}", users::HOMES));
            if home.is_dir() {
                out.push(json!({ "name": HOME_ALIAS, "label": "Mon dossier", "dir": true, "size": 0,
                                 "modified": md_of(&home), "share": true, "personal": true, "smb_name": u }));
            }
        }
        Identity::Admin => {
            let homes = exec::path(users::HOMES);
            if homes.is_dir() {
                out.push(json!({ "name": HOMES_ALIAS, "label": "Dossiers personnels", "dir": true, "size": 0,
                                 "modified": md_of(&homes), "share": true, "personal": true }));
            }
        }
    }
    for s in shares::load()? {
        if share_access(&s, who).is_none() {
            continue;
        }
        let p = exec::path(&s.path());
        out.push(json!({ "name": s.name, "label": s.name, "dir": true, "size": 0, "modified": md_of(&p),
                         "share": true, "comment": s.comment, "smb": s.smb, "smb_name": s.name, "read_only": s.read_only }));
    }
    Ok(out)
}

async fn list(Extension(who): Extension<Identity>, Query(q): Query<PathQ>) -> ApiResult<Value> {
    let Some(t) = resolve(&who, &q.path)? else {
        return Ok(Json(json!({ "path": "/", "entries": root_entries(&who)? })));
    };
    let dir = t.dir()?;
    t.need_dir(&dir, R_OK)?;
    let mut entries = Vec::new();
    for e in std::fs::read_dir(dir.path()).map_err(io_err)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !q.hidden && name.starts_with('.') {
            continue;
        }
        // DirEntry::metadata ne suit pas les liens : un lien apparaît comme un fichier, et reste inaccessible.
        let Ok(md) = e.metadata() else { continue };
        entries.push(Entry { name, dir: md.is_dir(), size: if md.is_dir() { 0 } else { md.len() }, modified: mtime(&md) });
    }
    entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(Json(json!({ "path": q.path, "entries": entries, "writable": t.writable && t.depth() >= min_depth(&q.path) - 1 })))
}

/// Nom de fichier pour Content-Disposition (RFC 5987).
fn disposition(name: &str) -> String {
    let ascii: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "._- ".contains(c) { c } else { '_' }).collect();
    let enc: String = name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"._-".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{enc}")
}

async fn download(Extension(who): Extension<Identity>, Query(q): Query<PathQ>) -> Result<Response, AppError> {
    let t = need(&who, &q.path)?;
    let (dir, name) = t.parent()?;
    t.need_child(&dir, &name, R_OK)?;
    let std_file = dir.open_read(&name).map_err(io_err)?;
    let len = std_file.metadata()?.len();
    let file = tokio::fs::File::from_std(std_file);
    let body = Body::from_stream(tokio_util::io::ReaderStream::with_capacity(file, 256 * 1024));
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
            (header::CONTENT_DISPOSITION, disposition(&name)),
        ],
        body,
    )
        .into_response())
}

async fn upload(Extension(who): Extension<Identity>, Query(q): Query<PathQ>, body: Body) -> ApiResult<Value> {
    let t = need(&who, &q.path)?;
    writable(&t)?;
    if t.depth() < min_depth(&q.path) {
        return Err(bad("Choisis un dossier"));
    }
    let (dir, name) = t.parent()?;
    match dir.kind(&name).map_err(io_err)? {
        Some(true) => return Err(bad("Un dossier porte déjà ce nom")),
        Some(false) if !q.overwrite => {
            return Err(AppError::new(StatusCode::CONFLICT, format!("« {name} » existe déjà")));
        }
        Some(false) => t.need_child(&dir, &name, W_OK)?,
        None => {}
    }
    t.need_dir(&dir, W_OK)?;
    // Fichier temporaire au nom imprévisible, créé en exclusif sans suivre de lien.
    let tmp = {
        use rand::RngCore;
        let mut b = [0u8; 8];
        rand::rngs::OsRng.fill_bytes(&mut b);
        format!(".privanas-part-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
    };
    let std_file = dir.create_new(&tmp, 0o600).map_err(io_err)?;
    let mut f = tokio::fs::File::from_std(std_file);
    let mut stream = body.into_data_stream();
    let mut total: u64 = 0;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(c) => {
                total += c.len() as u64;
                if let Err(e) = f.write_all(&c).await {
                    drop(f);
                    let _ = dir.remove(&tmp);
                    return Err(e.into());
                }
            }
            Err(e) => {
                drop(f);
                let _ = dir.remove(&tmp);
                return Err(AppError::from(anyhow::anyhow!("envoi interrompu : {e}")));
            }
        }
    }
    f.flush().await?;
    drop(f);
    // Droits posés sur notre propre fichier temporaire, avant de le mettre en place.
    fix_owner(&dir, &tmp, false, t.owner.as_deref(), t.private);
    if let Err(e) = dir.rename(&tmp, &dir, &name) {
        let _ = dir.remove(&tmp);
        return Err(io_err(e));
    }
    Ok(Json(json!({ "ok": true, "size": total })))
}

#[derive(Deserialize)]
struct MkdirReq {
    path: String,
}

async fn mkdir(Extension(who): Extension<Identity>, Json(r): Json<MkdirReq>) -> ApiResult<Value> {
    let t = need(&who, &r.path)?;
    writable(&t)?;
    if t.depth() < min_depth(&r.path) {
        return Err(bad("Les partages se créent dans l'interface d'administration"));
    }
    let (dir, name) = t.parent()?;
    t.need_dir(&dir, W_OK)?;
    dir.mkdir(&name, 0o700).map_err(io_err)?;
    fix_owner(&dir, &name, true, t.owner.as_deref(), t.private);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct RenameReq {
    from: String,
    to: String,
}

async fn rename(Extension(who): Extension<Identity>, Json(r): Json<RenameReq>) -> ApiResult<Value> {
    let from = need(&who, &r.from)?;
    let to = need(&who, &r.to)?;
    writable(&from)?;
    writable(&to)?;
    if from.depth() < min_depth(&r.from) || to.depth() < min_depth(&r.to) {
        return Err(bad("Un partage ou un dossier personnel ne se renomme pas ici"));
    }
    let (fdir, fname) = from.parent()?;
    let (tdir, tname) = to.parent()?;
    if fdir.kind(&fname).map_err(io_err)?.is_none() {
        return Err(bad("Fichier ou dossier introuvable"));
    }
    if tdir.kind(&tname).map_err(io_err)?.is_some() {
        return Err(AppError::new(StatusCode::CONFLICT, "La destination existe déjà"));
    }
    from.need_dir(&fdir, W_OK)?;
    to.need_dir(&tdir, W_OK)?;
    // Un dossier déplacé ailleurs doit lui-même être modifiable (son entrée « .. » change).
    if fdir.kind(&fname).map_err(io_err)? == Some(true) && from.comps[..from.comps.len() - 1] != to.comps[..to.comps.len() - 1] {
        from.need_child(&fdir, &fname, W_OK)?;
    }
    fdir.rename(&fname, &tdir, &tname).map_err(io_err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn remove(Extension(who): Extension<Identity>, Query(q): Query<PathQ>) -> ApiResult<Value> {
    let t = need(&who, &q.path)?;
    writable(&t)?;
    // L'admin ne supprime pas un dossier perso entier depuis ici.
    if t.depth() < min_depth(&q.path) {
        return Err(bad("Ce dossier ne peut pas être supprimé ici"));
    }
    let (dir, name) = t.parent()?;
    t.need_dir(&dir, W_OK)?;
    t.need_tree(&dir, &name)?;
    dir.remove(&name).map_err(io_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_encodes() {
        let d = disposition("Vidéo été.mp4");
        assert!(d.contains("filename*=UTF-8''Vid%C3%A9o%20%C3%A9t%C3%A9.mp4"));
    }

    #[test]
    fn rejects_traversal() {
        assert!(split("/Films/../etc").is_err());
        assert!(split("/Films/./a").is_err());
        assert!(split("/Films//a").is_err());
        assert_eq!(split("/").unwrap().len(), 0);
        assert_eq!(split("/~/Photos").unwrap(), vec!["~", "Photos"]);
    }

    #[test]
    fn split_cases() {
        assert_eq!(split("").unwrap().len(), 0);
        assert_eq!(split("///").unwrap().len(), 0);
        assert_eq!(split("Films/").unwrap(), vec!["Films"]);
        assert_eq!(split("/Films/Été 2024/a.mkv").unwrap(), vec!["Films", "Été 2024", "a.mkv"]);
        // Espaces significatifs dans un nom (fichier « notes  » distinct de « notes »).
        assert_eq!(split("/Docs/notes ").unwrap(), vec!["Docs", "notes "]);
        assert!(split("/Films/a\\..\\b").is_err());
        assert!(split("/Films/a\0b").is_err());
        assert!(split(&format!("/Films/{}", "x".repeat(256))).is_err());
        assert!(split(&format!("/Films/{}", "x".repeat(255))).is_ok());
        assert!(split("/..").is_err());
        // « ... » est un nom de fichier valide (ce n'est pas un retour au parent).
        assert_eq!(split("/Films/...").unwrap(), vec!["Films", "..."]);
    }

    #[test]
    fn min_depth_cases() {
        assert_eq!(min_depth("/Films/a"), 1);
        assert_eq!(min_depth("/~/a"), 1);
        assert_eq!(min_depth("/~homes/bob/a"), 2);
        assert_eq!(min_depth("~homes"), 2);
        assert_eq!(min_depth("/"), 1);
        // « ~homesX » est un partage ordinaire, pas l'alias.
        assert_eq!(min_depth("/~homesX/a"), 1);
        // Cohérent avec split : même premier composant.
        for p in ["/~homes/bob", "~homes/bob/", "/Films"] {
            let first = split(p).unwrap()[0];
            assert_eq!(min_depth(p) == 2, first == HOMES_ALIAS);
        }
    }

    #[test]
    fn io_err_messages() {
        use std::io::{Error, ErrorKind};
        let e = io_err(Error::new(ErrorKind::NotFound, "x"));
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.msg.contains("introuvable"));
        let e = io_err(Error::new(ErrorKind::AlreadyExists, "x"));
        assert_eq!(e.status, StatusCode::CONFLICT);
        let e = io_err(Error::new(ErrorKind::InvalidInput, "nom invalide"));
        assert_eq!((e.status, e.msg.as_str()), (StatusCode::BAD_REQUEST, "nom invalide"));
        assert_eq!(io_err(Error::new(ErrorKind::PermissionDenied, "x")).status, StatusCode::BAD_REQUEST);
        assert_eq!(io_err(Error::new(ErrorKind::DirectoryNotEmpty, "x")).status, StatusCode::CONFLICT);
        assert!(io_err(Error::new(ErrorKind::NotADirectory, "x")).msg.contains("pas un dossier"));
        assert!(io_err(Error::new(ErrorKind::StorageFull, "x")).msg.contains("espace"));
        // Erreur inattendue : 500.
        assert_eq!(io_err(Error::other("boum")).status, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn io_err_linux_errno() {
        // ELOOP (lien symbolique ouvert avec O_NOFOLLOW) et ENOTDIR.
        assert!(io_err(std::io::Error::from_raw_os_error(40)).msg.contains("lien symbolique"));
        assert!(io_err(std::io::Error::from_raw_os_error(20)).msg.contains("pas un dossier"));
        assert_eq!(io_err(std::io::Error::from_raw_os_error(2)).status, StatusCode::BAD_REQUEST); // ENOENT
    }

    #[test]
    fn share_access_rules() {
        let sh = |smb: bool, guest: bool, users: Vec<String>, ro: bool| shares::Share {
            name: "Films".into(), comment: String::new(), smb, nfs: false, nfs_clients: String::new(),
            read_only: ro, guest, users, recycle: false, fsid: 1, nfs_root: false,
        };
        let alice = Identity::User("alice".into());
        assert_eq!(share_access(&sh(true, false, vec![], false), &alice), Some(true));
        assert_eq!(share_access(&sh(true, false, vec![], true), &alice), Some(false));
        assert_eq!(share_access(&sh(true, false, vec!["bob".into()], false), &alice), None);
        assert_eq!(share_access(&sh(true, true, vec!["bob".into()], false), &alice), Some(true));
        assert_eq!(share_access(&sh(false, true, vec![], false), &alice), None); // NFS seul
        assert_eq!(share_access(&sh(false, false, vec!["bob".into()], false), &Identity::Admin), Some(true));
    }

    #[cfg(unix)]
    #[test]
    fn unix_mode_bits() {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("privanas-may-{}", std::process::id()));
        std::fs::write(&p, b"x").unwrap();
        let md = |mode: u32| {
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            std::fs::metadata(&p).unwrap()
        };
        use std::os::unix::fs::MetadataExt;
        let m = md(0o640);
        let owner = Cred { uid: m.uid(), gids: vec![] };
        let group = Cred { uid: m.uid() + 12345, gids: vec![m.gid()] };
        let other = Cred { uid: m.uid() + 12345, gids: vec![m.gid() + 12345] };
        assert!(may(&m, &owner, R_OK | W_OK));
        assert!(may(&m, &group, R_OK) && !may(&m, &group, W_OK));
        assert!(!may(&m, &other, R_OK));
        // Le propriétaire n'hérite pas des droits du groupe (comme le noyau).
        let m = md(0o070);
        let both = Cred { uid: m.uid(), gids: vec![m.gid()] };
        assert!(!may(&m, &both, R_OK));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn disposition_ascii_fallback() {
        let d = disposition("a\"b;c.txt");
        assert!(d.starts_with("attachment; filename=\"a_b_c.txt\""));
        assert!(d.contains("filename*=UTF-8''a%22b%3Bc.txt"));
    }

    #[test]
    fn user_cannot_reach_other_homes() {
        let u = Identity::User("alice".into());
        assert!(resolve(&u, "/~homes/bob").is_err());
        assert!(resolve(&Identity::Admin, "/~/x").is_err());
        let t = resolve(&u, "/~/Photos").unwrap().unwrap();
        assert!(t.root.ends_with("homes/alice"));
        assert_eq!(t.comps, vec!["Photos".to_string()]);
        assert!(t.private);
    }
}
