//! Interface web embarquée dans le binaire (dont xterm.js pour le terminal, licence MIT).

use axum::{http::header, response::IntoResponse, routing::get, Router};

use crate::AppState;

const INDEX: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const STYLE: &str = include_str!("../web/style.css");
const XTERM_JS: &str = include_str!("../web/vendor/xterm.js");
const XTERM_CSS: &str = include_str!("../web/vendor/xterm.css");
const XTERM_FIT: &str = include_str!("../web/vendor/addon-fit.js");
// noVNC 1.5.0 (MPL 2.0), regroupé en un fichier par esbuild : expose la classe globale RFB.
const NOVNC: &str = include_str!("../web/vendor/novnc.js");
// Polices variables (SIL OFL 1.1, licences dans web/vendor/fonts/OFL-*.txt), sous-ensemble
// latin issu des paquets npm @fontsource-variable 5.3.0 : servies localement, hors ligne.
const FONT_BRICOLAGE: &[u8] = include_bytes!("../web/vendor/fonts/bricolage-grotesque.woff2");
const FONT_HANKEN: &[u8] = include_bytes!("../web/vendor/fonts/hanken-grotesk.woff2");
const FONT_JETBRAINS: &[u8] = include_bytes!("../web/vendor/fonts/jetbrains-mono.woff2");

// Scripts : uniquement ceux servis par PrivaNAS. Styles en ligne autorisés car xterm.js
// injecte les siens ; connect-src 'self' couvre le WebSocket du terminal.
const SECURITY: [(header::HeaderName, &str); 3] = [
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::X_FRAME_OPTIONS, "DENY"),
    (
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self'; font-src 'self'; img-src 'self' data:; connect-src 'self'",
    ),
];

const JS: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const WOFF2: &str = "font/woff2";
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(|| async { ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], SECURITY, INDEX).into_response() }))
        .route("/app.js", get(|| async { ([(header::CONTENT_TYPE, JS)], SECURITY, APP_JS).into_response() }))
        .route("/style.css", get(|| async { ([(header::CONTENT_TYPE, CSS)], SECURITY, STYLE).into_response() }))
        .route("/vendor/xterm.js", get(|| async { ([(header::CONTENT_TYPE, JS)], SECURITY, XTERM_JS).into_response() }))
        .route("/vendor/xterm.css", get(|| async { ([(header::CONTENT_TYPE, CSS)], SECURITY, XTERM_CSS).into_response() }))
        .route("/vendor/addon-fit.js", get(|| async { ([(header::CONTENT_TYPE, JS)], SECURITY, XTERM_FIT).into_response() }))
        .route("/vendor/novnc.js", get(|| async { ([(header::CONTENT_TYPE, JS)], SECURITY, NOVNC).into_response() }))
        .route("/vendor/fonts/bricolage-grotesque.woff2", get(|| async { font(FONT_BRICOLAGE) }))
        .route("/vendor/fonts/hanken-grotesk.woff2", get(|| async { font(FONT_HANKEN) }))
        .route("/vendor/fonts/jetbrains-mono.woff2", get(|| async { font(FONT_JETBRAINS) }))
}

fn font(bytes: &'static [u8]) -> axum::response::Response {
    ([(header::CONTENT_TYPE, WOFF2), (header::CACHE_CONTROL, IMMUTABLE)], SECURITY, bytes).into_response()
}
