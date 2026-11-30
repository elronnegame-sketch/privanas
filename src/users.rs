//! Utilisateurs NAS : comptes système sans shell, membres du groupe `nasusers`, avec mot de passe Samba.

use axum::{
    extract::{Path, State},
    routing::{delete, get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{bad, ApiResult};
use crate::{exec, AppState};

pub const GROUP: &str = "nasusers";
/// Dossiers personnels : /srv/pool/homes/<utilisateur>, privés (0700).
pub const HOMES: &str = "/srv/pool/homes";
const MOCK_USERS: &str = "/etc/privanas/mock-users.json";
/// Empreintes Argon2 des mots de passe, pour la connexion à l'application PC/Mac.
const PASSWORDS: &str = "/etc/privanas/user-passwords.json";

type Hashes = std::collections::BTreeMap<String, String>;

fn load_hashes() -> Hashes {
    exec::read_json(PASSWORDS).ok().flatten().unwrap_or_default()
}

async fn save_hash(user: &str, password: Option<&str>) -> anyhow::Result<()> {
    // Calcule l'empreinte avant de relire le fichier (le calcul peut attendre le sémaphore Argon2).
    let new_hash = match password {
        Some(p) => Some(crate::auth::hash_async(p).await?),
        None => None,
    };
    let mut h = load_hashes();
    match new_hash {
        Some(hash) => {
            h.insert(user.to_string(), hash);
        }
        None => {
            h.remove(user);
        }
    }
    exec::write_json(PASSWORDS, &h)?;
    exec::chmod_private(PASSWORDS)
}

/// L'utilisateur NAS a-t-il encore un mot de passe d'application (donc existe-t-il encore) ?
pub fn has_password(user: &str) -> bool {
    load_hashes().contains_key(user)
}

/// Vérifie le mot de passe d'un utilisateur NAS (connexion de l'application).
pub async fn check_user(user: &str, password: &str) -> bool {
    // Nom inconnu : on vérifie quand même un hachage factice, pour que le temps de réponse ne
    // révèle pas quels noms d'utilisateur existent.
    static DUMMY: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    match load_hashes().get(user).cloned() {
        Some(h) => crate::auth::verify_async(password, &h).await,
        None => {
            if let Ok(d) = DUMMY.get_or_try_init(|| crate::auth::hash_async("privanas-factice")).await {
                let _ = crate::auth::verify_async(password, d).await;
            }
            false
        }
    }
}

/// Crée le dossier personnel d'un utilisateur s'il manque (seulement si le pool existe).
pub async fn ensure_home(user: &str) -> anyhow::Result<()> {
    if crate::storage::load()?.data.is_empty() {
        return Ok(());
    }
    let dir = format!("{HOMES}/{user}");
    exec::mkdir(&dir)?;
    // Le dossier appartient à l'utilisateur, personne d'autre ne peut y entrer.
    let _ = exec::run("chown", &[&format!("{user}:"), &exec::path(&dir).to_string_lossy()]).await;
    let _ = exec::run("chmod", &["700", &exec::path(&dir).to_string_lossy()]).await;
    Ok(())
}
const RESERVED: &[&str] = &["root", "admin", "nobody", "daemon", "bin", "sys", "www-data", "privanas", "details", "homes"];

pub async fn list_users() -> anyhow::Result<Vec<String>> {
    if exec::dry_run() {
        return Ok(exec::read_json(MOCK_USERS)?.unwrap_or_default());
    }
    let o = exec::run("getent", &["group", GROUP]).await?;
    // Format : nasusers:x:1001:alice,bob
    let mut users: Vec<String> = o
        .stdout
        .trim()
        .rsplit(':')
        .next()
        .unwrap_or("")
        .split(',')
        .filter(|u| !u.is_empty())
        .map(String::from)
        .collect();
    users.sort();
    Ok(users)
}

fn valid_username(u: &str) -> bool {
    let mut chars = u.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c == '_')
        && u.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && !RESERVED.contains(&u)
}

/// Longueur minimale du mot de passe d'un utilisateur NAS.
const MIN_PASSWORD: usize = 10;

fn valid_password(p: &str) -> Result<(), crate::error::AppError> {
    if p.chars().count() < MIN_PASSWORD {
        return Err(bad(format!("Le mot de passe doit faire au moins {MIN_PASSWORD} caractères")));
    }
    if p.contains('\n') || p.contains('\r') {
        return Err(bad("Le mot de passe ne peut pas contenir de retour à la ligne"));
    }
    Ok(())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/users", get(list).post(create))
        .route("/api/users/{name}", delete(remove))
        .route("/api/users/{name}/password", post(password))
        .route("/api/users/details", get(details_route))
}

async fn details_route() -> ApiResult<Value> {
    Ok(Json(json!(details().await?)))
}

async fn list() -> ApiResult<Value> {
    Ok(Json(json!(list_users().await?)))
}

#[derive(Deserialize)]
struct NewUser {
    username: String,
    password: String,
}

async fn create(State(s): State<AppState>, Json(u): Json<NewUser>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    if !valid_username(&u.username) {
        return Err(bad("Nom invalide : minuscules, chiffres, _ et -, commence par une lettre"));
    }
    valid_password(&u.password)?;
    let mut users = list_users().await?;
    if users.contains(&u.username) {
        return Err(bad("Cet utilisateur existe déjà"));
    }
    if exec::dry_run() {
        users.push(u.username.clone());
        users.sort();
        exec::write_json(MOCK_USERS, &users)?;
    } else {
        exec::check(
            "useradd",
            &["--no-create-home", "--shell", "/usr/sbin/nologin", "--groups", GROUP, &u.username],
        )
        .await?;
        let pw = format!("{0}\n{0}\n", u.password);
        if let Err(e) = exec::check_stdin("smbpasswd", &["-a", "-s", &u.username], Some(&pw)).await {
            let _ = exec::run("userdel", &[&u.username]).await;
            return Err(e.into());
        }
    }
    save_hash(&u.username, Some(&u.password)).await?;
    ensure_home(&u.username).await?;
    // Écrit la section [homes] si c'est le premier utilisateur (ou une ancienne config).
    let _ = crate::shares::reapply().await;
    Ok(Json(json!({ "ok": true, "home": format!("{HOMES}/{}", u.username) })))
}

#[derive(Deserialize)]
struct NewPassword {
    password: String,
}

async fn password(State(s): State<AppState>, Path(name): Path<String>, Json(p): Json<NewPassword>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    valid_password(&p.password)?;
    if !list_users().await?.contains(&name) {
        return Err(bad("Utilisateur NAS introuvable"));
    }
    let pw = format!("{0}\n{0}\n", p.password);
    exec::check_stdin("smbpasswd", &["-s", &name], Some(&pw)).await?;
    save_hash(&name, Some(&p.password)).await?;
    // Révoque les appareils jumelés avec l'ancien mot de passe : ils devront se rejumeler.
    s.devices.forget_user(&name);
    ensure_home(&name).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn remove(State(s): State<AppState>, Path(name): Path<String>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let mut users = list_users().await?;
    if !users.contains(&name) {
        return Err(bad("Utilisateur NAS introuvable"));
    }
    if crate::shares::load()?.iter().any(|sh| sh.users.contains(&name)) {
        return Err(bad("Retire d'abord cet utilisateur des partages qui le citent"));
    }
    if exec::dry_run() {
        users.retain(|u| u != &name);
        exec::write_json(MOCK_USERS, &users)?;
    } else {
        let _ = exec::run("smbpasswd", &["-x", &name]).await;
        exec::check("userdel", &[&name]).await?;
    }
    save_hash(&name, None).await?;
    s.devices.forget_user(&name);
    // Le dossier personnel est conservé : l'admin le retrouve dans « Dossiers personnels ».
    Ok(Json(json!({ "ok": true, "kept_home": format!("{HOMES}/{name}") })))
}

/// Liste détaillée pour l'interface : accès application et dossier perso.
pub async fn details() -> anyhow::Result<Vec<Value>> {
    let h = load_hashes();
    Ok(list_users()
        .await?
        .into_iter()
        .map(|u| json!({ "name": u, "app_access": h.contains_key(&u), "home": format!("{HOMES}/{u}") }))
        .collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn usernames() {
        assert!(super::valid_username("alice"));
        assert!(super::valid_username("jean-luc_2"));
        assert!(!super::valid_username("Alice"));
        assert!(!super::valid_username("root"));
        assert!(!super::valid_username("1abc"));
        assert!(!super::valid_username("a b"));
    }
}
