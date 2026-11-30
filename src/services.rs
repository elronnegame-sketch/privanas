//! Services système pilotables depuis l'interface (liste blanche).

use axum::{extract::Path, routing::{get, post}, Json, Router};
use serde_json::{json, Value};

use crate::error::{bad, ApiResult};
use crate::{exec, AppState};

const SERVICES: &[(&str, &str)] = &[
    ("smbd", "Partage Windows / macOS (SMB)"),
    ("nmbd", "Nom NetBIOS (anciens clients Windows)"),
    ("wsdd2", "Découverte réseau Windows (WS-Discovery)"),
    ("avahi-daemon", "Découverte réseau macOS / Linux (mDNS)"),
    ("nfs-server", "Partage Linux (NFS)"),
    ("ssh", "Accès SSH"),
    ("lxc-net", "Réseau des conteneurs (pont lxcbr0 + NAT)"),
    ("lxc", "Démarrage automatique des conteneurs"),
    ("smartmontools", "Surveillance SMART des disques"),
];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/services", get(list))
        .route("/api/services/{name}/{action}", post(control))
}

async fn state(name: &str) -> (String, String) {
    if exec::dry_run() {
        let active = if name == "nfs-server" { "inactive" } else { "active" };
        return (active.into(), if active == "active" { "enabled" } else { "disabled" }.into());
    }
    let a = exec::run("systemctl", &["is-active", name]).await.map(|o| o.stdout.trim().to_string()).unwrap_or_default();
    let e = exec::run("systemctl", &["is-enabled", name]).await.map(|o| o.stdout.trim().to_string()).unwrap_or_default();
    (a, e)
}

async fn list() -> ApiResult<Value> {
    let mut out = Vec::new();
    for (name, desc) in SERVICES {
        let (active, enabled) = state(name).await;
        out.push(json!({ "name": name, "description": desc, "active": active, "enabled": enabled }));
    }
    Ok(Json(json!(out)))
}

async fn control(Path((name, action)): Path<(String, String)>) -> ApiResult<Value> {
    if !SERVICES.iter().any(|(n, _)| *n == name) {
        return Err(bad("Service non géré"));
    }
    let args: Vec<&str> = match action.as_str() {
        "start" | "stop" | "restart" => vec![action.as_str(), name.as_str()],
        "enable" => vec!["enable", "--now", name.as_str()],
        "disable" => vec!["disable", "--now", name.as_str()],
        _ => return Err(bad("Action inconnue")),
    };
    exec::check("systemctl", &args).await?;
    Ok(Json(json!({ "ok": true })))
}
