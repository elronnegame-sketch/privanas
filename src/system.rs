//! Informations système, nom d'hôte, fuseau horaire, mises à jour, redémarrage.

use axum::{extract::State, routing::{get, post}, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sysinfo::{Networks, System};

use crate::error::{bad, ApiResult};
use crate::{exec, AppState};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/system", get(info))
        .route("/api/system/hostname", post(set_hostname))
        .route("/api/system/timezone", post(set_timezone))
        .route("/api/system/update", post(update))
        .route("/api/system/reboot", post(reboot))
        .route("/api/system/shutdown", post(shutdown))
        .route(
            "/api/system/self-update",
            axum::routing::put(self_update).layer(axum::extract::DefaultBodyLimit::disable()),
        )
}

const BINARY: &str = "/usr/local/bin/privanasd";
/// Binaire précédent, conservé pour le retour arrière (automatique ou manuel).
const PREV_BINARY: &str = "/usr/local/bin/privanasd.prev";
/// Script de contrôle lancé 60 s après une installation : restaure `.prev` si le nouveau
/// binaire ne répond pas.
const CHECK_SCRIPT: &str = "/usr/local/lib/privanas/update-check.sh";
/// Unité systemd transitoire du contrôle (nom fixe : une nouvelle installation remplace
/// le contrôle encore en attente de la précédente).
const CHECK_UNIT: &str = "privanas-update-check";
/// Délai entre l'installation et le contrôle du nouveau binaire.
const CHECK_DELAY_SECS: u32 = 60;
/// Adresse d'écoute par défaut (voir main.rs / README, variable PRIVANAS_LISTEN).
const DEFAULT_LISTEN: &str = "0.0.0.0:8080";

/// Verrou dédié aux installations de binaire, partagé par toutes les voies (envoi manuel,
/// installation depuis le canal, mise à jour automatique toutes les 6 h). Il est indépendant
/// de `cfg_lock` : un téléchargement de plusieurs minutes ne bloque pas la configuration.
/// Le verrou est conservé jusqu'au redémarrage du service : aucune seconde installation ne
/// peut remplacer le binaire entre l'installation et le redémarrage.
pub static UPDATE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Garde du verrou de mise à jour, exigée par `install_binary`.
pub type UpdateGuard = tokio::sync::MutexGuard<'static, ()>;

/// Prend le verrou de mise à jour, ou échoue si une installation est déjà en cours.
pub fn try_update_lock() -> Result<UpdateGuard, crate::error::AppError> {
    UPDATE_LOCK.try_lock().map_err(|_| bad("Une mise à jour est déjà en cours"))
}

#[derive(Deserialize, Default)]
struct SelfUpdateQ {
    /// Signature ed25519 (base64) du binaire envoyé, facultative.
    #[serde(default)]
    sig: Option<String>,
}

/// Normalise une signature reçue dans l'URL : « + » devient une espace au décodage d'une
/// chaîne de requête, et l'alphabet base64 « URL » (-, _) est accepté.
/// Renvoie `None` si la signature est absente ou vide.
fn normalize_sig(sig: Option<&str>) -> Option<String> {
    let s = sig?.trim();
    if s.is_empty() {
        return None;
    }
    Some(
        s.chars()
            .map(|c| match c {
                ' ' | '-' => '+',
                '_' => '/',
                c => c,
            })
            .collect(),
    )
}

/// Qui a envoyé le binaire, pour le journal.
fn who_label(who: Option<&crate::auth::Identity>, via: Option<&crate::auth::AuthVia>, admin_name: Option<&str>) -> String {
    use crate::auth::{AuthVia, Identity};
    let name = match who {
        Some(Identity::User(u)) => format!("l'utilisateur {u}"),
        Some(Identity::Admin) | None => match admin_name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => n.to_string(),
            None => "l'administrateur".to_string(),
        },
    };
    match via {
        Some(AuthVia::Device(id)) => format!("{name} (appareil {id})"),
        _ => name,
    }
}

/// Nom du compte administrateur (lu dans auth.json, sans dépendre de auth.rs).
fn admin_name() -> Option<String> {
    #[derive(Deserialize)]
    struct A {
        username: String,
    }
    exec::read_json::<A>("/etc/privanas/auth.json").ok().flatten().map(|a| a.username)
}

/// Remplace le binaire privanasd par celui envoyé, puis redémarre le service.
///
/// Signature facultative : `PUT /api/system/self-update?sig=<base64>`. Si elle est fournie,
/// elle doit être valide (clé de publication PrivaNAS) ; sinon le binaire est accepté comme
/// avant, avec un avertissement dans le journal.
async fn self_update(
    axum::extract::Query(q): axum::extract::Query<SelfUpdateQ>,
    who: Option<axum::Extension<crate::auth::Identity>>,
    via: Option<axum::Extension<crate::auth::AuthVia>>,
    body: axum::body::Body,
) -> ApiResult<Value> {
    use futures_util::StreamExt;
    // Verrou pris avant la réception : inutile de recevoir 256 Mo pour les refuser ensuite.
    let guard = try_update_lock()?;
    let mut data: Vec<u8> = Vec::new();
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| anyhow::anyhow!("envoi interrompu : {e}"))?;
        if data.len() + chunk.len() > 256 * 1024 * 1024 {
            return Err(bad("Fichier trop gros pour être un binaire PrivaNAS"));
        }
        data.extend_from_slice(&chunk);
    }
    let size = data.len();
    let signed = match normalize_sig(q.sig.as_deref()) {
        Some(sig) if !crate::updates::verify_sig(&data, &sig) => {
            return Err(bad("Signature du binaire invalide : mise à jour refusée"));
        }
        Some(_) => true,
        None => false,
    };
    install_binary(data, guard).await?;
    if !signed {
        // Journalisé après les contrôles d'install_binary : un fichier refusé n'est pas « installé ».
        let label = who_label(who.as_ref().map(|e| &e.0), via.as_ref().map(|e| &e.0), admin_name().as_deref());
        tracing::warn!("binaire non signé installé par {label}");
    }
    Ok(Json(json!({ "ok": true, "size": size, "signed": signed })))
}

/// Adresse locale de /api/auth/status d'après l'adresse d'écoute (PRIVANAS_LISTEN).
/// Une écoute sur toutes les interfaces est contactée par la boucle locale.
fn status_url(listen: Option<&str>) -> String {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    let addr: SocketAddr = listen
        .and_then(|l| l.trim().parse().ok())
        .unwrap_or_else(|| DEFAULT_LISTEN.parse().expect("adresse par défaut valide"));
    let ip = match addr.ip() {
        IpAddr::V4(v) if v.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(v) if v.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    // SocketAddr s'affiche « 127.0.0.1:80 » ou « [::1]:80 » : rien à échapper pour le shell.
    format!("http://{}/api/auth/status", SocketAddr::new(ip, addr.port()))
}

/// Script de contrôle : si le service ne répond pas, restaure le binaire précédent.
/// Les chemins et l'URL viennent de constantes et de `status_url` (aucune donnée utilisateur).
fn check_script(url: &str, binary: &str, prev: &str) -> String {
    format!(
        r#"#!/bin/sh
# Généré par privanasd : contrôle après une mise à jour du binaire.
# Si {binary} ne répond pas sur {url}, restaure {prev}.
URL='{url}'
BIN='{binary}'
PREV='{prev}'
i=0
while [ $i -lt 3 ]; do
    if curl -fsS -o /dev/null -m 10 "$URL"; then
        logger -t privanas-update "nouveau binaire opérationnel"
        exit 0
    fi
    i=$((i + 1))
    sleep 5
done
if [ ! -s "$PREV" ]; then
    logger -t privanas-update "le nouveau binaire ne répond pas et aucun binaire précédent n'est disponible"
    exit 1
fi
logger -t privanas-update "le nouveau binaire ne répond pas : retour au binaire précédent"
cp -p "$PREV" "$BIN.rollback" && mv -f "$BIN.rollback" "$BIN" || exit 1
systemctl restart privanasd
exit 0
"#
    )
}

/// Programme le contrôle du nouveau binaire (unité systemd transitoire, 60 s après).
/// Au mieux : un échec est journalisé sans annuler la mise à jour. Rien en simulation.
async fn schedule_rollback_check() {
    if exec::dry_run() {
        tracing::info!("[simulation] contrôle après mise à jour non programmé");
        return;
    }
    let listen = std::env::var("PRIVANAS_LISTEN").ok();
    let script = check_script(&status_url(listen.as_deref()), BINARY, PREV_BINARY);
    if let Err(e) = exec::write_file(CHECK_SCRIPT, &script) {
        tracing::error!("contrôle après mise à jour impossible (script) : {e:#}");
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(exec::path(CHECK_SCRIPT), std::fs::Permissions::from_mode(0o700));
    }
    // Un contrôle encore en attente (installation précédente) est remplacé.
    let timer = format!("{CHECK_UNIT}.timer");
    let service = format!("{CHECK_UNIT}.service");
    let _ = exec::run("systemctl", &["stop", &timer, &service]).await;
    let _ = exec::run("systemctl", &["reset-failed", &timer, &service]).await;
    let delay = format!("--on-active={CHECK_DELAY_SECS}");
    let unit = format!("--unit={CHECK_UNIT}");
    match exec::run("systemd-run", &[&unit, &delay, "--timer-property=AccuracySec=1s", "/bin/sh", CHECK_SCRIPT]).await {
        Ok(o) if o.ok => tracing::info!("contrôle du nouveau binaire dans {CHECK_DELAY_SECS} s"),
        Ok(o) => tracing::error!("contrôle après mise à jour impossible : {}", o.stderr.trim()),
        Err(e) => tracing::error!("contrôle après mise à jour impossible : {e:#}"),
    }
}

/// Vérifie et installe un binaire privanasd, puis redémarre le service.
///
/// Exige la garde de `UPDATE_LOCK` (toutes les voies d'installation passent par ce verrou) ;
/// elle est gardée jusqu'au redémarrage. L'ancien binaire est conservé en `.prev` et un
/// contrôle restaure celui-ci si le nouveau ne répond pas dans les 60 s.
pub async fn install_binary(data: Vec<u8>, guard: UpdateGuard) -> Result<(), crate::error::AppError> {
    // Binaire Linux (ELF 64 bits) contenant bien PrivaNAS.
    let is_elf = data.len() > 1024 && data.starts_with(b"\x7fELF\x02");
    let has_marker = data.windows(16).any(|w| w == b"privanas_session");
    if !is_elf || !has_marker {
        return Err(bad("Ce fichier n'est pas un binaire privanasd pour Linux"));
    }
    let new_path = format!("{BINARY}.new");
    let real_new = exec::path(&new_path);
    if let Some(d) = real_new.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&real_new, &data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&real_new, std::fs::Permissions::from_mode(0o755))?;
    }
    // Conserve le binaire actuel pour le retour arrière (copie puis rename : jamais de
    // .prev à moitié écrit).
    let real_bin = exec::path(BINARY);
    if real_bin.is_file() {
        let real_prev = exec::path(PREV_BINARY);
        let tmp_prev = exec::path(&format!("{PREV_BINARY}.tmp"));
        let saved = std::fs::copy(&real_bin, &tmp_prev).and_then(|_| std::fs::rename(&tmp_prev, &real_prev));
        if let Err(e) = saved {
            let _ = std::fs::remove_file(&real_new);
            let _ = std::fs::remove_file(&tmp_prev);
            return Err(bad(format!("Impossible de conserver le binaire actuel ({e}) : mise à jour annulée")));
        }
    }
    // Sous Linux, remplacer un exécutable en cours d'exécution par rename est sûr.
    std::fs::rename(&real_new, &real_bin)?;
    schedule_rollback_check().await;
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let _ = exec::run("systemctl", &["restart", "privanasd"]).await;
        // Le processus est normalement arrêté avant d'arriver ici ; sinon (simulation, échec
        // du redémarrage), le verrou est rendu.
        drop(guard);
    });
    Ok(())
}

/// Annonce mDNS (Avahi) : application PrivaNAS + partage SMB visible dans le Finder.
pub fn ensure_avahi() {
    const FILE: &str = "/etc/avahi/services/privanas.service";
    const XML: &str = r#"<?xml version="1.0" standalone='no'?>
<!DOCTYPE service-group SYSTEM "avahi-service.dtd">
<service-group>
  <name replace-wildcards="yes">PrivaNAS %h</name>
  <service>
    <type>_privanas._tcp</type>
    <port>80</port>
  </service>
  <service>
    <type>_smb._tcp</type>
    <port>445</port>
  </service>
  <service>
    <type>_device-info._tcp</type>
    <port>0</port>
    <txt-record>model=RackMac</txt-record>
  </service>
</service-group>
"#;
    if exec::dry_run() || !std::path::Path::new("/etc/avahi/services").is_dir() {
        return;
    }
    if exec::read_file(FILE).ok().flatten().as_deref() == Some(XML) {
        return;
    }
    if exec::write_file(FILE, XML).is_ok() {
        tracing::info!("annonce mDNS installée ({FILE})");
    }
}

async fn info(State(s): State<AppState>) -> ApiResult<Value> {
    let (cpu, cpus, mem_total, mem_used, swap_total, swap_used) = {
        let mut sys = s.sys.lock().unwrap();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        (
            sys.global_cpu_usage(),
            sys.cpus().len(),
            sys.total_memory(),
            sys.used_memory(),
            sys.total_swap(),
            sys.used_swap(),
        )
    };
    let cpu_model = s.sys.lock().unwrap().cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
    let load = System::load_average();

    let networks = Networks::new_with_refreshed_list();
    let mut ifaces: Vec<Value> = networks
        .iter()
        .filter(|(name, _)| *name != "lo")
        .map(|(name, data)| {
            let ips: Vec<String> = data.ip_networks().iter().map(|n| format!("{}/{}", n.addr, n.prefix)).collect();
            json!({
                "name": name,
                "mac": data.mac_address().to_string(),
                "ips": ips,
                "rx": data.total_received(),
                "tx": data.total_transmitted(),
            })
        })
        .collect();
    ifaces.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));

    let timezone = exec::read_file("/etc/timezone").ok().flatten().map(|t| t.trim().to_string());

    Ok(Json(json!({
        "hostname": System::host_name().unwrap_or_default(),
        "os": System::long_os_version().unwrap_or_default(),
        "kernel": System::kernel_version().unwrap_or_default(),
        "uptime": System::uptime(),
        "load": [load.one, load.five, load.fifteen],
        "cpu": { "model": cpu_model, "count": cpus, "usage": cpu },
        "memory": { "total": mem_total, "used": mem_used },
        "swap": { "total": swap_total, "used": swap_used },
        "network": ifaces,
        "timezone": timezone,
        "version": env!("CARGO_PKG_VERSION"),
    })))
}

#[derive(Deserialize)]
struct Hostname {
    hostname: String,
}

async fn set_hostname(Json(h): Json<Hostname>) -> ApiResult<Value> {
    let name = h.hostname.trim();
    let valid = !name.is_empty()
        && name.len() <= 63
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !valid {
        return Err(bad("Nom d'hôte invalide (lettres, chiffres et -, 63 caractères max)"));
    }
    exec::check("hostnamectl", &["set-hostname", name]).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct Tz {
    timezone: String,
}

async fn set_timezone(Json(t): Json<Tz>) -> ApiResult<Value> {
    let tz = t.timezone.trim();
    let valid = !tz.is_empty()
        && !tz.contains("..")
        && tz.chars().all(|c| c.is_ascii_alphanumeric() || "/_-+".contains(c));
    if !valid {
        return Err(bad("Fuseau horaire invalide"));
    }
    exec::check("timedatectl", &["set-timezone", tz]).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn update(State(s): State<AppState>) -> ApiResult<Value> {
    if s.jobs.running("Mise à jour") {
        return Err(bad("Une mise à jour est déjà en cours"));
    }
    let script = "export DEBIAN_FRONTEND=noninteractive; apt-get update && apt-get -y \
                  -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold full-upgrade";
    let id = s.jobs.spawn("Mise à jour du système", "sh", vec!["-c".into(), script.into()]);
    Ok(Json(json!({ "job": id })))
}

async fn reboot() -> ApiResult<Value> {
    exec::check("systemctl", &["reboot"]).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn shutdown() -> ApiResult<Value> {
    exec::check("systemctl", &["poweroff"]).await?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{AuthVia, Identity};

    #[test]
    fn sig_normalization() {
        assert_eq!(normalize_sig(None), None);
        assert_eq!(normalize_sig(Some("")), None);
        assert_eq!(normalize_sig(Some("   ")), None);
        // « + » décodé en espace dans la chaîne de requête : rétabli.
        assert_eq!(normalize_sig(Some("ab cd/e=")).as_deref(), Some("ab+cd/e="));
        // Alphabet base64 URL accepté.
        assert_eq!(normalize_sig(Some("ab-cd_e=")).as_deref(), Some("ab+cd/e="));
        assert_eq!(normalize_sig(Some("  AbC+/=\n")).as_deref(), Some("AbC+/="));
    }

    #[test]
    fn signed_upload_roundtrip_with_query_encoding() {
        use base64::Engine;
        use ed25519_dalek::{Signer, SigningKey};
        let b64 = base64::engine::general_purpose::STANDARD;
        let sk = SigningKey::from_bytes(&[9u8; 32]);
        let sig = b64.encode(sk.sign(b"x").to_bytes());
        // Une signature mal transmise (+ → espace) redevient identique.
        let mangled = sig.replace('+', " ");
        assert_eq!(normalize_sig(Some(&mangled)).as_deref(), Some(sig.as_str()));
        // Signée par une autre clé que celle de publication : refusée.
        assert!(!crate::updates::verify_sig(b"x", &sig));
    }

    #[test]
    fn who_labels() {
        assert_eq!(who_label(Some(&Identity::Admin), Some(&AuthVia::Cookie), Some("admin1")), "admin1");
        assert_eq!(who_label(Some(&Identity::Admin), None, None), "l'administrateur");
        assert_eq!(who_label(None, None, Some("  ")), "l'administrateur");
        assert_eq!(
            who_label(Some(&Identity::Admin), Some(&AuthVia::Device("pc1".into())), Some("admin1")),
            "admin1 (appareil pc1)"
        );
        assert_eq!(who_label(Some(&Identity::User("bob".into())), None, Some("admin1")), "l'utilisateur bob");
    }

    #[test]
    fn status_urls() {
        assert_eq!(status_url(None), "http://127.0.0.1:8080/api/auth/status");
        assert_eq!(status_url(Some("0.0.0.0:80")), "http://127.0.0.1:80/api/auth/status");
        assert_eq!(status_url(Some("[::]:80")), "http://[::1]:80/api/auth/status");
        assert_eq!(status_url(Some("192.168.1.42:8081")), "http://192.168.1.42:8081/api/auth/status");
        assert_eq!(status_url(Some(" 127.0.0.1:3020 ")), "http://127.0.0.1:3020/api/auth/status");
        // Valeur invalide : adresse par défaut, jamais de texte arbitraire dans le script.
        assert_eq!(status_url(Some("x'; rm -rf /;'")), "http://127.0.0.1:8080/api/auth/status");
        assert_eq!(status_url(Some(":80")), "http://127.0.0.1:8080/api/auth/status");
    }

    #[test]
    fn check_script_content() {
        let s = check_script("http://127.0.0.1:80/api/auth/status", BINARY, PREV_BINARY);
        assert!(s.starts_with("#!/bin/sh\n"));
        assert!(s.contains("URL='http://127.0.0.1:80/api/auth/status'"));
        assert!(s.contains("BIN='/usr/local/bin/privanasd'"));
        assert!(s.contains("PREV='/usr/local/bin/privanasd.prev'"));
        assert!(s.contains("curl -fsS -o /dev/null -m 10 \"$URL\""));
        // Restauration atomique puis redémarrage, seulement si .prev existe.
        assert!(s.contains("[ ! -s \"$PREV\" ]"));
        assert!(s.contains("mv -f \"$BIN.rollback\" \"$BIN\""));
        assert!(s.contains("systemctl restart privanasd"));
        // Le succès sort avant toute restauration.
        assert!(s.find("exit 0").unwrap() < s.find("cp -p").unwrap());
    }

    #[test]
    fn update_lock_is_exclusive() {
        let g = try_update_lock().expect("verrou libre");
        assert!(try_update_lock().is_err(), "seconde installation refusée pendant la première");
        drop(g);
        assert!(try_update_lock().is_ok());
    }
}
