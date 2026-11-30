//! Collecte des métriques en arrière-plan (toutes les 2 s, 5 min d'historique) pour le tableau de bord.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::{extract::State, routing::get, Json, Router};
use serde_json::{json, Value};
use sysinfo::{Components, Networks, System};

use crate::error::ApiResult;
use crate::AppState;

const INTERVAL: Duration = Duration::from_secs(2);
const POINTS: usize = 150;

#[derive(Default)]
struct Data {
    /// (horodatage, % CPU global)
    cpu: VecDeque<(u64, f32)>,
    cores: Vec<f32>,
    temps: Vec<(String, f32)>,
    /// interface -> (horodatage, octets/s reçus, octets/s émis)
    net: HashMap<String, VecDeque<(u64, u64, u64)>>,
}

#[derive(Default)]
pub struct Metrics(Mutex<Data>);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn push<T>(q: &mut VecDeque<T>, v: T) {
    q.push_back(v);
    while q.len() > POINTS {
        q.pop_front();
    }
}

/// Lance la collecte en tâche de fond.
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut sys = System::new();
        let mut nets = Networks::new_with_refreshed_list();
        let mut comps = Components::new_with_refreshed_list();
        let mut last = Instant::now();
        sys.refresh_cpu_usage();
        loop {
            tokio::time::sleep(INTERVAL).await;
            sys.refresh_cpu_usage();
            nets.refresh(true);
            comps.refresh(false);
            let secs = last.elapsed().as_secs_f64().max(0.5);
            last = Instant::now();
            let ts = now();

            let mut d = state.metrics.0.lock().unwrap();
            push(&mut d.cpu, (ts, sys.global_cpu_usage()));
            d.cores = sys.cpus().iter().map(|c| c.cpu_usage()).collect();
            d.temps = comps
                .iter()
                .filter_map(|c| {
                    let t: Option<f32> = c.temperature().into();
                    t.filter(|t| t.is_finite() && *t > 0.0).map(|t| (c.label().to_string(), t))
                })
                .collect();
            for (name, data) in nets.iter() {
                if name == "lo" {
                    continue;
                }
                let q = d.net.entry(name.clone()).or_default();
                let rx = (data.received() as f64 / secs) as u64;
                let tx = (data.transmitted() as f64 / secs) as u64;
                push(q, (ts, rx, tx));
            }
        }
    });
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/metrics", get(metrics))
}

async fn metrics(State(s): State<AppState>) -> ApiResult<Value> {
    let (avail, free, total, used) = {
        let mut sys = s.sys.lock().unwrap();
        sys.refresh_memory();
        (sys.available_memory(), sys.free_memory(), sys.total_memory(), sys.used_memory())
    };
    let d = s.metrics.0.lock().unwrap();
    let mut net: Vec<Value> = d
        .net
        .iter()
        .map(|(n, h)| json!({ "name": n, "history": h.iter().map(|(t, r, x)| [*t, *r, *x]).collect::<Vec<_>>() }))
        .collect();
    net.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Json(json!({
        "cpu": d.cpu.iter().map(|(t, v)| json!([t, v])).collect::<Vec<_>>(),
        "cores": d.cores,
        "temps": d.temps.iter().map(|(l, t)| json!({ "label": l, "temp": t })).collect::<Vec<_>>(),
        "memory": {
            "total": total,
            "used": used,
            "free": free,
            // Cache noyau ≈ mémoire récupérable non comptée comme libre.
            "cache": avail.saturating_sub(free),
        },
        "net": net,
    })))
}
