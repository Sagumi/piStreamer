//! Optional HTTP Basic authentication. Browsers remember the credentials for the
//! session, and they are sent automatically with <video> and <img> requests.
//! Put the server behind HTTPS (e.g. Caddy) if you expose it outside your LAN.

use crate::AppState;
use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use std::sync::Arc;
use subtle::ConstantTimeEq;

pub async fn require(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let Some(auth) = &st.cfg.auth else {
        return next.run(req).await;
    };
    // HLS playlists/segments are authorized by their unguessable session id
    // (sessions can only be created by an authenticated request).
    if req.uri().path().starts_with("/api/hls/") {
        return next.run(req).await;
    }
    let provided = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(|v| base64::engine::general_purpose::STANDARD.decode(v.trim()).ok());
    if let Some(provided) = provided {
        let expected = format!("{}:{}", auth.username, auth.password);
        if bool::from(provided.ct_eq(expected.as_bytes())) {
            return next.run(req).await;
        }
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Basic realm=\"PiStream\", charset=\"UTF-8\"")],
        "authentication required",
    )
        .into_response()
}
