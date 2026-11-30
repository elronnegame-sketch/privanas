//! PrivaNAS — démon de gestion NAS.
//!
//! Sert l'interface web et l'API REST qui pilotent un système Debian :
//! disques, pool mergerfs, parité SnapRAID, partages Samba/NFS, utilisateurs, services.
//!
//! Hors Linux (ou avec PRIVANAS_DRY_RUN=1), le démon tourne en mode simulation :
//! aucune commande système n'est lancée, les fichiers générés vont dans ./dev-root.

mod auth;
mod containers;
mod ctnet;
mod devices;
mod disks;
mod error;
mod exec;
mod files;
mod images;
mod jobs;
mod metrics;
mod netcfg;
mod proxmox;
mod services;
mod safefs;
mod shares;
mod shell;
mod storage;
mod system;
mod tls;
mod updates;
mod users;
mod vms;
mod web;

use std::sync::Arc;

use axum::{middleware, Router};

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

pub struct Inner {
    pub sessions: auth::Sessions,
    pub devices: devices::Devices,
    pub jobs: jobs::Jobs,
    pub metrics: metrics::Metrics,
    pub sys: std::sync::Mutex<sysinfo::System>,
    /// Sérialise les écritures de configuration (fstab, smb.conf, exports…).
    pub cfg_lock: tokio::sync::Mutex<()>,
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_target(false).init();

    // Sous-commandes (sans argument : le démon).
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--version") | Some("-V") => {
            println!("privanasd {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("net-rollback") => {
            // Lancé par le minuteur systemd quand un changement réseau n'a pas été confirmé.
            let msg = netcfg::rollback().await?;
            tracing::warn!("{msg}");
            return Ok(());
        }
        Some(other) => anyhow::bail!("option inconnue : {other} (options : --version, net-rollback)"),
    }

    let listen = std::env::var("PRIVANAS_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".into());
    if exec::dry_run() {
        tracing::warn!("mode simulation : aucune commande système, fichiers écrits dans ./dev-root");
    }

    let state = AppState(Arc::new(Inner {
        sessions: auth::Sessions::default(),
        devices: devices::Devices::default(),
        jobs: jobs::Jobs::default(),
        metrics: metrics::Metrics::default(),
        sys: std::sync::Mutex::new(sysinfo::System::new_all()),
        cfg_lock: tokio::sync::Mutex::new(()),
    }));

    // Routes protégées par session.
    let api = Router::new()
        .merge(auth::protected_routes())
        .merge(system::routes())
        .merge(disks::routes())
        .merge(storage::routes())
        .merge(shares::routes())
        .merge(users::routes())
        .merge(services::routes())
        .merge(jobs::routes())
        .merge(containers::routes())
        .merge(images::routes())
        .merge(metrics::routes())
        .merge(proxmox::routes())
        .merge(devices::routes())
        .merge(files::routes())
        .merge(updates::routes())
        .merge(shell::routes())
        .merge(netcfg::routes())
        .merge(vms::routes())
        .route_layer(middleware::from_fn_with_state(state.clone(), auth::require));

    metrics::spawn(state.clone());
    system::ensure_avahi();
    updates::spawn_auto();
    tokio::spawn(storage::sync_pool_dropins_at_boot());
    // Redirections de ports des conteneurs (les règles nftables ne survivent pas à un redémarrage).
    tokio::spawn(async {
        netcfg::apply_firewall_at_boot().await;
        if let Err(e) = containers::apply_all_forwards().await {
            tracing::warn!("redirections de ports : {e:#}");
        }
    });

    let app = Router::new()
        .merge(auth::public_routes())
        .merge(devices::public_routes())
        .merge(api)
        .merge(web::routes())
        .layer(middleware::from_fn(auth::guard))
        .with_state(state);

    // HTTPS en plus du HTTP (un échec ici ne bloque jamais l'interface en HTTP).
    if let Some(tls_listen) = tls::listen_addr() {
        match tls::acceptor() {
            Ok(acceptor) => match tokio::net::TcpListener::bind(&tls_listen).await {
                Ok(l) => {
                    tracing::info!("PrivaNAS écoute sur https://{tls_listen}");
                    let https_app = app.clone().layer(middleware::from_fn(tls::mark_https));
                    tokio::spawn(tls::serve(l, acceptor, https_app));
                }
                Err(e) => tracing::warn!("HTTPS désactivé : impossible d'écouter sur {tls_listen} : {e}"),
            },
            Err(e) => tracing::warn!("HTTPS désactivé : {e:#}"),
        }
    }

    let listener = tokio::net::TcpListener::bind(&listen).await?;
    tracing::info!("PrivaNAS écoute sur http://{listen}");
    axum::serve(listener, app).await?;
    Ok(())
}
