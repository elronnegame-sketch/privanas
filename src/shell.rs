//! Terminal root dans le navigateur : un pseudo-terminal (PTY) relié à xterm.js par WebSocket.
//!
//! Protocole (messages texte du navigateur) :
//!   « 0<données> »                       frappe clavier
//!   « 1{"cols":120,"rows":30} »          redimensionnement
//! Le serveur renvoie la sortie du terminal en messages binaires.
//!
//! Réservé à l'administrateur (session web). L'en-tête Origin doit correspondre à l'hôte,
//! pour qu'une autre page ne puisse pas ouvrir de shell à ta place.

use std::io::{Read, Write};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Query,
    },
    http::{header, HeaderMap, StatusCode},
    response::Response,
    routing::get,
    Extension, Router,
};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::Deserialize;

use crate::auth::{AuthVia, Identity};
use crate::error::AppError;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/shell", get(shell))
}

#[derive(Deserialize)]
struct ShellQ {
    /// Conteneur LXC dans lequel ouvrir la console (sinon : le NAS).
    #[serde(default)]
    ct: Option<String>,
    /// VM dont on ouvre la console série.
    #[serde(default)]
    vm: Option<String>,
}

/// Où ouvrir la console.
enum Target {
    Host,
    Container(String),
    Vm(String),
}

#[derive(Deserialize)]
struct Resize {
    cols: u16,
    rows: u16,
}

fn same_origin(headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    match headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        // Les navigateurs envoient toujours Origin sur un WebSocket : on exige qu'il corresponde.
        Some(o) => o == format!("http://{host}") || o == format!("https://{host}"),
        None => false,
    }
}

async fn shell(
    Extension(who): Extension<Identity>,
    Extension(via): Extension<AuthVia>,
    Query(q): Query<ShellQ>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, AppError> {
    if !matches!(who, Identity::Admin) {
        return Err(AppError::new(StatusCode::FORBIDDEN, "Réservé à l'administrateur"));
    }
    // Un jeton d'appareil, même admin, ne peut pas ouvrir de terminal root.
    if !matches!(via, AuthVia::Cookie) {
        return Err(AppError::new(StatusCode::FORBIDDEN, "Terminal réservé à l'interface web"));
    }
    if !same_origin(&headers) {
        return Err(AppError::new(StatusCode::FORBIDDEN, "Origine refusée"));
    }
    let target = match (q.ct, q.vm) {
        (Some(ct), _) => {
            if !crate::containers::exists(&ct) {
                return Err(AppError::new(StatusCode::NOT_FOUND, "Conteneur introuvable"));
            }
            tracing::warn!("ouverture de la console du conteneur {ct} depuis l'interface web");
            Target::Container(ct)
        }
        (None, Some(vm)) => {
            if !exec_vm_exists(&vm) {
                return Err(AppError::new(StatusCode::NOT_FOUND, "VM introuvable"));
            }
            tracing::warn!("ouverture de la console série de la VM {vm} depuis l'interface web");
            Target::Vm(vm)
        }
        (None, None) => {
            tracing::warn!("ouverture d'un terminal root depuis l'interface web");
            Target::Host
        }
    };
    Ok(ws.on_upgrade(move |s| run(s, target)))
}

fn exec_vm_exists(name: &str) -> bool {
    crate::exec::is_simple_name(name, 32)
        && crate::exec::read_json::<Vec<serde_json::Value>>("/etc/privanas/vms.json")
            .ok()
            .flatten()
            .unwrap_or_default()
            .iter()
            .any(|v| v["name"] == name)
}

async fn run(mut socket: WebSocket, target: Target) {
    if let Err(e) = session(&mut socket, target).await {
        let _ = socket.send(Message::Text(format!("\r\n[PrivaNAS] terminal indisponible : {e:#}\r\n").into())).await;
    }
    let _ = socket.send(Message::Close(None)).await;
    tracing::info!("terminal web fermé");
}

async fn session(socket: &mut WebSocket, target: Target) -> anyhow::Result<()> {
    let pty = native_pty_system();
    let pair = pty.openpty(PtySize { rows: 30, cols: 100, pixel_width: 0, pixel_height: 0 })?;
    let cmd = if cfg!(windows) {
        CommandBuilder::new("powershell.exe")
    } else if let Target::Container(name) = &target {
        // Shell par défaut du conteneur, avec un environnement propre.
        let mut c = CommandBuilder::new("lxc-attach");
        for a in ["-n", name.as_str(), "--clear-env", "--set-var", "TERM=xterm-256color", "--set-var", "HOME=/root",
                  "--set-var", "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"] {
            c.arg(a);
        }
        c
    } else if let Target::Vm(name) = &target {
        // Console série de la VM (Ctrl+] pour la quitter).
        let mut c = CommandBuilder::new("virsh");
        c.args(["console", name.as_str(), "--force"]);
        c.env("TERM", "xterm-256color");
        c
    } else {
        let mut c = CommandBuilder::new("/bin/bash");
        c.arg("-l");
        c.env("TERM", "xterm-256color");
        c.env("LANG", "fr_FR.UTF-8");
        c.cwd("/root");
        c
    };
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;

    // Lecture bloquante du PTY dans un fil dédié, transmise à la boucle asynchrone.
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    loop {
        tokio::select! {
            out = rx.recv() => match out {
                Some(data) => {
                    if socket.send(Message::Binary(data.into())).await.is_err() {
                        break;
                    }
                }
                None => break, // le shell s'est terminé (exit)
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(t))) => {
                    let t = t.as_str();
                    if let Some(data) = t.strip_prefix('0') {
                        writer.write_all(data.as_bytes())?;
                        writer.flush()?;
                    } else if let Some(j) = t.strip_prefix('1') {
                        if let Ok(r) = serde_json::from_str::<Resize>(j) {
                            let size = PtySize { rows: r.rows.clamp(5, 500), cols: r.cols.clamp(10, 1000), pixel_width: 0, pixel_height: 0 };
                            let _ = pair.master.resize(size);
                        }
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_check() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "192.168.1.42".parse().unwrap());
        assert!(!same_origin(&h)); // pas d'Origin
        h.insert(header::ORIGIN, "http://192.168.1.42".parse().unwrap());
        assert!(same_origin(&h));
        h.insert(header::ORIGIN, "http://evil.example".parse().unwrap());
        assert!(!same_origin(&h));
    }
}
