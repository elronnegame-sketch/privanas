//! Tâches longues (SnapRAID, mises à jour…) lancées en arrière-plan avec leur journal.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::error::{AppError, ApiResult};
use crate::{exec, AppState};

const MAX_JOBS: usize = 50;
const MAX_LOG: usize = 256 * 1024;

/// Étape exécutée après une commande réussie ; renvoie une ligne de journal.
pub type After = std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<String>> + Send>>;

#[derive(Clone, Serialize)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub command: String,
    pub started: u64,
    pub finished: Option<u64>,
    pub ok: Option<bool>,
    pub log: String,
}

#[derive(Default)]
struct Inner {
    next: u64,
    jobs: Vec<Job>,
}

#[derive(Default, Clone)]
pub struct Jobs(Arc<Mutex<Inner>>);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Jobs {
    /// Vrai si une tâche dont le nom commence par `prefix` tourne encore.
    pub fn running(&self, prefix: &str) -> bool {
        self.0.lock().unwrap().jobs.iter().any(|j| j.finished.is_none() && j.name.starts_with(prefix))
    }

    pub fn spawn(&self, name: &str, cmd: &str, args: Vec<String>) -> u64 {
        self.spawn_then(name, cmd, args, None)
    }

    /// Comme `spawn`, puis exécute `after` si la commande a réussi (son erreur fait échouer la tâche).
    pub fn spawn_then(&self, name: &str, cmd: &str, args: Vec<String>, after: Option<After>) -> u64 {
        let id = {
            let mut g = self.0.lock().unwrap();
            g.next += 1;
            let id = g.next;
            g.jobs.push(Job {
                id,
                name: name.to_string(),
                command: format!("{cmd} {}", args.join(" ")),
                started: now(),
                finished: None,
                ok: None,
                log: String::new(),
            });
            let excess = g.jobs.len().saturating_sub(MAX_JOBS);
            g.jobs.drain(..excess);
            id
        };

        let jobs = self.clone();
        let cmd = cmd.to_string();
        tokio::spawn(async move {
            let mut ok = jobs.execute(id, &cmd, &args).await;
            if let (true, Some(after)) = (ok, after) {
                match after.await {
                    Ok(msg) => jobs.append(id, &msg),
                    Err(e) => {
                        jobs.append(id, &format!("— erreur : {e:#}"));
                        ok = false;
                    }
                }
            }
            let mut g = jobs.0.lock().unwrap();
            if let Some(j) = g.jobs.iter_mut().find(|j| j.id == id) {
                j.finished = Some(now());
                j.ok = Some(ok);
            }
        });
        id
    }

    async fn execute(&self, id: u64, cmd: &str, args: &[String]) -> bool {
        if exec::dry_run() {
            for line in ["[simulation] démarrage", "[simulation] traitement en cours…", "[simulation] terminé"] {
                self.append(id, line);
                tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            }
            return true;
        }
        let child = Command::new(cmd)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                self.append(id, &format!("Impossible de lancer {cmd} : {e}"));
                return false;
            }
        };
        let out = BufReader::new(child.stdout.take().unwrap()).lines();
        let err = BufReader::new(child.stderr.take().unwrap()).lines();
        let (a, b) = (self.clone(), self.clone());
        let t1 = tokio::spawn(async move {
            let mut out = out;
            while let Ok(Some(l)) = out.next_line().await {
                a.append(id, &l);
            }
        });
        let t2 = tokio::spawn(async move {
            let mut err = err;
            while let Ok(Some(l)) = err.next_line().await {
                b.append(id, &l);
            }
        });
        let status = child.wait().await;
        let _ = tokio::join!(t1, t2);
        match status {
            Ok(s) => {
                self.append(id, &format!("— terminé (code {})", s.code().unwrap_or(-1)));
                s.success()
            }
            Err(e) => {
                self.append(id, &format!("— erreur : {e}"));
                false
            }
        }
    }

    fn append(&self, id: u64, line: &str) {
        let mut g = self.0.lock().unwrap();
        if let Some(j) = g.jobs.iter_mut().find(|j| j.id == id) {
            j.log.push_str(line);
            j.log.push('\n');
            if j.log.len() > MAX_LOG {
                let mut cut = j.log.len() - MAX_LOG;
                while !j.log.is_char_boundary(cut) {
                    cut += 1;
                }
                j.log.drain(..cut);
            }
        }
    }

    fn list(&self) -> Vec<Job> {
        let g = self.0.lock().unwrap();
        g.jobs
            .iter()
            .rev()
            .map(|j| Job { log: String::new(), ..j.clone() })
            .collect()
    }

    fn get(&self, id: u64) -> Option<Job> {
        self.0.lock().unwrap().jobs.iter().find(|j| j.id == id).cloned()
    }
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/jobs", get(list)).route("/api/jobs/{id}", get(one))
}

async fn list(State(s): State<AppState>) -> ApiResult<Vec<Job>> {
    Ok(Json(s.jobs.list()))
}

async fn one(State(s): State<AppState>, Path(id): Path<u64>) -> ApiResult<Job> {
    s.jobs
        .get(id)
        .map(Json)
        .ok_or_else(|| AppError::new(axum::http::StatusCode::NOT_FOUND, "Tâche introuvable"))
}
