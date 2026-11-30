//! HTTPS : certificat auto-signé généré au premier démarrage et écoute TLS (rustls, fournisseur ring).
//!
//! Le HTTP en clair reste servi en parallèle (application PC/Mac, intégration Proxmox) :
//! aucune redirection forcée, seulement un en-tête Strict-Transport-Security sur les réponses HTTPS.
//!
//! Fichiers : /etc/privanas/tls/cert.pem (chaîne PEM) et key.pem (clé privée, 0600).
//! Un fichier témoin `.autogen` mémorise l'empreinte du certificat généré par PrivaNAS :
//! - tant que cert.pem correspond à cette empreinte, le certificat est régénéré si le nom d'hôte
//!   ou les adresses IP changent, ou s'il approche de l'expiration ;
//! - si l'administrateur dépose ses propres cert.pem/key.pem, l'empreinte ne correspond plus et
//!   ses fichiers sont utilisés tels quels, jamais écrasés.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use axum::{
    extract::Request,
    http::{header, HeaderValue},
    middleware::Next,
    response::Response,
    Router,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// Marqueur inséré dans les extensions des requêtes arrivées en HTTPS
/// (ex. pour ajouter l'attribut `Secure` au cookie de session).
#[derive(Clone, Copy, Debug)]
pub struct Https;

const DIR: &str = "/etc/privanas/tls";
/// Durée de validité du certificat auto-signé (limite acceptée par Apple pour un certificat serveur).
const VALIDITY_DAYS: i64 = 825;
/// Régénère le certificat auto-signé quand il expire dans moins de 30 jours.
const RENEW_BEFORE_SECS: i64 = 30 * 86_400;

/// Adresse d'écoute HTTPS, ou None si désactivé.
/// PRIVANAS_TLS_LISTEN : défaut 0.0.0.0:443 sous Linux ; hors Linux (simulation), désactivé
/// sauf si la variable est définie. Valeur vide, « off », « 0 » ou « false » : désactivé.
pub fn listen_addr() -> Option<String> {
    match std::env::var("PRIVANAS_TLS_LISTEN") {
        Ok(v) => {
            let v = v.trim();
            if v.is_empty() || matches!(v.to_ascii_lowercase().as_str(), "off" | "0" | "false" | "no") {
                None
            } else {
                Some(v.to_string())
            }
        }
        Err(_) if cfg!(target_os = "linux") => Some("0.0.0.0:443".into()),
        Err(_) => None,
    }
}

/// Middleware des réponses HTTPS : marque la requête, ajoute HSTS, et l'attribut `Secure`
/// aux cookies posés (filet de sécurité si le gestionnaire ne l'a pas déjà mis).
pub async fn mark_https(mut req: Request, next: Next) -> Response {
    req.extensions_mut().insert(Https);
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    headers.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    let cookies: Vec<HeaderValue> = headers.get_all(header::SET_COOKIE).iter().cloned().collect();
    if cookies.iter().any(|c| !has_secure(c)) {
        headers.remove(header::SET_COOKIE);
        for c in cookies {
            let v = if has_secure(&c) {
                c
            } else {
                match c.to_str() {
                    Ok(s) => HeaderValue::from_str(&format!("{s}; Secure")).unwrap_or(c),
                    Err(_) => c,
                }
            };
            headers.append(header::SET_COOKIE, v);
        }
    }
    res
}

fn has_secure(c: &HeaderValue) -> bool {
    c.to_str()
        .map(|s| s.split(';').any(|p| p.trim().eq_ignore_ascii_case("secure")))
        .unwrap_or(true)
}

/// Prépare le certificat (génération si besoin) et construit l'accepteur TLS.
pub fn acceptor() -> Result<TlsAcceptor> {
    let dir = crate::exec::path(DIR);
    let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
    ensure_certificate(&dir, &cert, &key)?;

    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&cert)
        .with_context(|| format!("lecture de {}", cert.display()))?
        .collect::<Result<_, _>>()
        .with_context(|| format!("certificat PEM invalide : {}", cert.display()))?;
    if certs.is_empty() {
        bail!("aucun certificat dans {}", cert.display());
    }
    let key_der = PrivateKeyDer::from_pem_file(&key).with_context(|| format!("clé privée PEM invalide : {}", key.display()))?;
    warn_if_key_readable(&key);

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("versions TLS")?
        .with_no_client_auth()
        .with_single_cert(certs, key_der)
        .context("le certificat et la clé privée ne correspondent pas")?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

/// Boucle d'acceptation HTTPS (HTTP/1.1 et HTTP/2, WebSocket compris).
pub async fn serve(listener: TcpListener, acceptor: TlsAcceptor, app: Router) {
    loop {
        let (tcp, _peer) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("HTTPS : connexion refusée : {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let acceptor = acceptor.clone();
        let app = app.clone();
        tokio::spawn(async move {
            let tls = match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await {
                Ok(Ok(s)) => s,
                // Poignée de main échouée (certificat refusé par le client, scan de port…) : rien à signaler.
                _ => return,
            };
            let _ = Builder::new(TokioExecutor::new())
                .serve_connection_with_upgrades(TokioIo::new(tls), TowerToHyperService::new(app))
                .await;
        });
    }
}

// ---------------------------------------------------------------------------
// Certificat
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, PartialEq)]
struct AutoGen {
    /// Empreinte SHA-256 (hex) du cert.pem généré.
    cert_sha256: String,
    /// Noms et adresses inscrits dans le certificat.
    sans: Vec<String>,
    /// Fin de validité (secondes Unix).
    not_after: i64,
}

fn ensure_certificate(dir: &Path, cert: &Path, key: &Path) -> Result<()> {
    let marker_path = dir.join(".autogen");
    let sans = wanted_sans();
    let (has_cert, has_key) = (cert.exists(), key.exists());
    let marker: Option<AutoGen> = std::fs::read_to_string(&marker_path).ok().and_then(|s| serde_json::from_str(&s).ok());

    let regenerate = match (has_cert, has_key) {
        (false, false) => {
            tracing::info!("HTTPS : génération d'un certificat auto-signé dans {}", dir.display());
            true
        }
        (true, true) => match &marker {
            Some(m) if sha256_file(cert).as_deref() == Some(m.cert_sha256.as_str()) => {
                if m.sans != sans {
                    tracing::info!("HTTPS : nom d'hôte ou adresses IP modifiés, régénération du certificat auto-signé");
                    true
                } else if m.not_after - now_secs() < RENEW_BEFORE_SECS {
                    tracing::info!("HTTPS : certificat auto-signé bientôt expiré, régénération");
                    true
                } else {
                    false
                }
            }
            // Fichiers déposés par l'administrateur : utilisés tels quels.
            _ => {
                tracing::info!("HTTPS : utilisation du certificat fourni ({})", cert.display());
                false
            }
        },
        // Un seul des deux fichiers : déjà généré par nous (témoin présent) → on refait ; sinon on n'y touche pas.
        _ if marker.is_some() => true,
        _ => bail!(
            "{} et {} doivent être présents tous les deux (ou absents pour régénérer un certificat auto-signé)",
            cert.display(),
            key.display()
        ),
    };
    if regenerate {
        generate(dir, cert, key, &marker_path, sans)?;
    }
    Ok(())
}

fn generate(dir: &Path, cert: &Path, key: &Path, marker_path: &Path, sans: Vec<String>) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("création de {}", dir.display()))?;

    let mut params = rcgen::CertificateParams::new(sans.clone()).context("noms du certificat")?;
    let cn = sans.first().cloned().unwrap_or_else(|| "privanas".into());
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, cn);
    dn.push(rcgen::DnType::OrganizationName, "PrivaNAS");
    params.distinguished_name = dn;
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];

    let now = now_secs();
    let not_before = now - 86_400; // tolère une horloge client un peu en retard
    let not_after = now + VALIDITY_DAYS * 86_400;
    // Dates arrondies à minuit UTC.
    let (y, m, d) = civil_from_days(not_before.div_euclid(86_400));
    params.not_before = rcgen::date_time_ymd(y as i32, m as u8, d as u8);
    let (y, m, d) = civil_from_days(not_after.div_euclid(86_400));
    params.not_after = rcgen::date_time_ymd(y as i32, m as u8, d as u8);
    let mut serial = [0u8; 16];
    rand::Rng::fill(&mut rand::thread_rng(), &mut serial[..]);
    serial[0] &= 0x7f;
    params.serial_number = Some(rcgen::SerialNumber::from_slice(&serial));

    let key_pair = rcgen::KeyPair::generate().context("génération de la clé")?;
    let certificate = params.self_signed(&key_pair).context("signature du certificat")?;
    let cert_pem = certificate.pem();

    write_atomic(key, key_pair.serialize_pem().as_bytes(), true)?;
    write_atomic(cert, cert_pem.as_bytes(), false)?;
    let marker = AutoGen { cert_sha256: hex(&Sha256::digest(cert_pem.as_bytes())), sans: sans.clone(), not_after };
    write_atomic(marker_path, serde_json::to_string_pretty(&marker)?.as_bytes(), false)?;
    tracing::info!("HTTPS : certificat auto-signé créé pour {}", sans.join(", "));
    Ok(())
}

/// Noms et adresses à inscrire : nom d'hôte, nom.local, nom.lan, localhost,
/// noms de PRIVANAS_ALLOWED_HOSTS, puis les IP des interfaces (hors lien-local IPv6).
fn wanted_sans() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let push = |v: String, list: &mut Vec<String>| {
        if !v.is_empty() && !list.contains(&v) {
            list.push(v);
        }
    };
    let host = sysinfo::System::host_name().unwrap_or_default().trim().to_ascii_lowercase();
    // Nom court seulement (un FQDN donne aussi son premier label).
    if !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') {
        push(host.clone(), &mut names);
        let short = host.split('.').next().unwrap_or("").to_string();
        push(short.clone(), &mut names);
        push(format!("{short}.local"), &mut names);
        push(format!("{short}.lan"), &mut names);
    }
    push("localhost".into(), &mut names);
    if let Ok(extra) = std::env::var("PRIVANAS_ALLOWED_HOSTS") {
        for n in extra.split(',') {
            let n = n.trim().to_ascii_lowercase();
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '*') {
                push(n, &mut names);
            }
        }
    }

    let mut ips: Vec<IpAddr> = vec![IpAddr::from([127, 0, 0, 1]), IpAddr::from(std::net::Ipv6Addr::LOCALHOST)];
    let nets = sysinfo::Networks::new_with_refreshed_list();
    for (_, data) in nets.iter() {
        for n in data.ip_networks() {
            let ip = n.addr;
            let link_local_v6 = matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80);
            if !link_local_v6 && !ip.is_unspecified() && !ips.contains(&ip) {
                ips.push(ip);
            }
        }
    }
    ips.sort();
    // Le premier nom sert de CN : on garde l'ordre des noms, les IP triées ensuite.
    names.extend(ips.into_iter().map(|ip| ip.to_string()));
    names
}

fn write_atomic(path: &Path, data: &[u8], private: bool) -> Result<()> {
    use std::io::Write;
    let tmp: PathBuf = path.with_extension("privanas-tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(if private { 0o600 } else { 0o644 });
    }
    let _ = private;
    let mut f = opts.open(&tmp).with_context(|| format!("écriture de {}", tmp.display()))?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path).with_context(|| format!("écriture de {}", path.display()))?;
    Ok(())
}

fn warn_if_key_readable(_key: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(m) = std::fs::metadata(_key) {
            if m.permissions().mode() & 0o077 != 0 {
                tracing::warn!("HTTPS : {} est lisible par d'autres comptes que root (chmod 600 conseillé)", _key.display());
            }
        }
    }
}

fn sha256_file(p: &Path) -> Option<String> {
    std::fs::read(p).ok().map(|b| hex(&Sha256::digest(&b)))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Jours depuis 1970-01-01 → (année, mois, jour) (algorithme de H. Hinnant).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::civil_from_days(0), (1970, 1, 1));
        assert_eq!(super::civil_from_days(20_000), (2024, 10, 4));
        assert_eq!(super::civil_from_days(11_016), (2000, 2, 29));
    }
}
