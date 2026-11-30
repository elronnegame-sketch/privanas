//! Mises à jour de PrivaNAS sans clé USB, et accès SSH.
//!
//! Canal de mise à jour : une URL de base qui sert `latest.json` :
//!   { "version": "0.3.0", "file": "privanasd", "sha256": "…", "notes": "…" }
//! Le binaire est téléchargé, son empreinte SHA-256 vérifiée, puis installé à la place de l'actuel.

use std::time::Duration;

use axum::{
    extract::{Query, State},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{bad, ApiResult, AppError};
use crate::{exec, AppState};

const CONFIG: &str = "/etc/privanas/update.json";
const AUTH_KEYS: &str = "/root/.ssh/authorized_keys";
const MAX_BINARY: u64 = 256 * 1024 * 1024;

#[derive(Serialize, Deserialize, Default)]
struct UpdateCfg {
    url: String,
    /// Installer les nouvelles versions automatiquement (vérification toutes les 6 h).
    #[serde(default)]
    auto: bool,
}

/// Vérifie et installe automatiquement les mises à jour si l'option est active.
pub fn spawn_auto() {
    tokio::spawn(async {
        // Premier passage 10 min après le démarrage, puis toutes les 6 h.
        tokio::time::sleep(Duration::from_secs(600)).await;
        loop {
            let cfg = load();
            if cfg.auto && !cfg.url.is_empty() {
                match fetch_latest(&cfg.url).await {
                    Ok(l) if newer(&l.version, env!("CARGO_PKG_VERSION")) => {
                        // Même verrou que l'installation manuelle et l'envoi d'un binaire :
                        // si l'une d'elles est en cours, ce passage est sauté.
                        match crate::system::try_update_lock() {
                            Ok(guard) => {
                                tracing::warn!("mise à jour automatique vers {}", l.version);
                                if let Err(e) = download_and_install(&cfg.url, &l, guard).await {
                                    tracing::error!("mise à jour automatique impossible : {}", e.msg);
                                }
                            }
                            Err(_) => tracing::info!("mise à jour automatique reportée : une installation est déjà en cours"),
                        }
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("vérification des mises à jour : {}", e.msg),
                }
            }
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
}

#[derive(Deserialize, Serialize)]
struct Latest {
    version: String,
    file: String,
    sha256: String,
    #[serde(default)]
    notes: String,
    /// Signature ed25519 (base64) du binaire, par la clé de publication PrivaNAS.
    #[serde(default)]
    sig: String,
}

/// Clé publique de publication : seule une mise à jour signée par la clé privée correspondante
/// (gardée sur la machine de construction) est installée depuis un canal de mise à jour.
const UPDATE_PUBKEY: &str = "3g+bR1BBoceGUYilE9lSyiuTd7GGhZaKYlsUnecqSkU=";

/// Vérifie une signature ed25519 (base64) par la clé de publication (aussi utilisée pour
/// l'envoi manuel d'un binaire signé, voir system.rs).
pub(crate) fn verify_sig(data: &[u8], sig_b64: &str) -> bool {
    verify_sig_with(UPDATE_PUBKEY, data, sig_b64)
}

/// Vérification ed25519 stricte avec une clé publique donnée (base64) : séparée pour les tests.
fn verify_sig_with(pubkey_b64: &str, data: &[u8], sig_b64: &str) -> bool {
    use base64::Engine;
    let e = base64::engine::general_purpose::STANDARD;
    let (Ok(pk), Ok(sig)) = (e.decode(pubkey_b64.trim()), e.decode(sig_b64.trim())) else { return false };
    let (Ok(pk), Ok(sig)) = (<[u8; 32]>::try_from(pk.as_slice()), <[u8; 64]>::try_from(sig.as_slice())) else { return false };
    let Ok(vk) = ed25519_dalek::VerifyingKey::from_bytes(&pk) else { return false };
    vk.verify_strict(data, &ed25519_dalek::Signature::from_bytes(&sig)).is_ok()
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/system/updates", get(get_channel).post(set_channel))
        .route("/api/system/updates/check", post(check))
        .route("/api/system/updates/install", post(install))
        .route("/api/system/ssh-keys", get(list_keys).post(add_key).delete(remove_key))
}

fn load() -> UpdateCfg {
    exec::read_json(CONFIG).ok().flatten().unwrap_or_default()
}

fn valid_url(u: &str) -> bool {
    (u.starts_with("http://") || u.starts_with("https://"))
        && u.len() <= 300
        && u.chars().all(|c| c.is_ascii_graphic() && !"\"'`\\<>".contains(c))
}

/// Compare deux versions « a.b.c » numériquement.
///
/// Les zéros finaux sont ignorés (« 0.5.1.0 » = « 0.5.1 » : sinon la mise à jour automatique
/// réinstallerait la même version toutes les 6 h) ; seul le nombre en tête de chaque composant
/// compte (« 0.6.0-rc1 » = « 0.6.0 », jamais plus récent que la version finale installée).
fn newer(latest: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        let v = v.trim().trim_start_matches(['v', 'V']);
        // « 0.6.0-rc1+build » : on s'arrête au suffixe de préversion ou de construction.
        let core = v.split(['-', '+']).next().unwrap_or("");
        let mut n: Vec<u64> = core
            .split('.')
            .map(|x| {
                let digits: String = x.chars().take_while(|c| c.is_ascii_digit()).collect();
                digits.parse().unwrap_or(0)
            })
            .collect();
        while n.last() == Some(&0) {
            n.pop();
        }
        n
    };
    parse(latest) > parse(current)
}

fn client() -> Result<reqwest::Client, AppError> {
    Ok(reqwest::Client::builder().timeout(Duration::from_secs(300)).connect_timeout(Duration::from_secs(10)).build()?)
}

async fn fetch_latest(base: &str) -> Result<Latest, AppError> {
    let url = format!("{}/latest.json", base.trim_end_matches('/'));
    let r = client()?.get(&url).send().await.map_err(|e| bad(format!("Serveur de mise à jour injoignable : {e}")))?;
    if !r.status().is_success() {
        return Err(bad(format!("Le serveur de mise à jour a répondu {}", r.status())));
    }
    // Lecture plafonnée à 64 Kio : un canal malveillant ne peut pas épuiser la mémoire.
    let mut r = r;
    let mut body = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|e| bad(format!("latest.json : {e}")))? {
        body.extend_from_slice(&chunk);
        if body.len() > 64 * 1024 {
            return Err(bad("latest.json trop volumineux"));
        }
    }
    let l: Latest = serde_json::from_slice(&body).map_err(|_| bad("latest.json invalide"))?;
    let file_ok = !l.file.is_empty() && l.file.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    let sha_ok = l.sha256.len() == 64 && l.sha256.chars().all(|c| c.is_ascii_hexdigit());
    if !file_ok || !sha_ok {
        return Err(bad("latest.json invalide (fichier ou empreinte)"));
    }
    Ok(l)
}

async fn get_channel() -> ApiResult<Value> {
    let c = load();
    Ok(Json(json!({ "url": c.url, "auto": c.auto, "current": env!("CARGO_PKG_VERSION") })))
}

#[derive(Deserialize)]
struct ChannelReq {
    url: String,
    #[serde(default)]
    auto: bool,
}

async fn set_channel(State(s): State<AppState>, Json(r): Json<ChannelReq>) -> ApiResult<Value> {
    let url = r.url.trim().trim_end_matches('/').to_string();
    if !url.is_empty() && !valid_url(&url) {
        return Err(bad("Adresse invalide (http:// ou https://)"));
    }
    let _g = s.cfg_lock.lock().await;
    exec::write_json(CONFIG, &UpdateCfg { url, auto: r.auto })?;
    Ok(Json(json!({ "ok": true })))
}

async fn check() -> ApiResult<Value> {
    let cfg = load();
    if cfg.url.is_empty() {
        return Err(bad("Aucun serveur de mise à jour configuré"));
    }
    let l = fetch_latest(&cfg.url).await?;
    let current = env!("CARGO_PKG_VERSION");
    Ok(Json(json!({ "current": current, "latest": l.version, "available": newer(&l.version, current), "notes": l.notes })))
}

async fn install() -> ApiResult<Value> {
    // Verrou dédié aux mises à jour (et non cfg_lock : le téléchargement peut durer des
    // minutes sans bloquer la configuration), partagé avec la voie automatique et l'envoi.
    let guard = crate::system::try_update_lock()?;
    let cfg = load();
    if cfg.url.is_empty() {
        return Err(bad("Aucun serveur de mise à jour configuré"));
    }
    let l = fetch_latest(&cfg.url).await?;
    download_and_install(&cfg.url, &l, guard).await?;
    Ok(Json(json!({ "ok": true, "version": l.version })))
}

/// Télécharge le binaire annoncé, vérifie son SHA-256 puis l'installe (redémarre le service).
/// La garde du verrou de mise à jour est exigée et transmise à `install_binary`.
async fn download_and_install(base: &str, l: &Latest, guard: crate::system::UpdateGuard) -> Result<(), AppError> {
    let url = format!("{}/{}", base.trim_end_matches('/'), l.file);
    let mut r = client()?.get(&url).send().await.map_err(|e| bad(format!("Téléchargement impossible : {e}")))?;
    if !r.status().is_success() {
        return Err(bad(format!("Téléchargement refusé : {}", r.status())));
    }
    if r.content_length().unwrap_or(0) > MAX_BINARY {
        return Err(bad("Fichier de mise à jour trop gros"));
    }
    // La limite est aussi appliquée pendant la lecture : sans Content-Length (envoi « chunked »),
    // un serveur malveillant pourrait sinon remplir la mémoire du NAS.
    let mut data: Vec<u8> = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|e| bad(format!("Téléchargement interrompu : {e}")))? {
        if data.len() as u64 + chunk.len() as u64 > MAX_BINARY {
            return Err(bad("Fichier de mise à jour trop gros"));
        }
        data.extend_from_slice(&chunk);
    }
    let got: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if !got.eq_ignore_ascii_case(&l.sha256) {
        return Err(bad("Empreinte SHA-256 incorrecte : mise à jour refusée"));
    }
    if !verify_sig(&data, &l.sig) {
        return Err(bad("Signature de la mise à jour absente ou invalide : mise à jour refusée"));
    }
    // La version annoncée par latest.json n'est pas signée : on lit celle qui est gravée dans le
    // binaire signé. Un canal malveillant ne peut donc pas faire passer une ancienne version
    // signée (avec ses failles) pour une nouvelle.
    let Some(real) = embedded_version(&data) else {
        return Err(bad("Version du binaire illisible : mise à jour refusée"));
    };
    if real != l.version.trim().trim_start_matches(['v', 'V']) {
        return Err(bad(format!("Le binaire est la version {real}, pas {} : mise à jour refusée", l.version)));
    }
    if !newer(&real, env!("CARGO_PKG_VERSION")) {
        return Err(bad("Cette version n'est pas plus récente que celle installée"));
    }
    crate::system::install_binary(data, guard).await
}

/// Marqueur de version gravé dans chaque binaire (lu par `embedded_version`).
#[used]
static VERSION_MARK: &str = concat!("\0PRIVANAS-VERSION:", env!("CARGO_PKG_VERSION"), "\0");

/// Extrait la version gravée dans un binaire PrivaNAS. `None` si absente (binaire antérieur à
/// 0.5.6) ou ambiguë (plusieurs versions différentes).
fn embedded_version(bin: &[u8]) -> Option<String> {
    // L'aiguille est construite à l'exécution pour ne pas ajouter une 2e occurrence au binaire.
    let needle: Vec<u8> = ["\0PRIVANAS", "-VERSION:"].concat().into_bytes();
    let mut found: Option<String> = None;
    let mut i = 0;
    while let Some(p) = bin[i..].windows(needle.len()).position(|w| w == needle.as_slice()) {
        let start = i + p + needle.len();
        let end = bin[start..].iter().take(32).position(|&b| b == 0).map(|n| start + n);
        i = start;
        let Some(end) = end else { continue };
        let v = &bin[start..end];
        if v.is_empty() || !v.iter().all(|b| b.is_ascii_digit() || *b == b'.') {
            continue;
        }
        let v = String::from_utf8_lossy(v).into_owned();
        match &found {
            Some(f) if *f != v => return None,
            _ => found = Some(v),
        }
    }
    found
}

/* ---------- Clés SSH (root) ---------- */

fn read_keys() -> Vec<String> {
    exec::read_file(AUTH_KEYS).ok().flatten().unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
}

fn write_keys(keys: &[String]) -> Result<(), AppError> {
    // Les lignes de commentaire existantes sont conservées (en tête), seules les clés changent.
    let old = exec::read_file(AUTH_KEYS).ok().flatten().unwrap_or_default();
    let mut lines: Vec<String> = old.lines().filter(|l| l.trim_start().starts_with('#')).map(String::from).collect();
    lines.extend(keys.iter().cloned());
    let mut body = lines.join("\n");
    body.push('\n');
    exec::write_file(AUTH_KEYS, &body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let real = exec::path(AUTH_KEYS);
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600))?;
        if let Some(dir) = real.parent() {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn valid_key(k: &str) -> bool {
    let parts: Vec<&str> = k.split_whitespace().collect();
    let types = ["ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521", "sk-ssh-ed25519@openssh.com"];
    parts.len() >= 2
        && types.contains(&parts[0])
        && parts[1].len() >= 60
        && parts[1].chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c))
        && k.len() <= 2000
        && !k.contains(['\n', '\r'])
}

async fn list_keys() -> ApiResult<Value> {
    let out: Vec<Value> = read_keys()
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let p: Vec<&str> = k.split_whitespace().collect();
            let fp: String = Sha256::digest(p.get(1).unwrap_or(&"").as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
            json!({ "index": i, "type": p.first(), "comment": p.get(2..).map(|c| c.join(" ")).unwrap_or_default(), "fingerprint": fp })
        })
        .collect();
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
struct KeyReq {
    key: String,
}

async fn add_key(State(s): State<AppState>, Json(r): Json<KeyReq>) -> ApiResult<Value> {
    let key = r.key.trim().to_string();
    if !valid_key(&key) {
        return Err(bad("Clé publique SSH invalide (ex. « ssh-ed25519 AAAA… commentaire »)"));
    }
    let _g = s.cfg_lock.lock().await;
    let mut keys = read_keys();
    if keys.iter().any(|k| k.split_whitespace().nth(1) == key.split_whitespace().nth(1)) {
        return Err(bad("Cette clé est déjà autorisée"));
    }
    keys.push(key);
    write_keys(&keys)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct IndexQ {
    fingerprint: String,
}

async fn remove_key(State(s): State<AppState>, Query(q): Query<IndexQ>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let mut keys = read_keys();
    let before = keys.len();
    keys.retain(|k| {
        let fp: String = Sha256::digest(k.split_whitespace().nth(1).unwrap_or("").as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
        fp != q.fingerprint
    });
    if keys.len() == before {
        return Err(bad("Clé introuvable"));
    }
    write_keys(&keys)?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_keys() {
        assert!(newer("0.3.0", "0.2.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(valid_key("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl claude"));
        assert!(!valid_key("ssh-ed25519 short"));
        assert!(!valid_key("ssh-ed25519 AAAA\ncommand"));
    }

    #[test]
    fn embedded_version_cases() {
        assert_eq!(embedded_version(b"xx\0PRIVANAS-VERSION:0.5.6\0yy"), Some("0.5.6".into()));
        // Même version deux fois : OK ; deux versions différentes : ambigu.
        assert_eq!(embedded_version(b"\0PRIVANAS-VERSION:1.2\0..\0PRIVANAS-VERSION:1.2\0"), Some("1.2".into()));
        assert_eq!(embedded_version(b"\0PRIVANAS-VERSION:1.2\0..\0PRIVANAS-VERSION:1.3\0"), None);
        // Aiguille seule (sans version) ignorée, binaire ancien sans marqueur refusé.
        assert_eq!(embedded_version(b"\0PRIVANAS-VERSION:\0 \0PRIVANAS-VERSION:2.0\0"), Some("2.0".into()));
        assert_eq!(embedded_version(b"\0PRIVANAS-VERSION:2.0-evil\0"), None);
        assert_eq!(embedded_version(b"binaire sans marqueur"), None);
        assert_eq!(embedded_version(b"fin\0PRIVANAS-VERSION:9.9"), None);
        assert_eq!(VERSION_MARK.len() > 0, true);
    }

    #[test]
    fn newer_cases() {
        assert!(newer("v0.6.0", "0.5.9"));
        assert!(newer("1.0", "0.99.99"));
        assert!(newer("0.5.10", "0.5.9"));
        assert!(!newer("0.5.1", "0.5.2"));
        // Zéros finaux sans effet : pas de réinstallation en boucle de la même version.
        assert!(!newer("0.5.1.0", "0.5.1"));
        assert!(!newer("0.5.1", "0.5.1.0"));
        assert!(!newer("0.6", "0.6.0"));
        assert!(newer("0.5.1.1", "0.5.1"));
        // Préversion : jamais plus récente que la version finale du même numéro.
        assert!(!newer("0.6.0-rc1", "0.6.0"));
        assert!(newer("0.6.0-rc1", "0.5.1"));
        assert!(!newer("0.5.1+build7", "0.5.1"));
        // Texte invalide : vaut 0, donc jamais plus récent.
        assert!(!newer("", "0.0.1"));
        assert!(!newer("abc", "0.5.1"));
        // La version courante du paquet n'est pas plus récente qu'elle-même.
        assert!(!newer(env!("CARGO_PKG_VERSION"), env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn signature_with_test_key() {
        use base64::Engine;
        use ed25519_dalek::{Signer, SigningKey};
        let b64 = base64::engine::general_purpose::STANDARD;
        // Clé de test déterministe (jamais la clé de publication).
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk = b64.encode(sk.verifying_key().to_bytes());
        let data = b"binaire privanasd de test";
        let sig = b64.encode(sk.sign(data).to_bytes());

        assert!(verify_sig_with(&pk, data, &sig));
        assert!(verify_sig_with(&pk, data, &format!("  {sig}\n")), "espaces autour de la signature tolérés");
        // Données modifiées, signature d'autres données, autre clé : refus.
        assert!(!verify_sig_with(&pk, b"binaire privanasd de tesT", &sig));
        assert!(!verify_sig_with(&pk, data, &b64.encode(sk.sign(b"autre").to_bytes())));
        let other = b64.encode(SigningKey::from_bytes(&[8u8; 32]).verifying_key().to_bytes());
        assert!(!verify_sig_with(&other, data, &sig));
        // Signature absente, tronquée, ou pas du base64.
        assert!(!verify_sig_with(&pk, data, ""));
        assert!(!verify_sig_with(&pk, data, &sig[..sig.len() - 4]));
        assert!(!verify_sig_with(&pk, data, "pas du base64 !"));
        // Clé publique invalide.
        assert!(!verify_sig_with("", data, &sig));
        assert!(!verify_sig_with(&b64.encode([0u8; 31]), data, &sig));
        // Une signature faite avec la clé de test n'est pas acceptée par la clé de publication.
        assert!(!verify_sig(data, &sig));
    }

    #[test]
    fn publication_key_is_valid() {
        use base64::Engine;
        let pk = base64::engine::general_purpose::STANDARD.decode(UPDATE_PUBKEY).unwrap();
        let pk = <[u8; 32]>::try_from(pk.as_slice()).unwrap();
        assert!(ed25519_dalek::VerifyingKey::from_bytes(&pk).is_ok());
    }
}
