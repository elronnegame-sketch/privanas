//! Inventaire des disques (lsblk), santé SMART (smartctl) et formatage.

use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{bad, ApiResult};
use crate::{exec, storage, AppState};

#[derive(Serialize, Clone)]
pub struct Partition {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub fstype: Option<String>,
    pub label: Option<String>,
    pub uuid: Option<String>,
    pub mountpoint: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct Disk {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub rotational: bool,
    pub transport: Option<String>,
    /// Disque qui porte le système (/, /boot, swap) : jamais formatable.
    pub system: bool,
    pub partitions: Vec<Partition>,
}

const MOCK_LSBLK: &str = r#"{"blockdevices":[
 {"name":"sda","size":256060514304,"type":"disk","model":"Samsung SSD 870 EVO","serial":"S6PNNS0T1","rota":false,"tran":"sata","children":[
   {"name":"sda1","size":536870912,"type":"part","fstype":"vfat","uuid":"A1B2-C3D4","mountpoint":"/boot/efi"},
   {"name":"sda2","size":255522586112,"type":"part","fstype":"ext4","uuid":"0f5e-root","mountpoint":"/"}]},
 {"name":"sdb","size":4000787030016,"type":"disk","model":"WDC WD40EFRX-68N32N0","serial":"WD-WCC7K1","rota":true,"tran":"sata","children":[
   {"name":"sdb1","size":4000785104896,"type":"part","fstype":"ext4","label":"data1","uuid":"11111111-1111-1111-1111-111111111111","mountpoint":null}]},
 {"name":"sdc","size":4000787030016,"type":"disk","model":"WDC WD40EFRX-68N32N0","serial":"WD-WCC7K2","rota":true,"tran":"sata","children":[
   {"name":"sdc1","size":4000785104896,"type":"part","fstype":"ext4","label":"data2","uuid":"22222222-2222-2222-2222-222222222222","mountpoint":null}]},
 {"name":"sdd","size":8001563222016,"type":"disk","model":"ST8000VN004-2M2101","serial":"ZA1XYZ","rota":true,"tran":"sata","children":[
   {"name":"sdd1","size":8001561296896,"type":"part","fstype":"ext4","label":"parity1","uuid":"33333333-3333-3333-3333-333333333333","mountpoint":null}]},
 {"name":"sde","size":8001563222016,"type":"disk","model":"ST8000VN004-2M2101","serial":"ZA1ABC","rota":true,"tran":"usb"}
]}"#;

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty()).map(String::from)
}

fn n(v: &Value, k: &str) -> u64 {
    match v.get(k) {
        Some(Value::Number(x)) => x.as_u64().unwrap_or(0),
        Some(Value::String(x)) => x.parse().unwrap_or(0),
        _ => 0,
    }
}

fn b(v: &Value, k: &str) -> bool {
    match v.get(k) {
        Some(Value::Bool(x)) => *x,
        Some(Value::String(x)) => x == "1",
        Some(Value::Number(x)) => x.as_u64() == Some(1),
        _ => false,
    }
}

fn mountpoint(v: &Value) -> Option<String> {
    s(v, "mountpoint").or_else(|| {
        v.get("mountpoints")?.as_array()?.iter().filter_map(|m| m.as_str()).find(|m| !m.is_empty()).map(String::from)
    })
}

fn is_system_mount(m: &str) -> bool {
    m == "/" || m.starts_with("/boot") || m == "[SWAP]" || m == "/usr" || m == "/var"
}

pub async fn list_disks() -> anyhow::Result<Vec<Disk>> {
    let raw = if exec::dry_run() {
        MOCK_LSBLK.to_string()
    } else {
        exec::check(
            "lsblk",
            &["-J", "-b", "-o", "NAME,SIZE,TYPE,MODEL,SERIAL,ROTA,TRAN,FSTYPE,LABEL,UUID,MOUNTPOINT"],
        )
        .await?
    };
    let v: Value = serde_json::from_str(&raw)?;
    let mut disks = Vec::new();
    for d in v["blockdevices"].as_array().into_iter().flatten() {
        if s(d, "type").as_deref() != Some("disk") {
            continue;
        }
        let name = s(d, "name").unwrap_or_default();
        // Ignore les périphériques virtuels sans intérêt pour un NAS.
        if name.starts_with("loop") || name.starts_with("zram") || name.starts_with("sr") {
            continue;
        }
        let mut parts = Vec::new();
        let mut system = mountpoint(d).map(|m| is_system_mount(&m)).unwrap_or(false);
        for p in d["children"].as_array().into_iter().flatten() {
            let mp = mountpoint(p);
            // Partition chiffrée/LVM : un enfant monté sur / rend aussi le disque « système ».
            let child_mounts: Vec<String> =
                p["children"].as_array().into_iter().flatten().filter_map(mountpoint).collect();
            if mp.iter().chain(child_mounts.iter()).any(|m| is_system_mount(m)) {
                system = true;
            }
            let pname = s(p, "name").unwrap_or_default();
            parts.push(Partition {
                path: format!("/dev/{pname}"),
                name: pname,
                size: n(p, "size"),
                fstype: s(p, "fstype"),
                label: s(p, "label"),
                uuid: s(p, "uuid"),
                mountpoint: mp,
            });
        }
        disks.push(Disk {
            path: format!("/dev/{name}"),
            name,
            size: n(d, "size"),
            model: s(d, "model"),
            serial: s(d, "serial"),
            rotational: b(d, "rota"),
            transport: s(d, "tran"),
            system,
            partitions: parts,
        });
    }
    Ok(disks)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/disks", get(list))
        .route("/api/disks/{name}/smart", get(smart))
        .route("/api/disks/{name}/format", post(format))
}

async fn list() -> ApiResult<Value> {
    let disks = list_disks().await?;
    let cfg = storage::load()?;
    let out: Vec<Value> = disks
        .into_iter()
        .map(|d| {
            let role = d
                .partitions
                .iter()
                .filter_map(|p| p.uuid.as_deref())
                .find_map(|u| cfg.role_of(u))
                .unwrap_or("none");
            let mut v = serde_json::to_value(&d).unwrap();
            v["role"] = json!(role);
            v
        })
        .collect();
    Ok(Json(json!(out)))
}

async fn find_disk(name: &str) -> Result<Disk, crate::error::AppError> {
    list_disks()
        .await?
        .into_iter()
        .find(|d| d.name == name)
        .ok_or_else(|| bad(format!("Disque {name} introuvable")))
}

async fn smart(Path(name): Path<String>) -> ApiResult<Value> {
    let disk = find_disk(&name).await?;
    if exec::dry_run() {
        return Ok(Json(json!({
            "available": true, "passed": true, "temperature": 34, "power_on_hours": 18234,
            "reallocated": 0, "pending": 0, "uncorrectable": 0, "model": disk.model,
        })));
    }
    // smartctl utilise des bits du code de sortie pour signaler des alertes : on lit le JSON quoi qu'il arrive.
    let out = exec::run("smartctl", &["-j", "-a", &disk.path]).await?;
    let v: Value = serde_json::from_str(&out.stdout).unwrap_or(Value::Null);
    let attr = |id: u64| -> Option<u64> {
        v["ata_smart_attributes"]["table"]
            .as_array()?
            .iter()
            .find(|a| a["id"].as_u64() == Some(id))?["raw"]["value"]
            .as_u64()
    };
    Ok(Json(json!({
        "available": v["smart_status"].is_object(),
        "passed": v["smart_status"]["passed"].as_bool(),
        "temperature": v["temperature"]["current"].as_u64(),
        "power_on_hours": v["power_on_time"]["hours"].as_u64(),
        "reallocated": attr(5),
        "pending": attr(197),
        "uncorrectable": attr(198),
        "model": v["model_name"].as_str(),
        "messages": v["smartctl"]["messages"],
    })))
}

#[derive(Deserialize)]
struct FormatReq {
    fs: String,
    label: String,
    /// Doit être égal au nom du disque (confirmation explicite).
    confirm: String,
}

async fn format(State(st): State<AppState>, Path(name): Path<String>, Json(r): Json<FormatReq>) -> ApiResult<Value> {
    let _g = st.cfg_lock.lock().await;
    let disk = find_disk(&name).await?;
    if r.confirm != disk.name {
        return Err(bad("Confirmation incorrecte : tape le nom exact du disque"));
    }
    if disk.system {
        return Err(bad("Ce disque contient le système, il ne peut pas être formaté"));
    }
    let cfg = storage::load()?;
    if disk.partitions.iter().filter_map(|p| p.uuid.as_deref()).any(|u| cfg.role_of(u).is_some()) {
        return Err(bad("Retire d'abord ce disque du pool de stockage"));
    }
    if disk.partitions.iter().any(|p| p.mountpoint.is_some()) {
        return Err(bad("Une partition de ce disque est montée : démonte-la avant"));
    }
    if !exec::is_simple_name(&r.label, 16) {
        return Err(bad("Étiquette invalide (16 caractères max : lettres, chiffres, _ et -)"));
    }
    // Tout vérifier AVANT d'effacer le disque.
    if r.fs != "ext4" && r.fs != "xfs" {
        return Err(bad("Système de fichiers non pris en charge (ext4 ou xfs)"));
    }
    if r.fs == "xfs" && r.label.len() > 12 {
        return Err(bad("Étiquette XFS : 12 caractères maximum"));
    }
    let dev = disk.path.as_str();
    let part = if disk.name.ends_with(|c: char| c.is_ascii_digit()) {
        format!("{dev}p1") // nvme0n1 -> nvme0n1p1
    } else {
        format!("{dev}1")
    };

    exec::check("wipefs", &["-a", dev]).await?;
    exec::check("parted", &["-s", dev, "mklabel", "gpt", "mkpart", "primary", "1MiB", "100%"]).await?;
    let _ = exec::run("partprobe", &[dev]).await;
    let _ = exec::run("udevadm", &["settle"]).await;
    match r.fs.as_str() {
        // -m 0 : pas de blocs réservés à root sur un disque de données.
        "ext4" => exec::check("mkfs.ext4", &["-F", "-m", "0", "-L", &r.label, &part]).await?,
        "xfs" => exec::check("mkfs.xfs", &["-f", "-L", &r.label, &part]).await?,
        _ => return Err(bad("Système de fichiers non pris en charge (ext4 ou xfs)")),
    };
    Ok(Json(json!({ "ok": true, "partition": part })))
}
