//! Réseau des conteneurs LXC.
//!
//! Deux modes :
//! - `nat` : carte virtuelle sur le pont interne lxcbr0 (10.0.3.0/24), sortie Internet via le NAS,
//!   redirection de ports possible (port du NAS → port du conteneur) avec nftables ;
//! - `lan` : carte « macvlan » sur une interface physique du NAS : le conteneur a sa propre adresse
//!   sur le réseau local, sans modifier la configuration réseau du NAS. (Limite connue du macvlan :
//!   le NAS lui-même ne peut pas joindre le conteneur ; les autres machines du réseau, si.)
//!
//! L'adresse IPv4 (DHCP ou fixe) est écrite dans le système du conteneur
//! (systemd-networkd pour Debian/Ubuntu, ifupdown pour Alpine).
//! Option `tun` : accès à /dev/net/tun pour un VPN (WireGuard, OpenVPN, Tailscale…).

use std::net::Ipv4Addr;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{bad, AppError};
use crate::exec;

pub const NAT_BRIDGE: &str = "lxcbr0";
const NAT_NET: Ipv4Addr = Ipv4Addr::new(10, 0, 3, 0);
const NAT_PREFIX: u8 = 24;
const NAT_GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 3, 1);
const FORWARDS_FILE: &str = "/etc/privanas/forwards.nft";
/// Ports du NAS qu'on ne redirige jamais (administration, partages, découverte réseau).
/// 8080 : interface web de PrivaNAS (par défaut) ; 20048 : mountd (NFS). Le port réellement écouté
/// (PRIVANAS_LISTEN) est aussi réservé, voir [`reserved_port`].
const RESERVED_PORTS: &[u16] = &[22, 53, 67, 68, 80, 111, 137, 138, 139, 445, 2049, 3702, 5353, 5355, 8080, 20048];

/// Port du NAS interdit à la redirection. Rediriger le port de l'interface web vers un conteneur
/// couperait l'administration depuis le réseau et ferait arriver les mots de passe dans le conteneur.
fn reserved_port(p: u16) -> bool {
    let port_of = |l: &str| l.rsplit(':').next().and_then(|x| x.parse::<u16>().ok());
    let listen = std::env::var("PRIVANAS_LISTEN").ok().and_then(|l| port_of(&l));
    // Interface HTTPS (443 par défaut) : la redirection passerait avant elle et livrerait les
    // identifiants admin au conteneur.
    let tls = crate::tls::listen_addr().and_then(|l| port_of(&l));
    RESERVED_PORTS.contains(&p) || listen == Some(p) || tls == Some(p)
}

fn nat() -> String {
    "nat".into()
}
fn dhcp() -> String {
    "dhcp".into()
}
fn tcp() -> String {
    "tcp".into()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Forward {
    pub host_port: u16,
    pub ct_port: u16,
    #[serde(default = "tcp")]
    pub proto: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct NetCfg {
    /// `nat` (réseau interne) ou `lan` (réseau local).
    #[serde(default = "nat")]
    pub mode: String,
    /// Interface du NAS pour le mode `lan` (ex. eno1).
    #[serde(default)]
    pub link: String,
    /// `dhcp` ou `static`.
    #[serde(default = "dhcp")]
    pub ipv4: String,
    /// Adresse fixe au format CIDR (ex. 192.168.1.60/24).
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub gateway: String,
    #[serde(default)]
    pub dns: Vec<String>,
    /// Accès au périphérique TUN (VPN).
    #[serde(default)]
    pub tun: bool,
    /// Redirections de ports (mode `nat` avec adresse fixe).
    #[serde(default)]
    pub forwards: Vec<Forward>,
}

impl Default for NetCfg {
    fn default() -> Self {
        Self {
            mode: nat(),
            link: String::new(),
            ipv4: dhcp(),
            address: String::new(),
            gateway: String::new(),
            dns: vec![],
            tun: false,
            forwards: vec![],
        }
    }
}

pub fn parse_cidr(s: &str) -> Option<(Ipv4Addr, u8)> {
    let (ip, p) = s.trim().split_once('/')?;
    let ip: Ipv4Addr = ip.parse().ok()?;
    let p: u8 = p.parse().ok()?;
    (p <= 32).then_some((ip, p))
}

fn mask(p: u8) -> u32 {
    if p == 0 { 0 } else { u32::MAX << (32 - p) }
}

fn same_net(a: Ipv4Addr, b: Ipv4Addr, p: u8) -> bool {
    (u32::from(a) & mask(p)) == (u32::from(b) & mask(p))
}

/// Adresse IP seule (sans /préfixe) d'une configuration fixe.
pub fn static_ip(n: &NetCfg) -> Option<Ipv4Addr> {
    (n.ipv4 == "static").then(|| parse_cidr(&n.address).map(|(ip, _)| ip)).flatten()
}

/// Passerelle effective (par défaut 10.0.3.1 en NAT).
fn effective_gateway(n: &NetCfg) -> String {
    if n.gateway.trim().is_empty() && n.mode == "nat" { NAT_GATEWAY.to_string() } else { n.gateway.trim().to_string() }
}

/// DNS effectifs : ceux choisis, sinon la passerelle.
fn effective_dns(n: &NetCfg) -> Vec<String> {
    if n.dns.is_empty() { vec![effective_gateway(n)] } else { n.dns.clone() }
}

/// Interfaces du NAS utilisables en mode réseau local.
pub fn host_interfaces() -> Vec<String> {
    if exec::dry_run() {
        return vec!["eno1".into(), "enp3s0".into()];
    }
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let physical = e.path().join("device").exists();
            let bridge_or_bond = n.starts_with("br") || n.starts_with("bond") || n.starts_with("vmbr");
            if n != "lo" && n != NAT_BRIDGE && !n.starts_with("veth") && (physical || bridge_or_bond) {
                out.push(n);
            }
        }
    }
    out.sort();
    out
}

/// Vérifie la configuration réseau d'un conteneur (et l'unicité des ports face aux autres conteneurs).
pub fn validate(n: &NetCfg, others: &[&NetCfg]) -> Result<(), AppError> {
    match n.mode.as_str() {
        "nat" => {}
        "lan" => {
            if !host_interfaces().contains(&n.link) {
                return Err(bad("Choisis l'interface réseau du NAS pour le mode réseau local"));
            }
        }
        _ => return Err(bad("Mode réseau inconnu")),
    }
    match n.ipv4.as_str() {
        "dhcp" => {}
        "static" => {
            let (ip, p) = parse_cidr(&n.address).ok_or_else(|| bad("Adresse invalide : format 192.168.1.60/24"))?;
            if !(8..=30).contains(&p) {
                return Err(bad("Préfixe invalide (entre /8 et /30)"));
            }
            let host = u32::from(ip) & !mask(p);
            if host == 0 || host == !mask(p) {
                return Err(bad("Cette adresse est celle du réseau ou de diffusion"));
            }
            if n.mode == "nat" {
                if p != NAT_PREFIX || !same_net(ip, NAT_NET, NAT_PREFIX) || ip == NAT_GATEWAY {
                    return Err(bad("En réseau interne, l'adresse doit être dans 10.0.3.2 à 10.0.3.254, au format /24"));
                }
            }
            let gw = effective_gateway(n);
            let gw: Ipv4Addr = gw.parse().map_err(|_| bad("Passerelle invalide"))?;
            if !same_net(gw, ip, p) {
                return Err(bad("La passerelle doit être dans le même réseau que l'adresse"));
            }
        }
        _ => return Err(bad("Mode IP inconnu (dhcp ou static)")),
    }
    if n.dns.len() > 3 || n.dns.iter().any(|d| d.parse::<Ipv4Addr>().is_err()) {
        return Err(bad("DNS invalides (3 adresses IPv4 au plus)"));
    }
    if !n.forwards.is_empty() {
        if n.mode != "nat" || n.ipv4 != "static" {
            return Err(bad("La redirection de ports demande le réseau interne avec une adresse fixe"));
        }
        if n.forwards.len() > 32 {
            return Err(bad("32 redirections de ports au plus"));
        }
        let mut seen = std::collections::HashSet::new();
        for f in &n.forwards {
            if f.host_port == 0 || f.ct_port == 0 || !["tcp", "udp"].contains(&f.proto.as_str()) {
                return Err(bad("Redirection invalide (ports 1 à 65535, tcp ou udp)"));
            }
            if reserved_port(f.host_port) {
                return Err(bad(format!("Le port {} du NAS est réservé", f.host_port)));
            }
            let taken = others.iter().flat_map(|o| o.forwards.iter()).any(|o| o.host_port == f.host_port && o.proto == f.proto);
            if !seen.insert((f.host_port, f.proto.clone())) || taken {
                return Err(bad(format!("Le port {}/{} du NAS est déjà redirigé", f.host_port, f.proto)));
            }
        }
    }
    // Deux conteneurs ne peuvent pas avoir la même adresse fixe.
    if let Some(ip) = static_ip(n) {
        if others.iter().any(|o| static_ip(o) == Some(ip)) {
            return Err(bad(format!("L'adresse {ip} est déjà utilisée par un autre conteneur")));
        }
    }
    Ok(())
}

/// Adresse MAC stable dérivée du nom (préfixe LXC 00:16:3e), pour garder le même bail DHCP.
pub fn stable_mac(name: &str) -> String {
    let h = Sha256::digest(name.as_bytes());
    format!("00:16:3e:{:02x}:{:02x}:{:02x}", h[0] & 0x7f, h[1], h[2])
}

/// Lignes LXC de la carte réseau (remplacent toutes les lignes lxc.net.* d'origine).
pub fn lxc_lines(name: &str, n: &NetCfg) -> String {
    let mut c = String::new();
    if n.mode == "lan" {
        c.push_str("lxc.net.0.type = macvlan\nlxc.net.0.macvlan.mode = bridge\n");
        c.push_str(&format!("lxc.net.0.link = {}\n", n.link));
    } else {
        c.push_str(&format!("lxc.net.0.type = veth\nlxc.net.0.link = {NAT_BRIDGE}\n"));
    }
    c.push_str("lxc.net.0.flags = up\nlxc.net.0.name = eth0\n");
    c.push_str(&format!("lxc.net.0.hwaddr = {}\n", stable_mac(name)));
    if n.tun {
        c.push_str("lxc.cgroup2.devices.allow = c 10:200 rwm\n");
        c.push_str("lxc.mount.entry = /dev/net/tun dev/net/tun none bind,create=file 0 0\n");
    }
    c
}

/// Retire les lignes lxc.net.* d'un fichier de config (hors bloc PrivaNAS, déjà retiré par l'appelant).
pub fn strip_net_lines(cfg: &str) -> String {
    cfg.lines()
        .filter(|l| !l.trim_start().starts_with("lxc.net."))
        .map(|l| format!("{l}\n"))
        .collect()
}

pub fn networkd_file(n: &NetCfg) -> String {
    let mut c = String::from("# Généré par PrivaNAS — réglages réseau du conteneur.\n[Match]\nName=eth0\n\n[Network]\n");
    if n.ipv4 == "static" {
        c.push_str(&format!("Address={}\nGateway={}\n", n.address.trim(), effective_gateway(n)));
        for d in effective_dns(n) {
            c.push_str(&format!("DNS={d}\n"));
        }
    } else {
        c.push_str("DHCP=yes\n");
        for d in &n.dns {
            c.push_str(&format!("DNS={d}\n"));
        }
    }
    c
}

pub fn ifupdown_file(n: &NetCfg) -> String {
    let mut c = String::from("# Généré par PrivaNAS — réglages réseau du conteneur.\nauto lo\niface lo inet loopback\n\nauto eth0\n");
    if n.ipv4 == "static" {
        c.push_str(&format!("iface eth0 inet static\n    address {}\n    gateway {}\n", n.address.trim(), effective_gateway(n)));
    } else {
        c.push_str("iface eth0 inet dhcp\n");
    }
    c
}

/// Écrit la configuration IP dans le système de fichiers du conteneur.
///
/// Le système de fichiers du conteneur appartient à son root (conteneur privilégié) : il peut y
/// placer des liens vers les fichiers du NAS. Tout passe donc par `safefs`, qui ne suit aucun lien
/// (sinon un conteneur pourrait faire lire ou écraser /etc/shadow ou les jetons Proxmox du NAS).
pub fn write_guest_config(rootfs: &str, n: &NetCfg) -> Result<()> {
    use crate::safefs;
    let root = exec::path(rootfs);
    if !root.is_dir() {
        return Ok(());
    }
    if safefs::dir_exists_beneath(&root, "etc/systemd/network") {
        // « 05- » passe avant les fichiers de l'image (eth0.network, 10-netplan-…).
        safefs::write_beneath(&root, "etc/systemd/network/05-privanas-eth0.network", networkd_file(n).as_bytes(), 0o644)?;
        return Ok(());
    }
    if let Some(orig) = safefs::read_beneath(&root, "etc/network/interfaces")? {
        if safefs::read_beneath(&root, "etc/network/interfaces.privanas-orig")?.is_none() {
            safefs::write_beneath(&root, "etc/network/interfaces.privanas-orig", &orig, 0o644)?;
        }
        safefs::write_beneath(&root, "etc/network/interfaces", ifupdown_file(n).as_bytes(), 0o644)?;
        if n.ipv4 == "static" && !safefs::is_link_beneath(&root, "etc/resolv.conf") {
            let body: String = effective_dns(n).iter().map(|d| format!("nameserver {d}\n")).collect();
            safefs::write_beneath(&root, "etc/resolv.conf", body.as_bytes(), 0o644)?;
        }
    }
    Ok(())
}

/// Règles nftables : redirections de ports du NAS vers les conteneurs (mode NAT).
pub fn nft_rules(rules: &[(Ipv4Addr, Forward)]) -> String {
    let mut c = String::from("table ip privanas\ndelete table ip privanas\n");
    if rules.is_empty() {
        return c;
    }
    c.push_str("table ip privanas {\n\tchain prerouting {\n\t\ttype nat hook prerouting priority dstnat; policy accept;\n");
    for (ip, f) in rules {
        // fib daddr type local : seulement le trafic adressé au NAS lui-même (pas celui que les
        // autres conteneurs ou VM envoient vers Internet sur ce port).
        c.push_str(&format!("\t\tfib daddr type local {} dport {} dnat to {ip}:{}\n", f.proto, f.host_port, f.ct_port));
    }
    c.push_str("\t}\n}\n");
    c
}

/// Applique toutes les redirections de ports (au démarrage et à chaque changement).
pub async fn apply_forwards<'a>(nets: impl Iterator<Item = &'a NetCfg>) -> Result<()> {
    let rules: Vec<(Ipv4Addr, Forward)> = nets
        .filter(|n| n.mode == "nat")
        .filter_map(|n| static_ip(n).map(|ip| (ip, n)))
        .flat_map(|(ip, n)| n.forwards.iter().map(move |f| (ip, f.clone())))
        // Redirection enregistrée avant que son port soit réservé : ignorée plutôt que de capturer
        // l'interface d'administration.
        .filter(|(ip, f)| {
            let ok = !reserved_port(f.host_port);
            if !ok {
                tracing::warn!("redirection du port réservé {}/{} vers {ip} ignorée", f.host_port, f.proto);
            }
            ok
        })
        .collect();
    exec::write_file(FORWARDS_FILE, &nft_rules(&rules))?;
    let file = exec::path(FORWARDS_FILE).to_string_lossy().into_owned();
    exec::check("nft", &["-f", &file]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(addr: &str) -> NetCfg {
        NetCfg { ipv4: "static".into(), address: addr.into(), ..Default::default() }
    }

    #[test]
    fn validation_nat() {
        assert!(validate(&NetCfg::default(), &[]).is_ok());
        assert!(validate(&st("10.0.3.50/24"), &[]).is_ok());
        assert!(validate(&st("10.0.3.1/24"), &[]).is_err()); // passerelle
        assert!(validate(&st("192.168.1.60/24"), &[]).is_err()); // hors réseau interne
        assert!(validate(&st("10.0.3.300/24"), &[]).is_err());
        let a = st("10.0.3.50/24");
        assert!(validate(&st("10.0.3.50/24"), &[&a]).is_err()); // doublon
    }

    #[test]
    fn forwards() {
        let mut n = st("10.0.3.50/24");
        n.forwards = vec![Forward { host_port: 8096, ct_port: 8096, proto: "tcp".into() }];
        assert!(validate(&n, &[]).is_ok());
        let mut bad_port = n.clone();
        bad_port.forwards[0].host_port = 445;
        assert!(validate(&bad_port, &[]).is_err());
        let mut other = st("10.0.3.51/24");
        other.forwards = n.forwards.clone();
        assert!(validate(&other, &[&n]).is_err()); // port déjà pris
        let dhcp_fw = NetCfg { forwards: n.forwards.clone(), ..Default::default() };
        assert!(validate(&dhcp_fw, &[]).is_err()); // redirection sans IP fixe
        let rules = nft_rules(&[("10.0.3.50".parse().unwrap(), n.forwards[0].clone())]);
        assert!(rules.contains("fib daddr type local tcp dport 8096 dnat to 10.0.3.50:8096"));
    }

    #[test]
    fn lines_and_files() {
        let mut n = NetCfg { mode: "lan".into(), link: "eno1".into(), tun: true, ..Default::default() };
        let l = lxc_lines("jellyfin", &n);
        assert!(l.contains("lxc.net.0.type = macvlan"));
        assert!(l.contains("lxc.net.0.link = eno1"));
        assert!(l.contains("c 10:200 rwm"));
        assert_eq!(stable_mac("jellyfin"), stable_mac("jellyfin"));
        n.ipv4 = "static".into();
        n.address = "192.168.1.60/24".into();
        n.gateway = "192.168.1.254".into();
        let f = networkd_file(&n);
        assert!(f.contains("Address=192.168.1.60/24") && f.contains("Gateway=192.168.1.254") && f.contains("DNS=192.168.1.254"));
        let cfg = "lxc.include = x\nlxc.net.0.type = veth\nlxc.net.0.link = lxcbr0\nlxc.uts.name = a\n";
        assert_eq!(strip_net_lines(cfg), "lxc.include = x\nlxc.uts.name = a\n");
    }

    #[test]
    fn strip_net_lines_cases() {
        // Indentation, plusieurs cartes, sans espaces autour de « = », commentaires gardés.
        let cfg = "  lxc.net.0.type=veth\nlxc.net.1.type = macvlan\n# lxc.net.0.type = veth\nlxc.rootfs.path = dir:/x\nlxc.netns = y\n";
        assert_eq!(strip_net_lines(cfg), "# lxc.net.0.type = veth\nlxc.rootfs.path = dir:/x\nlxc.netns = y\n");
        assert_eq!(strip_net_lines(""), "");
        // Dernière ligne sans retour : on en ajoute un.
        assert_eq!(strip_net_lines("lxc.uts.name = a"), "lxc.uts.name = a\n");
    }

    #[test]
    fn guest_files_static_and_dhcp() {
        // DHCP : networkd sans adresse, DNS seulement s'ils sont choisis.
        let d = NetCfg::default();
        let f = networkd_file(&d);
        assert!(f.contains("Name=eth0\n") && f.contains("DHCP=yes\n"));
        assert!(!f.contains("Address=") && !f.contains("Gateway=") && !f.contains("DNS="));
        let d_dns = NetCfg { dns: vec!["9.9.9.9".into()], ..Default::default() };
        assert!(networkd_file(&d_dns).contains("DNS=9.9.9.9\n"));
        let i = ifupdown_file(&d);
        assert!(i.contains("auto lo\niface lo inet loopback\n") && i.contains("auto eth0\niface eth0 inet dhcp\n"));
        assert!(!i.contains("address"));

        // IP fixe en NAT : passerelle par défaut 10.0.3.1, qui sert aussi de DNS.
        let s = st(" 10.0.3.50/24 ");
        let f = networkd_file(&s);
        assert!(f.contains("Address=10.0.3.50/24\n") && f.contains("Gateway=10.0.3.1\n") && f.contains("DNS=10.0.3.1\n"));
        assert!(!f.contains("DHCP="));
        let i = ifupdown_file(&s);
        assert!(i.contains("iface eth0 inet static\n    address 10.0.3.50/24\n    gateway 10.0.3.1\n"));

        // IP fixe en réseau local avec DNS choisis : ils remplacent la passerelle.
        let lan = NetCfg { mode: "lan".into(), link: "eno1".into(), ipv4: "static".into(), address: "192.168.1.60/24".into(),
                           gateway: "192.168.1.254".into(), dns: vec!["1.1.1.1".into(), "8.8.8.8".into()], ..Default::default() };
        let f = networkd_file(&lan);
        assert!(f.contains("Gateway=192.168.1.254\n") && f.contains("DNS=1.1.1.1\nDNS=8.8.8.8\n") && !f.contains("DNS=192.168.1.254"));
        assert!(ifupdown_file(&lan).contains("gateway 192.168.1.254\n"));
    }

    #[test]
    fn cidr_and_helpers() {
        assert_eq!(parse_cidr("192.168.1.60/24"), Some(("192.168.1.60".parse().unwrap(), 24)));
        assert_eq!(parse_cidr(" 10.0.0.1/0 "), Some(("10.0.0.1".parse().unwrap(), 0)));
        assert!(parse_cidr("10.0.0.1/33").is_none());
        assert!(parse_cidr("10.0.0.1").is_none());
        assert!(parse_cidr("fe80::1/64").is_none());
        assert!(same_net("10.0.3.7".parse().unwrap(), "10.0.3.200".parse().unwrap(), 24));
        assert!(!same_net("10.0.3.7".parse().unwrap(), "10.0.4.7".parse().unwrap(), 24));
        assert!(same_net("1.2.3.4".parse().unwrap(), "200.0.0.1".parse().unwrap(), 0));
        assert_eq!(static_ip(&st("10.0.3.9/24")), Some("10.0.3.9".parse().unwrap()));
        assert_eq!(static_ip(&NetCfg { address: "10.0.3.9/24".into(), ..Default::default() }), None);
        let mac = stable_mac("jellyfin");
        assert!(mac.starts_with("00:16:3e:") && mac.len() == 17);
        assert_ne!(stable_mac("jellyfin"), stable_mac("nextcloud"));
    }

    #[test]
    fn validation_edge_cases() {
        assert!(validate(&st("10.0.3.0/24"), &[]).is_err()); // adresse du réseau
        assert!(validate(&st("10.0.3.255/24"), &[]).is_err()); // diffusion
        assert!(validate(&st("10.0.3.50/16"), &[]).is_err()); // NAT : /24 imposé
        assert!(validate(&NetCfg { mode: "bridge".into(), ..Default::default() }, &[]).is_err());
        assert!(validate(&NetCfg { ipv4: "auto".into(), ..Default::default() }, &[]).is_err());
        assert!(validate(&NetCfg { dns: vec!["a.b.c.d".into()], ..Default::default() }, &[]).is_err());
        assert!(validate(&NetCfg { dns: vec!["1.1.1.1".into(); 4], ..Default::default() }, &[]).is_err());
        // Réseau local : interface inconnue refusée, passerelle obligatoire en IP fixe.
        assert!(validate(&NetCfg { mode: "lan".into(), link: "nexiste-pas0".into(), ..Default::default() }, &[]).is_err());
        if let Some(link) = host_interfaces().into_iter().next() {
            let no_gw = NetCfg { mode: "lan".into(), link, ipv4: "static".into(), address: "192.168.1.60/24".into(), ..Default::default() };
            assert!(validate(&no_gw, &[]).is_err());
        }
    }

    #[test]
    fn reserved_ports() {
        let mut n = st("10.0.3.50/24");
        // L'interface web (8080) ne peut pas être redirigée vers un conteneur.
        n.forwards = vec![Forward { host_port: 8080, ct_port: 80, proto: "tcp".into() }];
        assert!(validate(&n, &[]).is_err());
        // Même port en tcp et udp : deux redirections distinctes, acceptées.
        n.forwards = vec![
            Forward { host_port: 51820, ct_port: 51820, proto: "udp".into() },
            Forward { host_port: 51820, ct_port: 51820, proto: "tcp".into() },
        ];
        assert!(validate(&n, &[]).is_ok());
        n.forwards.push(Forward { host_port: 51820, ct_port: 1, proto: "udp".into() });
        assert!(validate(&n, &[]).is_err()); // doublon dans le même conteneur
        n.forwards = vec![Forward { host_port: 9000, ct_port: 9000, proto: "icmp".into() }];
        assert!(validate(&n, &[]).is_err());
        assert!(reserved_port(22) && reserved_port(445) && !reserved_port(8096));
        assert_eq!(nft_rules(&[]), "table ip privanas\ndelete table ip privanas\n");
    }
}
