//! Appareils (application PrivaNAS pour PC/Mac) : jumelage avec le compte admin,
//! puis accès par jeton `Authorization: Bearer …`. Seule l'empreinte SHA-256 du jeton est stockée.

use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    routing::{delete, get, post},
    Extension, Json, Router,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{bad, ApiResult, AppError};
use crate::{auth, exec, AppState};

const CONFIG: &str = "/etc/privanas/devices.json";

#[derive(Serialize, Deserialize, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    /// Compte NAS jumelé ; `None` = administrateur.
    #[serde(default)]
    pub user: Option<String>,
    token_hash: String,
    pub created: u64,
    pub last_seen: u64,
}

/// Cache mémoire des appareils (rechargé depuis le disque au premier accès).
#[derive(Default)]
pub struct Devices(Mutex<Option<Vec<Device>>>);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn sha(t: &str) -> String {
    Sha256::digest(t.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Devices {
    fn with<R>(&self, f: impl FnOnce(&mut Vec<Device>) -> R) -> R {
        let mut g = self.0.lock().unwrap();
        if g.is_none() {
            *g = Some(exec::read_json(CONFIG).ok().flatten().unwrap_or_default());
        }
        f(g.as_mut().unwrap())
    }

    fn persist(list: &[Device]) {
        if let Err(e) = exec::write_json(CONFIG, &list).and_then(|_| exec::chmod_private(CONFIG)) {
            tracing::error!("enregistrement des appareils : {e:#}");
        }
    }

    /// Vérifie un jeton d'appareil, renvoie son identité et son identifiant,
    /// et met à jour sa date de dernière visite.
    pub fn check(&self, token: &str) -> Option<(auth::Identity, String)> {
        let h = sha(token);
        self.with(|list| {
            let d = list.iter_mut().find(|d| d.token_hash == h)?;
            // Appareil d'un utilisateur NAS supprimé entre-temps (ou dont le mot de passe a été
            // retiré) : le jeton n'ouvre plus rien.
            if let Some(u) = &d.user {
                if !crate::users::has_password(u) {
                    return None;
                }
            }
            let who = match &d.user {
                None => auth::Identity::Admin,
                Some(u) => auth::Identity::User(u.clone()),
            };
            let id = d.id.clone();
            let t = now();
            // Évite d'écrire sur disque à chaque requête.
            if t.saturating_sub(d.last_seen) > 300 {
                d.last_seen = t;
                Self::persist(list);
            }
            Some((who, id))
        })
    }

    /// Retire les appareils qui vérifient `pred` ; renvoie le nombre d'appareils retirés.
    fn forget_where(&self, pred: impl Fn(&Device) -> bool) -> usize {
        self.with(|list| {
            let before = list.len();
            list.retain(|d| !pred(d));
            let removed = before - list.len();
            if removed > 0 {
                Self::persist(list);
            }
            removed
        })
    }

    /// Retire les appareils d'un utilisateur (supprimé, ou dont le mot de passe a changé).
    pub fn forget_user(&self, user: &str) {
        self.forget_where(|d| d.user.as_deref() == Some(user));
    }

    /// Retire tous les appareils jumelés avec le compte admin (changement de son mot de passe).
    pub fn forget_admin(&self) {
        self.forget_where(|d| d.user.is_none());
    }

    /// Retire un appareil par son identifiant ; `false` s'il n'existe pas.
    fn forget_id(&self, id: &str) -> bool {
        self.forget_where(|d| d.id == id) > 0
    }
}

pub fn bearer(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    v.strip_prefix("Bearer ").map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

pub fn public_routes() -> Router<AppState> {
    Router::new().route("/api/devices/pair", post(pair))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/devices", get(list))
        // Route fixe : prioritaire sur /api/devices/{id}, ouverte à tous les rôles (voir auth::require).
        .route(auth::DEVICE_SELF_PATH, delete(revoke_self))
        .route("/api/devices/{id}", delete(revoke))
}

#[derive(Deserialize)]
struct PairReq {
    username: String,
    password: String,
    name: String,
    #[serde(default)]
    platform: String,
}

async fn pair(State(s): State<AppState>, Json(r): Json<PairReq>) -> ApiResult<Value> {
    let _attempt = auth::LIMITER.begin(&r.username)?;
    let check = || async {
        if auth::check_credentials(&r.username, &r.password).await {
            Some(None)
        } else if crate::users::check_user(&r.username, &r.password).await {
            Some(Some(r.username.clone()))
        } else {
            None
        }
    };
    let Some(_) = check().await else {
        auth::LIMITER.fail(&r.username);
        tokio::time::sleep(Duration::from_secs(1)).await;
        return Err(AppError::new(StatusCode::UNAUTHORIZED, "Identifiants invalides"));
    };
    auth::LIMITER.success(&r.username);
    // Nouvelle vérification sous le verrou de configuration : un changement de mot de passe ou
    // une suppression d'utilisateur survenu pendant la vérification ne laisse pas d'appareil actif.
    let _cfg = s.cfg_lock.lock().await;
    let Some(user) = check().await else {
        return Err(AppError::new(StatusCode::UNAUTHORIZED, "Identifiants invalides"));
    };
    let clean = |s: &str, max: usize| -> String {
        s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
    };
    let name = clean(&r.name, 64);
    if name.is_empty() {
        return Err(bad("Nom d'appareil manquant"));
    }
    let token = random_hex(32);
    let dev = Device {
        id: random_hex(4),
        name,
        platform: clean(&r.platform, 32),
        user: user.clone(),
        token_hash: sha(&token),
        created: now(),
        last_seen: now(),
    };
    let id = dev.id.clone();
    s.devices.with(|list| {
        list.push(dev);
        Devices::persist(list);
    });
    Ok(Json(json!({
        "token": token,
        "device_id": id,
        "role": if user.is_some() { "user" } else { "admin" },
        "hostname": sysinfo::System::host_name().unwrap_or_default(),
    })))
}

async fn list(State(s): State<AppState>) -> ApiResult<Value> {
    let out: Vec<Value> = s.devices.with(|list| {
        list.iter()
            .map(|d| json!({ "id": d.id, "name": d.name, "platform": d.platform, "user": d.user.as_deref().unwrap_or("admin"),
                             "created": d.created, "last_seen": d.last_seen }))
            .collect()
    });
    Ok(Json(json!(out)))
}

async fn revoke(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Value> {
    if !s.devices.forget_id(&id) {
        return Err(bad("Appareil introuvable"));
    }
    Ok(Json(json!({ "ok": true })))
}

/// L'application se déjumelle elle-même : retire l'appareil du jeton Bearer de la requête.
async fn revoke_self(State(s): State<AppState>, Extension(via): Extension<auth::AuthVia>) -> ApiResult<Value> {
    let auth::AuthVia::Device(id) = via else {
        return Err(bad("Cette requête ne vient pas d'un appareil jumelé"));
    };
    if !s.devices.forget_id(&id) {
        return Err(bad("Appareil introuvable"));
    }
    Ok(Json(json!({ "ok": true })))
}
