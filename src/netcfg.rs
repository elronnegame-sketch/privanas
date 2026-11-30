//! Réseau du NAS : adresses (DHCP, IP fixes, IP publiques supplémentaires), passerelle, DNS, pare-feu.
//!
//! PrivaNAS devient le seul gestionnaire des interfaces qu'il configure (systemd-networkd) :
//! leurs lignes ifupdown sont retirées, ce qui supprime le double bail DHCP.
//!
//! Sécurité anti-coupure : avant chaque changement, l'ancienne configuration est sauvegardée et un
//! minuteur systemd la restaure au bout de 90 s (`privanasd net-rollback`), sauf si le changement est
//! confirmé depuis l'interface, éventuellement depuis la nouvelle adresse.

use std::net::{Ipv4Addr, Ipv6Addr};

use anyhow::Result;
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ctnet::{host_interfaces, parse_cidr};
use crate::error::{bad, ApiResult, AppError};
use crate::{exec, AppState};

const CONFIG: &str = "/etc/privanas/network.json";
const NETD_DIR: &str = "/etc/systemd/network";
const IFUPDOWN: &str = "/etc/network/interfaces";
const FIREWALL: &str = "/etc/privanas/firewall.nft";
const BACKUP_DIR: &str = "/etc/privanas/net-backup";
const ROLLBACK_UNIT: &str = "privanas-net-rollback";
pub const ROLLBACK_SECS: u64 = 90;
const PRIVATE_NETS: &[&str] = &["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"];
/// Toujours accepté : lien local (voisinage, DHCPv6, mDNS…), indispensable au fonctionnement d'IPv6.
const LINK_LOCAL6: &str = "fe80::/10";
/// Intervalle de surveillance des préfixes IPv6 du réseau local (ils peuvent changer chez certains FAI).
const LAN6_WATCH_SECS: u64 = 60;

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IfaceCfg {
    pub name: String,
    /// Adresse principale obtenue par DHCP.
    #[serde(default)]
    pub dhcp: bool,
    /// Adresses fixes au format CIDR (IP fixe, IP publique supplémentaire…).
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub gateway: String,
    #[serde(default)]
    pub dns: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Firewall {
    pub enabled: bool,
    /// Réseaux IPv4 de confiance (accès complet). Vide = réseaux privés standard.
    #[serde(default)]
    pub trusted: Vec<String>,
    /// Réseaux IPv6 de confiance (accès complet). Vide = préfixes ULA des interfaces réseau du NAS.
    /// fe80::/10 (lien local) est toujours accepté.
    #[serde(default)]
    pub trusted6: Vec<String>,
    /// Accepter aussi les préfixes IPv6 globaux des interfaces du NAS (les machines du réseau local
    /// qui ont une adresse IPv6 publique, attribuée par la box). Les préfixes sont relus à
    /// l'application, au démarrage et toutes les minutes. Activé par défaut.
    #[serde(default = "yes")]
    pub lan_ipv6: bool,
    /// Ports ouverts à tout Internet, ex. « 443/tcp », « 51820/udp ».
    #[serde(default)]
    pub public_ports: Vec<String>,
}

impl Default for Firewall {
    fn default() -> Self {
        Self { enabled: false, trusted: vec![], trusted6: vec![], lan_ipv6: true, public_ports: vec![] }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct NetPlan {
    #[serde(default)]
    pub interfaces: Vec<IfaceCfg>,
    #[serde(default)]
    pub firewall: Firewall,
}

pub fn load() -> NetPlan {
    exec::read_json(CONFIG).ok().flatten().unwrap_or_default()
}

/* ---------- Validation ---------- */

fn parse_port(p: &str) -> Option<(u16, &'static str)> {
    let (n, proto) = p.trim().split_once('/').unwrap_or((p.trim(), "tcp"));
    let n: u16 = n.parse().ok().filter(|n| *n > 0)?;
    match proto {
        "tcp" => Some((n, "tcp")),
        "udp" => Some((n, "udp")),
        _ => None,
    }
}

fn mask(p: u8) -> u32 {
    if p == 0 { 0 } else { u32::MAX << (32 - p) }
}

/// Réseau IPv6 au format CIDR (ex. 2a01:e0a::/64).
fn parse_cidr6(s: &str) -> Option<(Ipv6Addr, u8)> {
    let (ip, p) = s.trim().split_once('/')?;
    let ip: Ipv6Addr = ip.parse().ok()?;
    let p: u8 = p.parse().ok()?;
    (p <= 128).then_some((ip, p))
}

/// Préfixe réseau (adresse masquée) au format CIDR.
fn net6(ip: Ipv6Addr, p: u8) -> String {
    let m: u128 = if p == 0 { 0 } else { u128::MAX << (128 - u32::from(p.min(128))) };
    format!("{}/{p}", Ipv6Addr::from(u128::from(ip) & m))
}

/// Interfaces virtuelles (conteneurs, Docker, VPN) : leurs réseaux ne sont jamais le réseau local.
/// Sans cela, un pair VPN (Tailscale : fd7a:115c:a1e0::/48) ou un conteneur Docker recevrait
/// l'accès complet au NAS.
fn virtual_iface(n: &str) -> bool {
    ["veth", "docker", "br-", "tailscale", "wg", "tun", "tap", "zt", "vnet", "virbr", "lxc"].iter().any(|p| n.starts_with(p))
}

/// Préfixe ULA (fc00::/7) ?
fn is_ula(prefix: &str) -> bool {
    parse_cidr6(prefix).is_some_and(|(ip, _)| (ip.segments()[0] & 0xfe00) == 0xfc00)
}

/// Préfixes IPv6 globaux des interfaces du NAS, d'après `ip -j -6 addr show scope global`.
/// Les ponts internes (conteneurs, VM) sont déjà acceptés par interface ; les adresses /128
/// (DHCPv6 sans préfixe) ne disent rien du réseau local et sont ignorées.
pub fn lan6_prefixes(ip_json: &Value) -> Vec<String> {
    let mut out: Vec<String> = ip_json
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| {
            let n = i["ifname"].as_str().unwrap_or("");
            !n.is_empty() && n != "lo" && n != crate::ctnet::NAT_BRIDGE && n != "virbr0" && !virtual_iface(n)
        })
        .flat_map(|i| i["addr_info"].as_array().cloned().unwrap_or_default())
        .filter(|a| a["family"] == "inet6" && a["scope"] == "global")
        .filter_map(|a| {
            let ip: Ipv6Addr = a["local"].as_str()?.parse().ok()?;
            let p = u8::try_from(a["prefixlen"].as_u64()?).ok()?;
            ((16..=124).contains(&p) && !ip.is_loopback() && !ip.is_multicast()).then(|| net6(ip, p))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

async fn detect_lan6() -> Vec<String> {
    if exec::dry_run() {
        return vec![];
    }
    match exec::run("ip", &["-j", "-6", "addr", "show", "scope", "global"]).await {
        Ok(o) if o.ok => lan6_prefixes(&serde_json::from_str(&o.stdout).unwrap_or(Value::Null)),
        _ => vec![],
    }
}

pub fn validate(plan: &NetPlan) -> Result<(), AppError> {
    let known = host_interfaces();
    let mut seen = std::collections::HashSet::new();
    for i in &plan.interfaces {
        if !known.contains(&i.name) || !seen.insert(i.name.clone()) {
            return Err(bad(format!("Interface inconnue ou en double : {}", i.name)));
        }
        if !i.dhcp && i.addresses.is_empty() {
            return Err(bad(format!("{} : active le DHCP ou indique au moins une adresse", i.name)));
        }
        if i.addresses.len() > 16 {
            return Err(bad("16 adresses au plus par interface"));
        }
        let mut nets = Vec::new();
        for a in &i.addresses {
            let (ip, p) = parse_cidr(a).ok_or_else(|| bad(format!("Adresse invalide : {a} (format 203.0.113.10/24)")))?;
            if !(1..=32).contains(&p) || ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
                return Err(bad(format!("Adresse invalide : {a}")));
            }
            nets.push((ip, p));
        }
        if !i.gateway.trim().is_empty() {
            let gw: Ipv4Addr = i.gateway.trim().parse().map_err(|_| bad("Passerelle invalide"))?;
            // Avec le DHCP, la passerelle vient du serveur DHCP : une passerelle fixe doit être joignable.
            if !i.dhcp && !nets.iter().any(|(ip, p)| (u32::from(*ip) & mask(*p)) == (u32::from(gw) & mask(*p))) {
                return Err(bad(format!("{} : la passerelle doit être dans le réseau d'une des adresses", i.name)));
            }
        } else if !i.dhcp {
            return Err(bad(format!("{} : indique la passerelle (adresse de ta box ou de ton routeur)", i.name)));
        }
        if i.dns.len() > 3 || i.dns.iter().any(|d| d.parse::<Ipv4Addr>().is_err()) {
            return Err(bad("DNS invalides (3 adresses IPv4 au plus)"));
        }
    }
    if plan.firewall.trusted.len() > 64 || plan.firewall.trusted6.len() > 64 {
        return Err(bad("64 réseaux de confiance au plus"));
    }
    for t in &plan.firewall.trusted {
        parse_cidr(t).ok_or_else(|| bad(format!("Réseau de confiance invalide : {t}")))?;
    }
    for t in &plan.firewall.trusted6 {
        parse_cidr6(t).ok_or_else(|| bad(format!("Réseau IPv6 de confiance invalide : {t} (ex. 2a01:e0a:1:2::/64)")))?;
    }
    if plan.firewall.public_ports.len() > 64 {
        return Err(bad("64 ports publics au plus"));
    }
    for p in &plan.firewall.public_ports {
        parse_port(p).ok_or_else(|| bad(format!("Port invalide : {p} (ex. 443/tcp)")))?;
    }
    Ok(())
}

/* ---------- Génération ---------- */

pub fn networkd_file(i: &IfaceCfg) -> String {
    let mut c = format!(
        "# Généré par PrivaNAS — modifier depuis l'interface web (Système → Réseau).\n[Match]\nName={}\n\n[Network]\nDHCP={}\n",
        i.name,
        if i.dhcp { "ipv4" } else { "no" }
    );
    for a in &i.addresses {
        c.push_str(&format!("Address={}\n", a.trim()));
    }
    if !i.gateway.trim().is_empty() {
        c.push_str(&format!("Gateway={}\n", i.gateway.trim()));
    }
    for d in &i.dns {
        c.push_str(&format!("DNS={d}\n"));
    }
    c
}

/// Retire d'un fichier ifupdown les blocs qui gèrent les interfaces données (PrivaNAS prend la main).
///
/// - `iface X …` : la strophe entière est commentée, options comprises. ifupdown n'exige pas
///   l'indentation des options : une strophe se termine seulement au mot-clé de strophe suivant ;
/// - `auto X Y` / `allow-hotplug X Y` : seuls les noms gérés sont retirés (Y reste démarrée).
pub fn strip_ifupdown(content: &str, names: &[&str]) -> String {
    const MARK: &str = "# (géré par PrivaNAS)";
    let mut out = String::new();
    let mut skipping = false;
    for line in content.lines() {
        let t = line.trim_start();
        let words: Vec<&str> = t.split_whitespace().collect();
        let first = words.first().copied().unwrap_or("");
        let starts_stanza = matches!(first, "iface" | "auto" | "mapping" | "source" | "source-directory" | "rename" | "no-auto-down" | "no-scripts")
            || first.starts_with("allow-");
        if starts_stanza {
            skipping = false;
            let managed = |w: &&str| names.contains(w);
            if first == "iface" && words.get(1).is_some_and(managed) {
                skipping = true;
                out.push_str(&format!("{MARK} {line}\n"));
                continue;
            }
            if (first == "auto" || first.starts_with("allow-") || first == "no-auto-down" || first == "no-scripts")
                && words.iter().skip(1).any(managed)
            {
                out.push_str(&format!("{MARK} {line}\n"));
                let rest: Vec<&str> = words.iter().skip(1).filter(|w| !managed(w)).copied().collect();
                if !rest.is_empty() {
                    out.push_str(&format!("{first} {}\n", rest.join(" ")));
                }
                continue;
            }
        } else if skipping && !t.is_empty() && !t.starts_with('#') {
            out.push_str(&format!("{MARK} {line}\n"));
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Règles du pare-feu. `lan6` : préfixes IPv6 globaux des interfaces du NAS (voir [`lan6_prefixes`]),
/// pris en compte si `fw.lan_ipv6` est actif.
///
/// IPv6 : sont acceptés le lien local (fe80::/10, toujours), les réseaux `trusted6` (par défaut les
/// préfixes ULA du réseau local, hors VPN et Docker) et, avec `lan_ipv6`, le réseau local à adresses publiques. Tout l'ICMPv6 passe
/// (annonces de routeur, découverte de voisins : sans elles, plus d'IPv6), ainsi que les réponses
/// DHCPv6 (port client 546) et DHCPv4 (68).
pub fn firewall_rules(fw: &Firewall, lan6: &[String]) -> String {
    let mut c = String::from("table inet privanas_fw\ndelete table inet privanas_fw\n");
    if !fw.enabled {
        return c;
    }
    // Seules des valeurs analysées (et ramenées à l'adresse du réseau) sont écrites dans les règles.
    let v4_src: Vec<&str> = if fw.trusted.is_empty() { PRIVATE_NETS.to_vec() } else { fw.trusted.iter().map(String::as_str).collect() };
    let mut trusted: Vec<String> = v4_src
        .iter()
        .filter_map(|t| parse_cidr(t))
        .map(|(ip, p)| format!("{}/{p}", Ipv4Addr::from(u32::from(ip) & mask(p))))
        .collect();
    trusted.dedup();
    // Par défaut, seuls les préfixes ULA présents sur les interfaces réseau du NAS (et non tout
    // fc00::/7, qui couvre aussi les VPN et Docker) ; les préfixes publics avec `lan_ipv6`.
    let v6_src: Vec<&str> = if fw.trusted6.is_empty() {
        lan6.iter().map(String::as_str).filter(|p| is_ula(p)).collect()
    } else {
        fw.trusted6.iter().map(String::as_str).collect()
    };
    let mut trusted6: Vec<String> = vec![LINK_LOCAL6.to_string()];
    let lan: Vec<&str> = if fw.lan_ipv6 { lan6.iter().map(String::as_str).filter(|p| !is_ula(p)).collect() } else { vec![] };
    for t in v6_src.iter().copied().chain(lan.iter().copied()) {
        if let Some((ip, p)) = parse_cidr6(t) {
            let n = net6(ip, p);
            if !trusted6.contains(&n) {
                trusted6.push(n);
            }
        }
    }
    c.push_str("table inet privanas_fw {\n\tchain input {\n\t\ttype filter hook input priority 0; policy drop;\n");
    c.push_str("\t\tiif lo accept\n\t\tct state established,related accept\n\t\tct state invalid drop\n");
    // Réseaux internes des conteneurs et des VM : seulement le DHCP et le DNS fournis par le NAS.
    // Un conteneur compromis n'atteint ni l'interface d'administration, ni SSH, ni les partages.
    c.push_str("\t\tiifname { \"lxcbr0\", \"virbr0\" } udp dport { 53, 67, 547 } accept\n");
    c.push_str("\t\tiifname { \"lxcbr0\", \"virbr0\" } tcp dport 53 accept\n");
    // « meta l4proto » et non « ip6 nexthdr » : reste vrai si le paquet porte des en-têtes d'extension.
    c.push_str("\t\tip protocol icmp accept\n\t\tmeta l4proto ipv6-icmp accept\n");
    c.push_str("\t\tudp dport { 68, 546 } accept\n");
    if !trusted.is_empty() {
        c.push_str(&format!("\t\tip saddr {{ {} }} accept\n", trusted.join(", ")));
    }
    c.push_str(&format!("\t\tip6 saddr {{ {} }} accept\n", trusted6.join(", ")));
    let tcp: Vec<String> = fw.public_ports.iter().filter_map(|p| parse_port(p)).filter(|p| p.1 == "tcp").map(|p| p.0.to_string()).collect();
    let udp: Vec<String> = fw.public_ports.iter().filter_map(|p| parse_port(p)).filter(|p| p.1 == "udp").map(|p| p.0.to_string()).collect();
    if !tcp.is_empty() {
        c.push_str(&format!("\t\ttcp dport {{ {} }} accept\n", tcp.join(", ")));
    }
    if !udp.is_empty() {
        c.push_str(&format!("\t\tudp dport {{ {} }} accept\n", udp.join(", ")));
    }
    c.push_str("\t}\n}\n");
    c
}

/* ---------- Application et retour arrière ---------- */

fn managed_file(name: &str) -> String {
    format!("{NETD_DIR}/10-privanas-{name}.network")
}

/// Fichiers touchés par un changement : sauvegardés avant, restaurés au retour arrière.
fn touched_files(plan: &NetPlan, old: &NetPlan) -> Vec<String> {
    let mut f: Vec<String> = plan.interfaces.iter().chain(old.interfaces.iter()).map(|i| managed_file(&i.name)).collect();
    f.extend([IFUPDOWN.to_string(), FIREWALL.to_string(), CONFIG.to_string()]);
    f.sort();
    f.dedup();
    f
}

fn backup(files: &[String]) -> Result<()> {
    let dir = exec::path(BACKUP_DIR);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let mut manifest = Vec::new();
    for (n, f) in files.iter().enumerate() {
        let src = exec::path(f);
        let existed = src.exists();
        if existed {
            std::fs::copy(&src, dir.join(n.to_string()))?;
        }
        manifest.push(json!({ "path": f, "existed": existed, "slot": n }));
    }
    std::fs::write(dir.join("manifest.json"), serde_json::to_vec_pretty(&manifest)?)?;
    Ok(())
}

async fn reload(names: &[String], restart_ifupdown: bool) {
    let _ = exec::run("networkctl", &["reload"]).await;
    for n in names {
        let _ = exec::run("networkctl", &["reconfigure", n]).await;
    }
    if restart_ifupdown {
        let _ = exec::run("systemctl", &["restart", "networking"]).await;
    }
    let file = exec::path(FIREWALL).to_string_lossy().into_owned();
    if exec::path(FIREWALL).exists() {
        let _ = exec::run("nft", &["-f", &file]).await;
    }
}

/// Restaure la sauvegarde (appelé par le minuteur systemd ou depuis l'interface).
pub async fn rollback() -> Result<String> {
    let dir = exec::path(BACKUP_DIR);
    let manifest: Vec<Value> = serde_json::from_slice(&std::fs::read(dir.join("manifest.json"))?)?;
    let mut ifaces = Vec::new();
    for m in &manifest {
        let path = m["path"].as_str().unwrap_or_default();
        let real = exec::path(path);
        if m["existed"].as_bool() == Some(true) {
            std::fs::copy(dir.join(m["slot"].as_u64().unwrap_or(0).to_string()), &real)?;
        } else if real.exists() {
            std::fs::remove_file(&real)?;
        }
        if let Some(n) = path.strip_prefix(&format!("{NETD_DIR}/10-privanas-")).and_then(|s| s.strip_suffix(".network")) {
            ifaces.push(n.to_string());
        }
    }
    // Sans pare-feu sauvegardé, on retire nos règles.
    if !exec::path(FIREWALL).exists() {
        let _ = exec::run_stdin("nft", &["-f", "-"], Some("table inet privanas_fw\ndelete table inet privanas_fw\n")).await;
    }
    reload(&ifaces, true).await;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(format!("configuration réseau restaurée ({} interface(s))", ifaces.len()))
}

async fn schedule_rollback() -> Result<()> {
    let _ = exec::run("systemctl", &["stop", &format!("{ROLLBACK_UNIT}.timer")]).await;
    let _ = exec::run("systemctl", &["reset-failed", &format!("{ROLLBACK_UNIT}.service")]).await;
    exec::check(
        "systemd-run",
        &[
            &format!("--unit={ROLLBACK_UNIT}"),
            &format!("--on-active={ROLLBACK_SECS}"),
            "--timer-property=AccuracySec=1s",
            "/usr/local/bin/privanasd",
            "net-rollback",
        ],
    )
    .await?;
    Ok(())
}

fn pending() -> bool {
    exec::path(BACKUP_DIR).join("manifest.json").exists()
}

/// Applique le pare-feu enregistré (au démarrage de PrivaNAS).
///
/// Puis surveille les préfixes IPv6 du réseau local (annonces de routeur reçues après le démarrage,
/// préfixe changé par le FAI) et régénère les règles quand ils changent.
pub async fn apply_firewall_at_boot() {
    let plan = load();
    let mut lan6 = detect_lan6().await;
    if plan.firewall.enabled {
        write_and_load_firewall(&plan.firewall, &lan6).await;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(LAN6_WATCH_SECS)).await;
            let plan = load();
            // Un changement en attente de confirmation garde ses propres règles jusqu'à la décision.
            if !plan.firewall.enabled || !plan.firewall.lan_ipv6 || pending() {
                continue;
            }
            let now = detect_lan6().await;
            if now != lan6 {
                tracing::info!("pare-feu : préfixes IPv6 du réseau local {:?} → {:?}", lan6, now);
                write_and_load_firewall(&plan.firewall, &now).await;
                lan6 = now;
            }
        }
    });
}

async fn write_and_load_firewall(fw: &Firewall, lan6: &[String]) {
    if let Err(e) = exec::write_file(FIREWALL, &firewall_rules(fw, lan6)) {
        tracing::warn!("pare-feu : écriture des règles impossible : {e:#}");
        return;
    }
    let file = exec::path(FIREWALL).to_string_lossy().into_owned();
    if let Err(e) = exec::check("nft", &["-f", &file]).await {
        tracing::warn!("pare-feu : {e:#}");
    }
}

/* ---------- API ---------- */

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/network", get(status))
        .route("/api/network/apply", post(apply))
        .route("/api/network/confirm", post(confirm))
        .route("/api/network/rollback", post(rollback_now))
}

async fn status() -> ApiResult<Value> {
    let live = if exec::dry_run() {
        json!([{ "ifname": "eno1", "addr_info": [{ "family": "inet", "local": "192.168.1.42", "prefixlen": 24 }] }])
    } else {
        let o = exec::run("ip", &["-j", "-4", "addr"]).await?;
        serde_json::from_str(&o.stdout).unwrap_or(Value::Null)
    };
    let routes = if exec::dry_run() {
        json!([{ "dst": "default", "gateway": "192.168.1.254", "dev": "eno1" }])
    } else {
        let o = exec::run("ip", &["-j", "-4", "route"]).await?;
        serde_json::from_str(&o.stdout).unwrap_or(Value::Null)
    };
    let current: Vec<Value> = live
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["ifname"] != "lo")
        .map(|i| {
            let addrs: Vec<String> = i["addr_info"].as_array().into_iter().flatten()
                .filter(|a| a["family"] == "inet")
                .map(|a| format!("{}/{}", a["local"].as_str().unwrap_or(""), a["prefixlen"]))
                .collect();
            json!({ "name": i["ifname"], "addresses": addrs })
        })
        .collect();
    let gateway = routes.as_array().into_iter().flatten().find(|r| r["dst"] == "default").map(|r| json!({ "via": r["gateway"], "dev": r["dev"] }));
    let ifupdown = exec::read_file(IFUPDOWN).ok().flatten().unwrap_or_default();
    let lan6 = detect_lan6().await;
    Ok(Json(json!({
        "plan": load(),
        "interfaces": host_interfaces(),
        "current": current,
        "default_route": gateway,
        "pending_confirm": pending(),
        "rollback_secs": ROLLBACK_SECS,
        "ifupdown_active": ifupdown.lines().any(|l| l.trim_start().starts_with("iface ") && !l.contains("inet loopback")),
        "private_nets": PRIVATE_NETS,
        "link_local6": LINK_LOCAL6,
        "private_nets6": lan6.iter().filter(|p| is_ula(p)).collect::<Vec<_>>(),
        "lan6_prefixes": lan6,
    })))
}

async fn apply(State(s): State<AppState>, Json(plan): Json<NetPlan>) -> ApiResult<Value> {
    validate(&plan)?;
    let _g = s.cfg_lock.lock().await;
    if pending() {
        return Err(bad("Un changement réseau attend déjà ta confirmation : confirme-le ou annule-le d'abord"));
    }
    let old = load();
    let files = touched_files(&plan, &old);
    backup(&files)?;

    // 1. Fichiers networkd des interfaces gérées (et suppression de ceux qui ne le sont plus).
    for o in &old.interfaces {
        if !plan.interfaces.iter().any(|i| i.name == o.name) {
            let p = exec::path(&managed_file(&o.name));
            if p.exists() {
                std::fs::remove_file(p)?;
            }
        }
    }
    for i in &plan.interfaces {
        exec::write_file(&managed_file(&i.name), &networkd_file(i))?;
    }
    // 2. ifupdown ne doit plus toucher ces interfaces (sinon double bail DHCP).
    let names: Vec<&str> = plan.interfaces.iter().map(|i| i.name.as_str()).collect();
    let ifupdown = exec::read_file(IFUPDOWN)?.unwrap_or_default();
    let stripped = strip_ifupdown(&ifupdown, &names);
    let ifupdown_changed = stripped != ifupdown;
    if ifupdown_changed {
        // Libère proprement les baux obtenus par ifupdown/dhcpcd avant de retirer ses blocs.
        for n in &names {
            let _ = exec::run("ifdown", &["--force", n]).await;
        }
        exec::write_file(IFUPDOWN, &stripped)?;
    }
    // 3. Pare-feu.
    exec::write_file(FIREWALL, &firewall_rules(&plan.firewall, &detect_lan6().await))?;
    exec::write_json(CONFIG, &plan)?;

    // 4. Minuteur de retour arrière, puis application.
    schedule_rollback().await?;
    let names_owned: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    reload(&names_owned, false).await;
    Ok(Json(json!({ "ok": true, "rollback_in": ROLLBACK_SECS })))
}

async fn confirm(State(s): State<AppState>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    if !pending() {
        return Err(bad("Aucun changement en attente"));
    }
    let _ = exec::run("systemctl", &["stop", &format!("{ROLLBACK_UNIT}.timer")]).await;
    std::fs::remove_dir_all(exec::path(BACKUP_DIR))?;
    Ok(Json(json!({ "ok": true })))
}

async fn rollback_now(State(s): State<AppState>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    if !pending() {
        return Err(bad("Aucun changement à annuler"));
    }
    let _ = exec::run("systemctl", &["stop", &format!("{ROLLBACK_UNIT}.timer")]).await;
    let msg = rollback().await?;
    Ok(Json(json!({ "ok": true, "message": msg })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ifupdown_strip() {
        let src = "source /etc/network/interfaces.d/*\nauto lo\niface lo inet loopback\nallow-hotplug eno1\niface eno1 inet dhcp\niface eno1 inet6 auto\n\nauto eth1\niface eth1 inet dhcp\n";
        let out = strip_ifupdown(src, &["eno1"]);
        assert!(out.contains("iface lo inet loopback"));
        assert!(out.contains("# (géré par PrivaNAS) allow-hotplug eno1"));
        assert!(out.contains("# (géré par PrivaNAS) iface eno1 inet dhcp"));
        assert!(out.contains("\nauto eth1\niface eth1 inet dhcp"));
        assert!(!out.lines().any(|l| l.starts_with("iface eno1")));
    }

    #[test]
    fn ifupdown_strip_unindented_and_multi() {
        // Options non indentées (permis par ifupdown) : elles appartiennent à la strophe et doivent
        // partir avec elle, sinon ifupdown échoue sur une option « orpheline ».
        let src = "auto lo eno1 eth1\niface eno1 inet static\naddress 192.168.1.42/24\ngateway 192.168.1.254\n# commentaire\niface eth1 inet dhcp\n";
        let out = strip_ifupdown(src, &["eno1"]);
        assert!(out.contains("# (géré par PrivaNAS) address 192.168.1.42/24"));
        assert!(out.contains("# (géré par PrivaNAS) gateway 192.168.1.254"));
        assert!(!out.lines().any(|l| l.starts_with("address") || l.starts_with("gateway")));
        // « auto lo eno1 eth1 » : lo et eth1 restent démarrées.
        assert!(out.lines().any(|l| l == "auto lo eth1"));
        assert!(out.contains("\niface eth1 inet dhcp\n"));
        assert!(out.contains("# commentaire"));
        // Sans interface gérée, rien ne change.
        assert_eq!(strip_ifupdown(src, &[]), src);
        // Un nom qui ne fait que commencer pareil n'est pas concerné.
        assert_eq!(strip_ifupdown("auto eno10\niface eno10 inet dhcp\n", &["eno1"]), "auto eno10\niface eno10 inet dhcp\n");
    }

    #[test]
    fn firewall_and_files() {
        let fw = Firewall { enabled: true, public_ports: vec!["443/tcp".into(), "51820/udp".into()], ..Default::default() };
        let r = firewall_rules(&fw, &[]);
        assert!(r.contains("policy drop"));
        assert!(r.contains("ip saddr { 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 } accept"));
        assert!(r.contains("tcp dport { 443 } accept") && r.contains("udp dport { 51820 } accept"));
        assert!(!firewall_rules(&Firewall::default(), &[]).contains("policy drop"));
        let i = IfaceCfg { name: "eno1".into(), dhcp: true, addresses: vec!["203.0.113.10/32".into()], gateway: String::new(), dns: vec![] };
        let f = networkd_file(&i);
        assert!(f.contains("DHCP=ipv4") && f.contains("Address=203.0.113.10/32"));
    }

    #[test]
    fn firewall_ipv6() {
        let lan = vec!["2a01:e0a:1:2::/64".to_string(), "fd12:3456:789a:1::/64".to_string()];
        let fw = Firewall { enabled: true, ..Default::default() };
        assert!(fw.lan_ipv6, "réseau local IPv6 accepté par défaut");
        let r = firewall_rules(&fw, &lan);
        // Lien local toujours, ULA du réseau local (pas tout fc00::/7), préfixe global du réseau local.
        assert!(r.contains("ip6 saddr { fe80::/10, fd12:3456:789a:1::/64, 2a01:e0a:1:2::/64 } accept"), "{r}");
        assert!(!r.contains("fc00::/7"));
        // Ponts des conteneurs/VM : DHCP et DNS seulement.
        assert!(!r.contains("\"virbr0\" } accept"));
        assert!(r.contains("udp dport { 53, 67, 547 } accept"));
        // RA / découverte de voisins (ICMPv6) et DHCPv6 (546) restent autorisés.
        assert!(r.contains("meta l4proto ipv6-icmp accept"));
        assert!(r.contains("udp dport { 68, 546 } accept"));
        // Option désactivée : le préfixe global n'est plus accepté.
        let off = Firewall { lan_ipv6: false, ..fw.clone() };
        let r = firewall_rules(&off, &lan);
        assert!(r.contains("ip6 saddr { fe80::/10, fd12:3456:789a:1::/64 } accept") && !r.contains("2a01"));
        // Réseaux choisis : remplacent les ULA, ramenés à l'adresse du réseau, sans doublon.
        let custom = Firewall { trusted6: vec!["2001:db8:5::1/48".into(), "fe80::/10".into()], lan_ipv6: false, ..fw.clone() };
        assert!(firewall_rules(&custom, &[]).contains("ip6 saddr { fe80::/10, 2001:db8:5::/48 } accept"));
        // IPv4 : bits d'hôte retirés (nft refuserait sinon certaines écritures) et valeur invalide ignorée.
        let v4 = Firewall { trusted: vec!["192.168.1.7/24".into(), "pas-une-ip".into()], ..fw };
        assert!(firewall_rules(&v4, &[]).contains("ip saddr { 192.168.1.0/24 } accept"));
    }

    #[test]
    fn firewall_old_config_defaults() {
        // Configuration enregistrée avant l'option IPv6 : le réseau local IPv6 est accepté.
        let fw: Firewall = serde_json::from_str(r#"{"enabled":true,"trusted":[],"public_ports":[]}"#).unwrap();
        assert!(fw.lan_ipv6 && fw.trusted6.is_empty());
    }

    #[test]
    fn lan6_from_ip_json() {
        let j = json!([
            { "ifname": "lo", "addr_info": [{ "family": "inet6", "local": "::1", "prefixlen": 128, "scope": "host" }] },
            { "ifname": "eno1", "addr_info": [
                { "family": "inet6", "local": "2a01:e0a:1:2:aaaa:bbbb:cccc:dddd", "prefixlen": 64, "scope": "global" },
                { "family": "inet6", "local": "2a01:e0a:1:2::99", "prefixlen": 128, "scope": "global" },
                { "family": "inet6", "local": "fe80::1", "prefixlen": 64, "scope": "link" }
            ] },
            { "ifname": "enp3s0", "addr_info": [{ "family": "inet6", "local": "2a01:e0a:1:2::5", "prefixlen": 64, "scope": "global" }] },
            { "ifname": "lxcbr0", "addr_info": [{ "family": "inet6", "local": "fd42::1", "prefixlen": 64, "scope": "global" }] },
            { "ifname": "tailscale0", "addr_info": [{ "family": "inet6", "local": "fd7a:115c:a1e0::5", "prefixlen": 48, "scope": "global" }] },
            { "ifname": "docker0", "addr_info": [{ "family": "inet6", "local": "fd00:dead::1", "prefixlen": 64, "scope": "global" }] }
        ]);
        assert_eq!(lan6_prefixes(&j), vec!["2a01:e0a:1:2::/64".to_string()]);
        assert!(lan6_prefixes(&Value::Null).is_empty());
    }

    #[test]
    fn cidr6_and_ports() {
        assert_eq!(parse_cidr6("2001:db8::1/64"), Some(("2001:db8::1".parse().unwrap(), 64)));
        assert!(parse_cidr6("2001:db8::/129").is_none());
        assert!(parse_cidr6("192.168.1.0/24").is_none());
        assert_eq!(net6("2001:db8:1:2:3:4:5:6".parse().unwrap(), 64), "2001:db8:1:2::/64");
        assert_eq!(net6("2001:db8::1".parse().unwrap(), 0), "::/0");
        assert_eq!(parse_port("443"), Some((443, "tcp")));
        assert_eq!(parse_port(" 53/udp "), Some((53, "udp")));
        assert!(parse_port("0/tcp").is_none() && parse_port("80/sctp").is_none() && parse_port("http").is_none());
        assert_eq!(mask(0), 0);
        assert_eq!(mask(24), 0xFFFF_FF00);
        assert_eq!(mask(32), u32::MAX);
    }

    #[test]
    fn networkd_static() {
        let i = IfaceCfg { name: "eno1".into(), dhcp: false, addresses: vec![" 192.168.1.42/24 ".into()], gateway: "192.168.1.254".into(), dns: vec!["1.1.1.1".into()] };
        let f = networkd_file(&i);
        assert!(f.contains("Name=eno1\n") && f.contains("DHCP=no\n"));
        assert!(f.contains("Address=192.168.1.42/24\n") && f.contains("Gateway=192.168.1.254\n") && f.contains("DNS=1.1.1.1\n"));
    }

    #[test]
    fn touched_files_dedup() {
        let i = |n: &str| IfaceCfg { name: n.into(), dhcp: true, addresses: vec![], gateway: String::new(), dns: vec![] };
        let new = NetPlan { interfaces: vec![i("eno1")], firewall: Firewall::default() };
        let old = NetPlan { interfaces: vec![i("eno1"), i("enp3s0")], firewall: Firewall::default() };
        let f = touched_files(&new, &old);
        assert_eq!(f.iter().filter(|p| p.ends_with("10-privanas-eno1.network")).count(), 1);
        assert!(f.iter().any(|p| p.ends_with("10-privanas-enp3s0.network")));
        assert!(f.contains(&IFUPDOWN.to_string()) && f.contains(&FIREWALL.to_string()) && f.contains(&CONFIG.to_string()));
    }

    #[test]
    fn plan_validation() {
        // Une interface réelle de la machine de test (eno1 en simulation).
        let Some(iface) = host_interfaces().into_iter().next() else { return };
        let ok = NetPlan { interfaces: vec![IfaceCfg { name: iface, dhcp: false, addresses: vec!["192.168.1.42/24".into()], gateway: "192.168.1.254".into(), dns: vec!["1.1.1.1".into()] }], firewall: Firewall::default() };
        assert!(validate(&ok).is_ok());
        let mut bad_gw = ok.clone();
        bad_gw.interfaces[0].gateway = "10.0.0.1".into();
        assert!(validate(&bad_gw).is_err());
        let mut nothing = ok.clone();
        nothing.interfaces[0].addresses.clear();
        assert!(validate(&nothing).is_err());
        let mut v6 = ok.clone();
        v6.firewall.trusted6 = vec!["2a01:e0a:1:2::/64".into()];
        assert!(validate(&v6).is_ok());
        v6.firewall.trusted6 = vec!["192.168.1.0/24".into()];
        assert!(validate(&v6).is_err());
        let mut port = ok;
        port.firewall.public_ports = vec!["99999/tcp".into()];
        assert!(validate(&port).is_err());
    }
}
