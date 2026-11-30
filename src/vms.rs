//! Machines virtuelles QEMU/KVM pilotées par libvirt (virsh).
//!
//! - disques qcow2 dans le pool (/srv/pool/vms), ISO d'installation dans /srv/pool/isos ;
//! - réseau : NAT (réseau libvirt « default ») ou réseau local (macvtap sur une interface du NAS) ;
//! - console écran : VNC sur 127.0.0.1 relayé en WebSocket vers noVNC (jamais exposé au réseau) ;
//! - console série : `virsh console` dans le terminal web.
//! Sans /dev/kvm (virtualisation désactivée dans le BIOS), les VM tournent en émulation (très lent).

use std::time::Duration;

use anyhow::Result;
use axum::{
    body::Body,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        DefaultBodyLimit, Path, State,
    },
    http::{header, HeaderMap, StatusCode},
    response::Response,
    routing::{get, post, put},
    Extension, Json, Router,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::auth::Identity;
use crate::error::{bad, ApiResult, AppError};
use crate::{ctnet, exec, storage, AppState};

const META: &str = "/etc/privanas/vms.json";
const VM_DIR: &str = "/srv/pool/vms";
pub const ISO_DIR: &str = "/srv/pool/isos";
const MOCK_STATE: &str = "/etc/privanas/mock-vms-state.json";
const MAX_ISO: u64 = 16 * 1024 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct VmNet {
    /// `nat` (réseau libvirt « default ») ou `lan` (macvtap).
    #[serde(default = "nat")]
    pub mode: String,
    #[serde(default)]
    pub link: String,
}

fn nat() -> String {
    "nat".into()
}

impl Default for VmNet {
    fn default() -> Self {
        Self { mode: nat(), link: String::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct VmMeta {
    pub name: String,
    pub vcpus: u32,
    pub memory_mb: u64,
    pub disk_gb: u64,
    /// ISO montée dans le lecteur (nom de fichier dans ISO_DIR).
    #[serde(default)]
    pub iso: Option<String>,
    #[serde(default)]
    pub uefi: bool,
    /// Matériel compatible Windows sans pilotes (SATA, e1000e, VGA) au lieu de virtio.
    #[serde(default)]
    pub windows: bool,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub net: VmNet,
}

fn load() -> Result<Vec<VmMeta>> {
    Ok(exec::read_json(META)?.unwrap_or_default())
}

fn save(list: &[VmMeta]) -> Result<()> {
    exec::write_json(META, &list)
}

pub fn kvm_available() -> bool {
    exec::dry_run() || std::path::Path::new("/dev/kvm").exists()
}

fn disk_path(name: &str) -> String {
    format!("{VM_DIR}/{name}.qcow2")
}

fn valid_name(n: &str) -> bool {
    // « isos » est une route de l'API : une VM de ce nom serait ingérable.
    exec::is_simple_name(n, 32) && n.starts_with(|c: char| c.is_ascii_alphabetic()) && n != "isos"
}

pub fn valid_iso_name(n: &str) -> bool {
    n.len() <= 128
        && !n.starts_with('.')
        && n.to_ascii_lowercase().ends_with(".iso")
        && n.len() > 4
        && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

/// Adresse MAC stable (préfixe QEMU 52:54:00) dérivée du nom.
fn vm_mac(name: &str) -> String {
    let h = Sha256::digest(format!("vm:{name}").as_bytes());
    format!("52:54:00:{:02x}:{:02x}:{:02x}", h[0], h[1], h[2])
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\'', "&apos;").replace('"', "&quot;")
}

/// Définition libvirt de la VM.
pub fn domain_xml(m: &VmMeta, kvm: bool) -> String {
    let disk = exec::path(&disk_path(&m.name)).to_string_lossy().into_owned();
    let (disk_bus, disk_dev, nic, video) = if m.windows { ("sata", "sdb", "e1000e", "vga") } else { ("virtio", "vda", "virtio", "virtio") };
    let cdrom = match &m.iso {
        Some(iso) => format!("<source file='{}'/>", xml_escape(&exec::path(&format!("{ISO_DIR}/{iso}")).to_string_lossy())),
        None => String::new(),
    };
    let iface = if m.net.mode == "lan" {
        format!("<interface type='direct'><source dev='{}' mode='bridge'/><mac address='{}'/><model type='{nic}'/></interface>", xml_escape(&m.net.link), vm_mac(&m.name))
    } else {
        format!("<interface type='network'><source network='default'/><mac address='{}'/><model type='{nic}'/></interface>", vm_mac(&m.name))
    };
    format!(
        r#"<domain type='{virt}'>
  <name>{name}</name>
  <description>Créée par PrivaNAS</description>
  <memory unit='MiB'>{mem}</memory>
  <vcpu placement='static'>{cpus}</vcpu>
  <os{fw}>
    <type arch='x86_64' machine='q35'>hvm</type>
    <boot dev='cdrom'/>
    <boot dev='hd'/>
  </os>
  <features><acpi/><apic/></features>
  {cpu}
  <clock offset='{clock}'/>
  <on_poweroff>destroy</on_poweroff>
  <on_reboot>restart</on_reboot>
  <on_crash>destroy</on_crash>
  <devices>
    <disk type='file' device='disk'>
      <driver name='qemu' type='qcow2' cache='writeback' discard='unmap'/>
      <source file='{disk}'/>
      <target dev='{disk_dev}' bus='{disk_bus}'/>
    </disk>
    <disk type='file' device='cdrom'>
      <driver name='qemu' type='raw'/>
      {cdrom}
      <target dev='sda' bus='sata'/>
      <readonly/>
    </disk>
    {iface}
    <serial type='pty'><target port='0'/></serial>
    <console type='pty'><target type='serial' port='0'/></console>
    <channel type='unix'><target type='virtio' name='org.qemu.guest_agent.0'/></channel>
    <input type='tablet' bus='usb'/>
    <graphics type='vnc' port='-1' autoport='yes' listen='127.0.0.1'/>
    <video><model type='{video}'/></video>
  </devices>
</domain>
"#,
        virt = if kvm { "kvm" } else { "qemu" },
        name = m.name,
        mem = m.memory_mb,
        cpus = m.vcpus,
        fw = if m.uefi { " firmware='efi'" } else { "" },
        cpu = if kvm { "<cpu mode='host-passthrough'/>" } else { "" },
        clock = if m.windows { "localtime" } else { "utc" },
    )
}

fn validate(m: &VmMeta) -> Result<(), AppError> {
    if !valid_name(&m.name) {
        return Err(bad("Nom invalide : commence par une lettre, puis lettres, chiffres, _ et - (32 max)"));
    }
    let cpus = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1);
    if m.vcpus == 0 || m.vcpus > cpus.max(1) * 2 {
        return Err(bad(format!("Processeurs : entre 1 et {}", cpus.max(1) * 2)));
    }
    if !(256..=1_048_576).contains(&m.memory_mb) {
        return Err(bad("Mémoire : entre 256 Mio et 1 Tio"));
    }
    if !(1..=65_536).contains(&m.disk_gb) {
        return Err(bad("Disque : entre 1 et 65536 Go"));
    }
    if let Some(iso) = &m.iso {
        if !valid_iso_name(iso) || !exec::path(&format!("{ISO_DIR}/{iso}")).is_file() {
            return Err(bad("ISO introuvable"));
        }
    }
    match m.net.mode.as_str() {
        "nat" => {}
        "lan" if ctnet::host_interfaces().contains(&m.net.link) => {}
        "lan" => return Err(bad("Choisis l'interface réseau du NAS")),
        _ => return Err(bad("Mode réseau inconnu")),
    }
    Ok(())
}

/* ---------- État ---------- */

async fn mock_states() -> std::collections::HashMap<String, String> {
    exec::read_json(MOCK_STATE).ok().flatten().unwrap_or_default()
}

async fn set_mock(name: &str, st: Option<&str>) -> Result<()> {
    let mut m = mock_states().await;
    match st {
        Some(s) => m.insert(name.to_string(), s.to_string()),
        None => m.remove(name),
    };
    exec::write_json(MOCK_STATE, &m)
}

async fn state(name: &str) -> String {
    if exec::dry_run() {
        return mock_states().await.get(name).cloned().unwrap_or_else(|| "shut off".into());
    }
    exec::run("virsh", &["domstate", name]).await.map(|o| o.stdout.trim().to_string()).unwrap_or_else(|_| "inconnu".into())
}

async fn virsh(args: &[&str]) -> Result<String> {
    exec::check("virsh", args).await
}

/// Réseau NAT de libvirt démarré et automatique.
async fn ensure_default_network() {
    let _ = exec::run("virsh", &["net-autostart", "default"]).await;
    let _ = exec::run("virsh", &["net-start", "default"]).await;
}

fn define(m: &VmMeta) -> Result<()> {
    let tmp = format!("/etc/privanas/vm-{}.xml", m.name);
    exec::write_file(&tmp, &domain_xml(m, kvm_available()))?;
    Ok(())
}

async fn apply_definition(m: &VmMeta) -> Result<()> {
    define(m)?;
    let file = exec::path(&format!("/etc/privanas/vm-{}.xml", m.name)).to_string_lossy().into_owned();
    virsh(&["define", &file]).await?;
    if m.autostart {
        virsh(&["autostart", &m.name]).await?;
    } else {
        virsh(&["autostart", "--disable", &m.name]).await?;
    }
    Ok(())
}

/* ---------- API ---------- */

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/vms", get(list).post(create))
        .route("/api/vms/isos", get(isos))
        .route("/api/vms/isos/download", post(iso_download))
        .route("/api/vms/isos/{file}", put(iso_upload).delete(iso_delete).layer(DefaultBodyLimit::disable()))
        .route("/api/vms/{name}", put(update).delete(destroy_vm))
        .route("/api/vms/{name}/vnc", get(vnc))
        .route("/api/vms/{name}/{action}", post(control))
}

async fn list() -> ApiResult<Value> {
    let metas = load()?;
    let mut out = Vec::new();
    for m in &metas {
        let mut v = serde_json::to_value(m)?;
        v["state"] = json!(state(&m.name).await);
        out.push(v);
    }
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let installed = exec::dry_run() || std::path::Path::new("/usr/bin/virsh").exists();
    Ok(Json(json!({ "vms": out, "kvm": kvm_available(), "installed": installed, "host_cpus": cpus,
                    "pool": !storage::load()?.data.is_empty() })))
}

#[derive(Deserialize)]
struct CreateReq {
    #[serde(flatten)]
    meta: VmMeta,
    #[serde(default)]
    start: bool,
}

async fn create(State(s): State<AppState>, Json(r): Json<CreateReq>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    if storage::load()?.data.is_empty() {
        return Err(bad("Crée d'abord le pool de stockage : les disques des VM y sont rangés"));
    }
    let m = r.meta;
    validate(&m)?;
    let mut metas = load()?;
    if metas.iter().any(|x| x.name == m.name) {
        return Err(bad("Une VM porte déjà ce nom"));
    }
    exec::mkdir(VM_DIR)?;
    let disk = exec::path(&disk_path(&m.name));
    if disk.exists() {
        return Err(bad("Un disque porte déjà ce nom dans /srv/pool/vms"));
    }
    if exec::dry_run() {
        exec::write_file(&disk_path(&m.name), "simulation")?;
    } else {
        exec::check("qemu-img", &["create", "-f", "qcow2", &disk.to_string_lossy(), &format!("{}G", m.disk_gb)]).await?;
    }
    if m.net.mode == "nat" {
        ensure_default_network().await;
    }
    if let Err(e) = apply_definition(&m).await {
        let _ = std::fs::remove_file(&disk);
        return Err(e.into());
    }
    metas.push(m.clone());
    save(&metas)?;
    if r.start {
        start(&m.name).await?;
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct UpdateReq {
    vcpus: u32,
    memory_mb: u64,
    #[serde(default)]
    iso: Option<String>,
    #[serde(default)]
    autostart: bool,
    #[serde(default)]
    net: VmNet,
}

async fn update(State(s): State<AppState>, Path(name): Path<String>, Json(r): Json<UpdateReq>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let mut metas = load()?;
    let m = metas.iter_mut().find(|m| m.name == name).ok_or_else(|| bad("VM introuvable"))?;
    m.vcpus = r.vcpus;
    m.memory_mb = r.memory_mb;
    m.iso = r.iso.filter(|i| !i.is_empty());
    m.autostart = r.autostart;
    m.net = r.net;
    let m = m.clone();
    validate(&m)?;
    if m.net.mode == "nat" {
        ensure_default_network().await;
    }
    apply_definition(&m).await?;
    save(&metas)?;
    // L'ISO peut être changée à chaud ; le reste s'applique au prochain démarrage.
    let running = state(&name).await == "running";
    if running && !exec::dry_run() {
        let _ = match &m.iso {
            Some(iso) => exec::run("virsh", &["change-media", &name, "sda", &exec::path(&format!("{ISO_DIR}/{iso}")).to_string_lossy(), "--update", "--live"]).await,
            None => exec::run("virsh", &["change-media", &name, "sda", "--eject", "--live"]).await,
        };
    }
    Ok(Json(json!({ "ok": true, "restart_needed": running })))
}

async fn start(name: &str) -> Result<()> {
    if exec::dry_run() {
        return set_mock(name, Some("running")).await;
    }
    virsh(&["start", name]).await.map(|_| ())
}

async fn control(Path((name, action)): Path<(String, String)>) -> ApiResult<Value> {
    if !load()?.iter().any(|m| m.name == name) {
        return Err(bad("VM introuvable"));
    }
    match action.as_str() {
        "start" => start(&name).await?,
        "shutdown" | "destroy" | "reboot" => {
            if exec::dry_run() {
                set_mock(&name, Some(if action == "reboot" { "running" } else { "shut off" })).await?;
            } else {
                virsh(&[action.as_str(), &name]).await?;
            }
        }
        _ => return Err(bad("Action inconnue")),
    }
    Ok(Json(json!({ "ok": true })))
}

async fn destroy_vm(State(s): State<AppState>, Path(name): Path<String>) -> ApiResult<Value> {
    let _g = s.cfg_lock.lock().await;
    let mut metas = load()?;
    if !metas.iter().any(|m| m.name == name) {
        return Err(bad("VM introuvable"));
    }
    if exec::dry_run() {
        set_mock(&name, None).await?;
    } else {
        let _ = exec::run("virsh", &["destroy", &name]).await;
        let _ = exec::run("virsh", &["undefine", &name, "--nvram"]).await;
    }
    let disk = exec::path(&disk_path(&name));
    if disk.exists() {
        std::fs::remove_file(disk)?;
    }
    let _ = std::fs::remove_file(exec::path(&format!("/etc/privanas/vm-{name}.xml")));
    metas.retain(|m| m.name != name);
    save(&metas)?;
    Ok(Json(json!({ "ok": true })))
}

/* ---------- Bibliothèque d'ISO ---------- */

async fn isos() -> ApiResult<Value> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(exec::path(ISO_DIR)) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if valid_iso_name(&name) {
                out.push(json!({ "name": name, "size": e.metadata().map(|m| m.len()).unwrap_or(0) }));
            }
        }
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Json(json!(out)))
}

async fn iso_upload(Path(file): Path<String>, body: Body) -> ApiResult<Value> {
    if !valid_iso_name(&file) {
        return Err(bad("Nom de fichier invalide : un fichier .iso (lettres, chiffres, . _ - +)"));
    }
    if storage::load()?.data.is_empty() {
        return Err(bad("Crée d'abord le pool de stockage"));
    }
    // /srv/pool/isos peut se trouver dans un partage : aucun lien n'est suivi (safefs).
    exec::mkdir(ISO_DIR)?;
    let dir = crate::safefs::Dir::open(&exec::path(storage::POOL), &["isos"])?;
    let part = random_part();
    let mut f = tokio::fs::File::from_std(dir.create_new(&part, 0o644)?);
    let mut stream = body.into_data_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let c = match chunk {
            Ok(c) => c,
            Err(e) => {
                let _ = dir.remove(&part);
                return Err(AppError::from(anyhow::anyhow!("envoi interrompu : {e}")));
            }
        };
        total += c.len() as u64;
        if total > MAX_ISO {
            let _ = dir.remove(&part);
            return Err(bad("ISO trop grosse (16 Gio max)"));
        }
        f.write_all(&c).await?;
    }
    f.flush().await?;
    drop(f);
    dir.rename(&part, &dir, &file)?;
    Ok(Json(json!({ "ok": true, "size": total })))
}

/// Nom de fichier temporaire imprévisible (personne ne peut y placer un lien à l'avance).
fn random_part() -> String {
    use rand::RngCore;
    let mut b = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut b);
    format!(".privanas-part-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

#[derive(Deserialize)]
struct UrlReq {
    url: String,
}

async fn iso_download(State(s): State<AppState>, Json(r): Json<UrlReq>) -> ApiResult<Value> {
    let url = r.url.trim().to_string();
    let ok = (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() <= 500
        && url.chars().all(|c| c.is_ascii_graphic() && !"\"'`\\<>".contains(c));
    if !ok {
        return Err(bad("URL invalide"));
    }
    let name = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
    if !valid_iso_name(&name) {
        return Err(bad("L'URL doit pointer vers un fichier .iso"));
    }
    exec::mkdir(ISO_DIR)?;
    let part = exec::path(&format!("{ISO_DIR}/{}", random_part())).to_string_lossy().into_owned();
    let final_path = format!("{ISO_DIR}/{name}");
    let part2 = part.clone();
    let after: crate::jobs::After = Box::pin(async move {
        if exec::dry_run() {
            exec::write_file(&final_path, "simulation")?;
        } else {
            std::fs::rename(&part2, exec::path(&final_path))?;
        }
        Ok(format!("ISO enregistrée : {final_path}"))
    });
    let id = s.jobs.spawn_then(
        &format!("ISO {name} : téléchargement"),
        "curl",
        vec!["-fL".into(), "-sS".into(), "--proto".into(), "=http,https".into(), "-o".into(), part, url],
        Some(after),
    );
    Ok(Json(json!({ "job": id })))
}

async fn iso_delete(Path(file): Path<String>) -> ApiResult<Value> {
    if !valid_iso_name(&file) {
        return Err(bad("Nom invalide"));
    }
    if load()?.iter().any(|m| m.iso.as_deref() == Some(file.as_str())) {
        return Err(bad("Cette ISO est montée dans une VM : éjecte-la d'abord"));
    }
    std::fs::remove_file(exec::path(&format!("{ISO_DIR}/{file}"))).map_err(|_| bad("ISO introuvable"))?;
    Ok(Json(json!({ "ok": true })))
}

/* ---------- Console écran (VNC relayé en WebSocket) ---------- */

async fn vnc_port(name: &str) -> Result<u16> {
    let out = virsh(&["vncdisplay", name]).await?;
    // « 127.0.0.1:0 » ou « :0 » → 5900 + n
    let n: u16 = out.trim().rsplit(':').next().unwrap_or("").parse().map_err(|_| anyhow::anyhow!("écran VNC indisponible (VM éteinte ?)"))?;
    Ok(5900 + n)
}

async fn vnc(
    Extension(who): Extension<Identity>,
    Extension(via): Extension<crate::auth::AuthVia>,
    Path(name): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, AppError> {
    if !matches!(who, Identity::Admin) {
        return Err(AppError::new(StatusCode::FORBIDDEN, "Réservé à l'administrateur"));
    }
    // Un jeton d'appareil, même admin, ne peut pas ouvrir l'écran d'une VM.
    if !matches!(via, crate::auth::AuthVia::Cookie) {
        return Err(AppError::new(StatusCode::FORBIDDEN, "Écran VNC réservé à l'interface web"));
    }
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let origin_ok = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok())
        .map(|o| o == format!("http://{host}") || o == format!("https://{host}")).unwrap_or(false);
    if !origin_ok {
        return Err(AppError::new(StatusCode::FORBIDDEN, "Origine refusée"));
    }
    if !load()?.iter().any(|m| m.name == name) {
        return Err(AppError::new(StatusCode::NOT_FOUND, "VM introuvable"));
    }
    let port = if exec::dry_run() { 0 } else { vnc_port(&name).await? };
    Ok(ws.protocols(["binary"]).on_upgrade(move |s| relay(s, port)))
}

async fn relay(mut socket: WebSocket, port: u16) {
    if port == 0 {
        let _ = socket.send(Message::Close(None)).await;
        return;
    }
    let tcp = match tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(("127.0.0.1", port))).await {
        Ok(Ok(t)) => t,
        _ => {
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    let (mut rd, mut wr) = tcp.into_split();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            n = rd.read(&mut buf) => match n {
                Ok(0) | Err(_) => break,
                Ok(n) => if socket.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() { break },
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(b))) => if wr.write_all(&b).await.is_err() { break },
                Some(Ok(Message::Text(t))) => if wr.write_all(t.as_bytes()).await.is_err() { break },
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vm() -> VmMeta {
        VmMeta { name: "debian".into(), vcpus: 2, memory_mb: 2048, disk_gb: 20, iso: Some("debian-13.iso".into()), uefi: false, windows: false, autostart: true, net: VmNet::default() }
    }

    #[test]
    fn xml() {
        let x = domain_xml(&vm(), true);
        assert!(x.contains("<domain type='kvm'>") && x.contains("host-passthrough"));
        assert!(x.contains("bus='virtio'") && x.contains("source network='default'"));
        assert!(x.contains("listen='127.0.0.1'"));
        let mut w = vm();
        w.windows = true;
        w.uefi = true;
        w.net = VmNet { mode: "lan".into(), link: "eno1".into() };
        let x = domain_xml(&w, false);
        assert!(x.contains("<domain type='qemu'>") && !x.contains("host-passthrough"));
        assert!(x.contains("firmware='efi'") && x.contains("e1000e") && x.contains("type='direct'") && x.contains("dev='eno1'"));
        assert!(valid_iso_name("debian-13.2.0-amd64-netinst.iso"));
        assert!(!valid_iso_name("../x.iso") && !valid_iso_name("x.img"));
    }
}
