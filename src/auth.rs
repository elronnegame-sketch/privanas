//! Compte administrateur unique (hash Argon2) et sessions par cookie.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use argon2::password_hash::{rand_core::OsRng, SaltString};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{bad, ApiResult, AppError};
use crate::{exec, AppState};

const COOKIE: &str = "privanas_session";
const TTL: Duration = Duration::from_secs(12 * 3600);
const AUTH_PATH: &str = "/etc/privanas/auth.json";

#[derive(Default)]
pub struct Sessions(Mutex<HashMap<String, Instant>>);

impl Sessions {
    fn create(&self) -> String {
        let mut b = [0u8; 32];
        OsRng.fill_bytes(&mut b);
        let token: String = b.iter().map(|x| format!("{x:02x}")).collect();
        self.0.lock().unwrap().insert(token.clone(), Instant::now() + TTL);
        token
    }

    fn valid(&self, token: &str) -> bool {
        let mut m = self.0.lock().unwrap();
        let now = Instant::now();
        m.retain(|_, exp| *exp > now);
        match m.get_mut(token) {
            Some(exp) => {
                *exp = now + TTL;
                true
            }
            None => false,
        }
    }

    fn remove(&self, token: &str) {
        self.0.lock().unwrap().remove(token);
    }

    fn clear_except(&self, keep: &str) {
        self.0.lock().unwrap().retain(|t, _| t == keep);
    }
}

#[derive(Serialize, Deserialize)]
struct AuthFile {
    username: String,
    hash: String,
}

fn load() -> Option<AuthFile> {
    exec::read_json(AUTH_PATH).ok().flatten()
}

fn save(a: &AuthFile) -> anyhow::Result<()> {
    exec::write_json(AUTH_PATH, a)?;
    exec::chmod_private(AUTH_PATH)
}

pub fn hash(pw: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default()
        .hash_password(pw.as_bytes(), &salt)
        .map_err(|e| anyhow!("hash du mot de passe : {e}"))?
        .to_string())
}

pub fn verify(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

/// Au plus 2 calculs Argon2 simultanés (chacun réserve ~19 Mo) : une rafale de connexions
/// ne peut pas épuiser la mémoire ni bloquer les fils de tokio.
static ARGON: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// Exécute un calcul Argon2 (vérification ou hash) sous le sémaphore, hors de la boucle asynchrone.
pub async fn argon<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> anyhow::Result<R> {
    let _permit = ARGON.acquire().await.map_err(|e| anyhow!("sémaphore Argon2 : {e}"))?;
    tokio::task::spawn_blocking(f).await.map_err(|e| anyhow!("calcul Argon2 : {e}"))
}

/// Vérifie un mot de passe sous le sémaphore Argon2.
pub async fn verify_async(pw: &str, hash: &str) -> bool {
    let (pw, hash) = (pw.to_string(), hash.to_string());
    argon(move || verify(&pw, &hash)).await.unwrap_or(false)
}

/// Hash un mot de passe sous le sémaphore Argon2.
pub async fn hash_async(pw: &str) -> anyhow::Result<String> {
    let pw = pw.to_string();
    argon(move || hash(&pw)).await?
}

/// Fenêtre d'observation des échecs et durée du blocage.
const LIMIT_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Échecs tolérés pour un même nom d'utilisateur dans la fenêtre.
const LIMIT_PER_NAME: usize = 5;
/// Échecs tolérés tous noms confondus (contre l'essai d'une multitude de noms).
const LIMIT_GLOBAL: usize = 100;

#[derive(Default)]
struct LimiterState {
    /// Échecs récents par nom d'utilisateur, et fin du blocage éventuel.
    names: HashMap<String, (Vec<Instant>, Option<Instant>)>,
    global: Vec<Instant>,
    global_blocked: Option<Instant>,
    /// Tentatives en cours de vérification, par nom et au total.
    pending: HashMap<String, usize>,
    pending_total: usize,
}

/// Limiteur des tentatives de connexion (/api/auth/login et /api/devices/pair).
/// Par nom d'utilisateur : 5 échecs en 15 min → refus pendant 15 min.
/// Globalement : 100 échecs en 15 min → refus pendant 15 min (sessions et appareils déjà
/// ouverts ne sont pas concernés).
#[derive(Default)]
pub struct Limiter(Mutex<LimiterState>);

fn limiter_key(username: &str) -> String {
    username.trim().to_lowercase().chars().take(64).collect()
}

impl Limiter {
    /// `Err(secondes restantes)` si les tentatives sont actuellement refusées pour ce nom.
    pub fn check_at(&self, username: &str, now: Instant) -> Result<(), u64> {
        let mut st = self.0.lock().unwrap();
        if let Some(until) = st.global_blocked {
            if until > now {
                return Err((until - now).as_secs().max(1));
            }
            st.global_blocked = None;
        }
        if let Some((_, Some(until))) = st.names.get(&limiter_key(username)) {
            if *until > now {
                return Err((*until - now).as_secs().max(1));
            }
        }
        Ok(())
    }

    /// Enregistre un échec ; bloque le nom (ou tout) quand le seuil est atteint.
    pub fn fail_at(&self, username: &str, now: Instant) {
        let mut st = self.0.lock().unwrap();
        let recent = |t: &Instant| now.saturating_duration_since(*t) < LIMIT_WINDOW;
        // Ménage : oublie les noms sans échec récent ni blocage en cours (borne la mémoire).
        st.names.retain(|_, (fails, until)| {
            fails.retain(recent);
            !fails.is_empty() || until.is_some_and(|u| u > now)
        });
        let entry = st.names.entry(limiter_key(username)).or_default();
        if entry.1.is_some_and(|u| u <= now) {
            entry.1 = None;
        }
        entry.0.push(now);
        if entry.0.len() >= LIMIT_PER_NAME {
            entry.0.clear();
            entry.1 = Some(now + LIMIT_WINDOW);
        }
        st.global.retain(recent);
        st.global.push(now);
        if st.global.len() >= LIMIT_GLOBAL {
            st.global.clear();
            st.global_blocked = Some(now + LIMIT_WINDOW);
        }
    }

    /// Connexion réussie : remet à zéro le compteur de ce nom.
    pub fn success(&self, username: &str) {
        self.0.lock().unwrap().names.remove(&limiter_key(username));
    }

    pub fn check(&self, username: &str) -> Result<(), AppError> {
        self.check_at(username, Instant::now()).map_err(|secs| {
            AppError::new(
                StatusCode::TOO_MANY_REQUESTS,
                format!("Trop de tentatives échouées : réessaie dans {} min", secs.div_ceil(60)),
            )
        })
    }

    pub fn fail(&self, username: &str) {
        self.fail_at(username, Instant::now());
    }

    /// Commence une tentative : refusée si le nom est bloqué, ou si les échecs récents plus les
    /// tentatives encore en cours atteignent le seuil (sinon des requêtes envoyées en parallèle
    /// passeraient toutes le contrôle avant que le premier échec soit compté).
    pub fn begin(&'static self, username: &str) -> Result<Attempt, AppError> {
        self.check(username)?;
        let key = limiter_key(username);
        let now = Instant::now();
        let mut st = self.0.lock().unwrap();
        let recent = st
            .names
            .get(&key)
            .map(|(f, _)| f.iter().filter(|t| now.saturating_duration_since(**t) < LIMIT_WINDOW).count())
            .unwrap_or(0);
        let pending = st.pending.get(&key).copied().unwrap_or(0);
        if recent + pending >= LIMIT_PER_NAME || st.pending_total >= LIMIT_PER_NAME * 4 {
            return Err(AppError::new(StatusCode::TOO_MANY_REQUESTS, "Trop de tentatives en cours : réessaie dans un instant"));
        }
        *st.pending.entry(key.clone()).or_default() += 1;
        st.pending_total += 1;
        Ok(Attempt { limiter: self, key })
    }
}

/// Tentative en cours (voir `Limiter::begin`) : libérée à la fin du traitement.
pub struct Attempt {
    limiter: &'static Limiter,
    key: String,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        let mut st = self.limiter.0.lock().unwrap();
        st.pending_total = st.pending_total.saturating_sub(1);
        if let Some(n) = st.pending.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                st.pending.remove(&self.key);
            }
        }
    }
}

/// Limiteur partagé par la connexion web et le jumelage des appareils.
pub static LIMITER: std::sync::LazyLock<Limiter> = std::sync::LazyLock::new(Limiter::default);

#[cfg(test)]
mod limiter_tests {
    use super::*;

    #[test]
    fn blocks_after_five_failures() {
        let l = Limiter::default();
        let t0 = Instant::now();
        for i in 0..4 {
            l.fail_at("admin", t0 + Duration::from_secs(i));
            assert!(l.check_at("admin", t0 + Duration::from_secs(i)).is_ok());
        }
        l.fail_at("admin", t0 + Duration::from_secs(10));
        assert!(l.check_at("admin", t0 + Duration::from_secs(11)).is_err());
        // Insensible à la casse et aux espaces.
        assert!(l.check_at(" ADMIN ", t0 + Duration::from_secs(11)).is_err());
        // Un autre nom n'est pas concerné.
        assert!(l.check_at("alice", t0 + Duration::from_secs(11)).is_ok());
        // Débloqué après 15 min.
        assert!(l.check_at("admin", t0 + Duration::from_secs(10) + LIMIT_WINDOW - Duration::from_secs(1)).is_err());
        assert!(l.check_at("admin", t0 + Duration::from_secs(10) + LIMIT_WINDOW).is_ok());
    }

    #[test]
    fn old_failures_expire() {
        let l = Limiter::default();
        let t0 = Instant::now();
        for i in 0..4 {
            l.fail_at("bob", t0 + Duration::from_secs(i));
        }
        // Le 5e échec arrive après la fenêtre : les 4 premiers ne comptent plus.
        l.fail_at("bob", t0 + LIMIT_WINDOW + Duration::from_secs(10));
        assert!(l.check_at("bob", t0 + LIMIT_WINDOW + Duration::from_secs(11)).is_ok());
    }

    #[test]
    fn success_resets() {
        let l = Limiter::default();
        let t0 = Instant::now();
        for i in 0..4 {
            l.fail_at("carol", t0 + Duration::from_secs(i));
        }
        l.success("carol");
        l.fail_at("carol", t0 + Duration::from_secs(5));
        assert!(l.check_at("carol", t0 + Duration::from_secs(6)).is_ok());
    }

    #[test]
    fn global_limit() {
        let l = Limiter::default();
        let t0 = Instant::now();
        for i in 0..LIMIT_GLOBAL {
            assert!(l.check_at("x", t0).is_ok());
            l.fail_at(&format!("nom{i}"), t0 + Duration::from_millis(i as u64));
        }
        // Tous les noms sont refusés, même jamais essayés.
        assert!(l.check_at("jamais-vu", t0 + Duration::from_secs(1)).is_err());
        assert!(l.check_at("jamais-vu", t0 + Duration::from_secs(1) + LIMIT_WINDOW).is_ok());
    }
}

fn token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == COOKIE).then(|| v.to_string())
        })
        .next()
}

/// Longueur minimale d'un nouveau mot de passe admin. Un mot de passe existant de 8 caractères
/// (ancienne règle) reste accepté à la connexion ; seul un nouveau mot de passe doit faire 10.
const MIN_PASSWORD: usize = 10;

fn check_password_strength(pw: &str) -> Result<(), AppError> {
    if pw.chars().count() < MIN_PASSWORD {
        return Err(bad(format!("Le mot de passe doit faire au moins {MIN_PASSWORD} caractères")));
    }
    Ok(())
}

fn session_response(token: &str) -> Response {
    let cookie = format!("{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}", TTL.as_secs());
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

pub fn public_routes() -> Router<AppState> {
    Router::new()
        .route("/api/auth/status", get(status))
        .route("/api/auth/setup", post(setup))
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
}

pub fn protected_routes() -> Router<AppState> {
    Router::new().route("/api/auth/password", post(change_password))
}

/// Vérifie le compte administrateur (utilisé aussi pour jumeler un appareil).
pub async fn check_credentials(username: &str, password: &str) -> bool {
    match load() {
        Some(a) => {
            // Le hachage est toujours vérifié : un mauvais nom ne répond pas plus vite
            // (sinon le temps de réponse révélerait le nom de l'administrateur).
            let ok = verify_async(password, &a.hash).await;
            ok && a.username == username
        }
        None => false,
    }
}

/// Le nom d'hôte demandé est-il le NAS lui-même ? (contre le « DNS rebinding » : une page web
/// malveillante qui fait pointer son propre domaine vers l'IP du NAS ne doit pas être servie)
pub fn host_allowed(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    // Retire le port (« 192.168.1.42:80 », « [fe80::1]:80 »).
    let name = if let Some(rest) = h.strip_prefix('[') {
        rest.split(']').next().unwrap_or("").to_string()
    } else {
        h.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map(|(n, _)| n.to_string()).unwrap_or(h.clone())
    };
    if name.parse::<std::net::IpAddr>().is_ok() || name == "localhost" {
        return true;
    }
    let me = sysinfo::System::host_name().unwrap_or_default().to_ascii_lowercase();
    if !me.is_empty() && (name == me || name == format!("{me}.local") || name == format!("{me}.lan")) {
        return true;
    }
    // Noms supplémentaires (ex. nas.mondomaine.fr) : PRIVANAS_ALLOWED_HOSTS=nom1,nom2
    std::env::var("PRIVANAS_ALLOWED_HOSTS")
        .map(|v| v.split(',').any(|a| a.trim().eq_ignore_ascii_case(&name)))
        .unwrap_or(false)
}

#[cfg(test)]
mod host_tests {
    #[test]
    fn hosts() {
        assert!(super::host_allowed("192.168.1.42"));
        assert!(super::host_allowed("192.168.1.42:80"));
        assert!(super::host_allowed("[fe80::1]:80"));
        assert!(super::host_allowed("localhost:3020"));
        assert!(!super::host_allowed("evil.example.com"));
        assert!(!super::host_allowed("evil.example.com:80"));
    }
}

/// Middleware global : nom d'hôte autorisé, et requêtes qui modifient quelque chose
/// uniquement depuis l'interface elle-même (contre le CSRF).
pub async fn guard(req: Request, next: Next) -> Response {
    // HTTP/1.1 : en-tête Host. HTTP/2 (navigateurs en HTTPS) : pseudo-en-tête :authority,
    // que hyper place dans l'URI.
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(str::to_string)
        .or_else(|| req.uri().authority().map(|a| a.as_str().to_string()))
        .unwrap_or_default();
    if !host_allowed(&host) {
        return AppError::new(StatusCode::MISDIRECTED_REQUEST, "Nom d'hôte non autorisé : ouvre PrivaNAS par son adresse IP ou son nom").into_response();
    }
    let changes = !matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS);
    if changes {
        // Les navigateurs envoient Origin sur ces requêtes ; l'application PC/Mac n'en envoie pas.
        if let Some(o) = req.headers().get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
            if o != format!("http://{host}") && o != format!("https://{host}") {
                return AppError::new(StatusCode::FORBIDDEN, "Origine refusée").into_response();
            }
        }
    }
    next.run(req).await
}

/// Qui fait la requête : l'administrateur, ou un utilisateur NAS via l'application.
#[derive(Clone, Debug)]
pub enum Identity {
    Admin,
    User(String),
}

/// Comment la requête a été authentifiée (inséré dans les extensions par `require`).
#[derive(Clone, Debug)]
pub enum AuthVia {
    /// Session de l'interface web (cookie).
    Cookie,
    /// Jeton d'un appareil jumelé (identifiant de l'appareil).
    Device(String),
}

/// Chemin par lequel un appareil se retire lui-même (autorisé pour tous les rôles).
pub const DEVICE_SELF_PATH: &str = "/api/devices/self";

/// Middleware : session de l'interface web (admin), ou jeton d'appareil (application PC/Mac).
/// Un utilisateur NAS n'a accès qu'aux fichiers, jamais à l'administration.
pub async fn require(State(s): State<AppState>, mut req: Request, next: Next) -> Response {
    let mut who = None;
    if let Some(t) = token(req.headers()) {
        if s.sessions.valid(&t) {
            who = Some((Identity::Admin, AuthVia::Cookie));
        }
    }
    if who.is_none() {
        if let Some(t) = crate::devices::bearer(req.headers()) {
            who = s.devices.check(&t).map(|(w, id)| (w, AuthVia::Device(id)));
        }
    }
    let Some((who, via)) = who else {
        return AppError::new(StatusCode::UNAUTHORIZED, "Session expirée, reconnecte-toi").into_response();
    };
    let self_revoke = req.method() == axum::http::Method::DELETE && req.uri().path() == DEVICE_SELF_PATH;
    let files = req.uri().path() == "/api/files" || req.uri().path().starts_with("/api/files/");
    if matches!(who, Identity::User(_)) && !files && !self_revoke {
        return AppError::new(StatusCode::FORBIDDEN, "Réservé à l'administrateur").into_response();
    }
    // Un jeton d'appareil (même admin) ne sert qu'aux fichiers : l'application PC/Mac n'a besoin
    // de rien d'autre, et un jeton volé sur un PC ne doit pas mener à root (binaire non signé,
    // clé SSH, conteneurs, réseau…). L'administration passe par la session web.
    if matches!(via, AuthVia::Device(_)) && !files && !self_revoke {
        return AppError::new(StatusCode::FORBIDDEN, "Administration réservée à l'interface web").into_response();
    }
    req.extensions_mut().insert(who);
    req.extensions_mut().insert(via);
    next.run(req).await
}

async fn status(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<Value> {
    let auth = load();
    let logged_in = token(&headers).map(|t| s.sessions.valid(&t)).unwrap_or(false);
    Ok(Json(json!({
        "setup_required": auth.is_none(),
        "logged_in": logged_in,
        "username": if logged_in { auth.map(|a| a.username) } else { None },
        // Le nom de l'admin n'est donné qu'à une session connectée.
        "dry_run": exec::dry_run(),
        "version": env!("CARGO_PKG_VERSION"),
        // Utilisés par l'application PC/Mac pour reconnaître un NAS PrivaNAS sur le réseau.
        "product": "privanas",
        "hostname": sysinfo::System::host_name().unwrap_or_default(),
    })))
}

#[derive(Deserialize)]
struct Creds {
    username: String,
    password: String,
}

async fn setup(State(s): State<AppState>, Json(c): Json<Creds>) -> Result<Response, AppError> {
    let _g = s.cfg_lock.lock().await;
    if load().is_some() {
        return Err(bad("Le compte administrateur existe déjà"));
    }
    if !exec::is_simple_name(&c.username, 32) {
        return Err(bad("Nom d'utilisateur invalide (lettres, chiffres, _ et -)"));
    }
    check_password_strength(&c.password)?;
    save(&AuthFile { username: c.username, hash: hash_async(&c.password).await? })?;
    Ok(session_response(&s.sessions.create()))
}

async fn login(State(s): State<AppState>, Json(c): Json<Creds>) -> Result<Response, AppError> {
    let Some(a) = load() else {
        return Err(bad("Aucun compte administrateur : termine la configuration initiale"));
    };
    let _attempt = LIMITER.begin(&c.username)?;
    // Le hachage est toujours vérifié : un mauvais nom ne répond pas plus vite.
    let ok = verify_async(&c.password, &a.hash).await;
    if !ok || c.username != a.username {
        LIMITER.fail(&c.username);
        // Ralentit les attaques par force brute.
        tokio::time::sleep(Duration::from_secs(1)).await;
        return Err(AppError::new(StatusCode::UNAUTHORIZED, "Identifiants invalides"));
    }
    LIMITER.success(&c.username);
    Ok(session_response(&s.sessions.create()))
}

async fn logout(State(s): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(t) = token(&headers) {
        s.sessions.remove(&t);
    }
    let cookie = format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

#[derive(Deserialize)]
struct ChangePw {
    current: String,
    new: String,
}

async fn change_password(State(s): State<AppState>, headers: HeaderMap, Json(c): Json<ChangePw>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let mut a = load().ok_or_else(|| bad("Aucun compte administrateur"))?;
    if !verify_async(&c.current, &a.hash).await {
        return Err(bad("Mot de passe actuel incorrect"));
    }
    check_password_strength(&c.new)?;
    a.hash = hash_async(&c.new).await?;
    save(&a)?;
    // Déconnecte les autres sessions (toutes si la demande ne vient pas d'une session web).
    match token(&headers) {
        Some(t) => s.sessions.clear_except(&t),
        None => s.sessions.clear_except(""),
    }
    // Révoque les appareils jumelés avec le compte admin : ils devront se rejumeler.
    s.devices.forget_admin();
    Ok(Json(json!({ "ok": true })))
}
