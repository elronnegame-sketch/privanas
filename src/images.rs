//! Images pour les conteneurs :
//!   - catalogue en ligne d'images.linuxcontainers.org (template LXC « download ») ;
//!   - modèles locaux (archives rootfs .tar.zst/.tar.xz/.tar.gz, ex. modèles CT Proxmox),
//!     envoyés depuis le navigateur ou téléchargés depuis une URL.
//!
//! Identifiants d'image : `lxc:<distro>:<version>` ou `tpl:<fichier>`.

use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::Result;
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Path, State},
    routing::{get, post, put},
    Json, Router,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::error::{bad, ApiResult, AppError};
use crate::{exec, AppState};

pub const TPL_DIR: &str = "/var/lib/privanas/templates";
const INDEX_URL: &str = "https://images.linuxcontainers.org/meta/1.0/index-system";
const MAX_TEMPLATE: u64 = 16 * 1024 * 1024 * 1024;
const EXTENSIONS: &[&str] = &[".tar.zst", ".tar.xz", ".tar.gz", ".tgz"];

#[derive(Serialize, Clone)]
pub struct CatalogEntry {
    pub id: String,
    pub distro: String,
    pub release: String,
}

static CACHE: Mutex<Option<(Instant, Vec<CatalogEntry>)>> = Mutex::new(None);

const MOCK_INDEX: &str = "alpine;3.21;amd64;default;20261128_13:00;/images/alpine/3.21/amd64/default/x
alpine;3.22;amd64;default;20261128_13:00;/x
alpine;edge;amd64;default;20261128_13:00;/x
archlinux;current;amd64;default;20261128_04:18;/x
centos;9-Stream;amd64;default;20261128_07:08;/x
debian;bookworm;amd64;default;20261128_05:24;/x
debian;trixie;amd64;default;20261128_05:24;/x
debian;trixie;amd64;cloud;20261128_05:24;/x
debian;trixie;arm64;default;20261128_05:24;/x
fedora;42;amd64;default;20261128_20:33;/x
fedora;43;amd64;default;20261128_20:33;/x
rockylinux;9;amd64;default;20261128_02:06;/x
ubuntu;jammy;amd64;default;20261128_07:42;/x
ubuntu;noble;amd64;default;20261128_07:42;/x
ubuntu;plucky;amd64;default;20261128_07:42;/x";

pub fn valid_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn parse_index(text: &str) -> Vec<CatalogEntry> {
    let mut out: Vec<CatalogEntry> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(';').collect();
            (f.len() >= 4 && f[2] == "amd64" && f[3] == "default" && valid_token(f[0]) && valid_token(f[1])).then(|| {
                CatalogEntry { id: format!("lxc:{}:{}", f[0], f[1]), distro: f[0].into(), release: f[1].into() }
            })
        })
        .collect();
    out.sort_by(|a, b| a.distro.cmp(&b.distro).then(b.release.cmp(&a.release)));
    out.dedup_by(|a, b| a.id == b.id);
    out
}

/// Catalogue en ligne (mis en cache 1 h). En cas d'échec réseau, renvoie le dernier cache connu.
pub async fn catalog() -> Result<Vec<CatalogEntry>> {
    if let Some((at, list)) = CACHE.lock().unwrap().as_ref() {
        if at.elapsed() < Duration::from_secs(3600) {
            return Ok(list.clone());
        }
    }
    let text = if exec::dry_run() {
        MOCK_INDEX.to_string()
    } else {
        let r = reqwest::Client::builder().timeout(Duration::from_secs(15)).build()?.get(INDEX_URL).send().await;
        match r.and_then(|r| r.error_for_status()) {
            Ok(r) => r.text().await?,
            Err(e) => {
                if let Some((_, list)) = CACHE.lock().unwrap().as_ref() {
                    return Ok(list.clone());
                }
                anyhow::bail!("catalogue d'images injoignable : {e}");
            }
        }
    };
    let list = parse_index(&text);
    *CACHE.lock().unwrap() = Some((Instant::now(), list.clone()));
    Ok(list)
}

pub fn valid_template_name(n: &str) -> bool {
    n.len() <= 128
        && !n.starts_with('.')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
        && EXTENSIONS.iter().any(|e| n.ends_with(e) && n.len() > e.len())
}

pub fn template_path(name: &str) -> String {
    format!("{TPL_DIR}/{name}")
}

#[derive(Serialize)]
pub struct Template {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub modified: u64,
}

pub fn templates() -> Result<Vec<Template>> {
    let dir = exec::path(TPL_DIR);
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&dir) else { return Ok(out) };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !valid_template_name(&name) {
            continue; // ignore les .part en cours
        }
        let md = e.metadata()?;
        let modified = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        out.push(Template { id: format!("tpl:{name}"), name, size: md.len(), modified });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Libellé lisible d'un identifiant d'image.
pub fn label(id: &str) -> String {
    if let Some(rest) = id.strip_prefix("lxc:") {
        let (d, r) = rest.split_once(':').unwrap_or((rest, ""));
        let mut c = d.chars();
        let d = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
        format!("{d} {r}")
    } else if let Some(f) = id.strip_prefix("tpl:") {
        format!("Modèle {f}")
    } else {
        id.to_string()
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/containers/images", get(list_images))
        .route("/api/templates", get(list_templates))
        .route("/api/templates/download", post(download))
        .route(
            "/api/templates/{name}",
            put(upload).delete(remove).layer(DefaultBodyLimit::disable()),
        )
}

async fn list_images() -> ApiResult<Value> {
    let (cat, err) = match catalog().await {
        Ok(c) => (c, None),
        Err(e) => (vec![], Some(format!("{e:#}"))),
    };
    Ok(Json(json!({ "catalog": cat, "catalog_error": err, "templates": templates()? })))
}

async fn list_templates() -> ApiResult<Value> {
    Ok(Json(json!(templates()?)))
}

async fn upload(Path(name): Path<String>, body: Body) -> ApiResult<Value> {
    if !valid_template_name(&name) {
        return Err(bad("Nom de fichier invalide : archive .tar.zst, .tar.xz, .tar.gz ou .tgz"));
    }
    let dir = exec::path(TPL_DIR);
    tokio::fs::create_dir_all(&dir).await?;
    let part = dir.join(format!(".{name}.part"));
    let mut f = tokio::fs::File::create(&part).await?;
    let mut stream = body.into_data_stream();
    let mut total: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(AppError::from(anyhow::anyhow!("envoi interrompu : {e}")));
            }
        };
        total += chunk.len() as u64;
        if total > MAX_TEMPLATE {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(bad("Fichier trop gros (16 Gio max)"));
        }
        f.write_all(&chunk).await?;
    }
    f.flush().await?;
    drop(f);
    tokio::fs::rename(&part, dir.join(&name)).await?;
    Ok(Json(json!({ "ok": true, "size": total })))
}

#[derive(Deserialize)]
struct DownloadReq {
    url: String,
}

async fn download(State(s): State<AppState>, Json(r): Json<DownloadReq>) -> ApiResult<Value> {
    let url = r.url.trim().to_string();
    let ok = (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() <= 500
        && url.chars().all(|c| c.is_ascii_graphic() && !"\"'`\\<>".contains(c));
    if !ok {
        return Err(bad("URL invalide"));
    }
    let name = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
    if !valid_template_name(&name) {
        return Err(bad("L'URL doit pointer vers une archive .tar.zst, .tar.xz, .tar.gz ou .tgz"));
    }
    if s.jobs.running(&format!("Modèle {name}")) {
        return Err(bad("Ce modèle est déjà en cours de téléchargement"));
    }
    exec::mkdir(TPL_DIR)?;
    let part = format!("{TPL_DIR}/.{name}.part");
    let final_path = template_path(&name);
    let after: crate::jobs::After = Box::pin(async move {
        if exec::dry_run() {
            exec::write_file(&final_path, "simulation")?;
        } else {
            std::fs::rename(exec::path(&part), exec::path(&final_path))?;
        }
        Ok(format!("Modèle enregistré : {final_path}"))
    });
    let part_real = exec::path(&format!("{TPL_DIR}/.{name}.part")).to_string_lossy().into_owned();
    let id = s.jobs.spawn_then(
        &format!("Modèle {name} : téléchargement"),
        "curl",
        vec!["-fL".into(), "-sS".into(), "--proto".into(), "=http,https".into(), "-o".into(), part_real, url],
        Some(after),
    );
    Ok(Json(json!({ "job": id })))
}

async fn remove(Path(name): Path<String>) -> ApiResult<Value> {
    if !valid_template_name(&name) {
        return Err(bad("Nom de fichier invalide"));
    }
    let p = exec::path(&template_path(&name));
    if !p.exists() {
        return Err(bad("Modèle introuvable"));
    }
    std::fs::remove_file(p)?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_and_names() {
        let c = parse_index(MOCK_INDEX);
        assert!(c.iter().any(|e| e.id == "lxc:debian:trixie"));
        assert_eq!(c.iter().filter(|e| e.id == "lxc:debian:trixie").count(), 1);
        assert!(valid_template_name("debian-13-standard_13.1-2_amd64.tar.zst"));
        assert!(!valid_template_name("../etc/passwd.tar.gz"));
        assert!(!valid_template_name(".tar.gz"));
        assert!(!valid_template_name("image.iso"));
        assert_eq!(label("lxc:debian:trixie"), "Debian trixie");
    }
}
