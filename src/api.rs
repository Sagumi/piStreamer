use crate::db::{now, Media, MEDIA_COLS, MEDIA_FROM};
use crate::{auth, hls, stream, subs, thumbs, AppState};
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{middleware, Json, Router};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tower_http::trace::TraceLayer;

const INDEX_HTML: &str = include_str!("../web/index.html");

pub fn router(st: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(|| async { Html(INDEX_HTML) }))
        .route("/api/status", get(status))
        .route("/api/libraries", get(libraries))
        .route("/api/home", get(home))
        .route("/api/media", get(list_media))
        .route("/api/media/{id}", get(media_detail))
        .route("/api/media/{id}/direct", get(stream::direct))
        .route("/api/media/{id}/stream", get(stream::stream))
        .route("/api/media/{id}/keyframe", get(stream::keyframe))
        .route("/api/media/{id}/hls", post(hls::create))
        .route("/api/hls/{sid}/index.m3u8", get(hls::playlist))
        .route("/api/hls/{sid}/stop", post(hls::stop))
        .route("/api/hls/{sid}/{file}", get(hls::segment))
        .route("/api/media/{id}/thumb", get(thumbs::thumb))
        .route("/api/media/{id}/backdrop", get(thumbs::backdrop))
        .route("/api/photo/{name}", get(thumbs::photo))
        .route("/api/media/{id}/subtitles/{idx}", get(subs::serve))
        .route("/api/media/{id}/progress", put(set_progress))
        .route("/api/favorites", put(set_favorite))
        .route("/api/scan", post(scan))
        .layer(middleware::from_fn_with_state(st.clone(), auth::require))
        .layer(TraceLayer::new_for_http())
        .with_state(st)
}

pub enum ApiError {
    NotFound,
    Bad(String),
    Busy(String),
    Internal(anyhow::Error),
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError::Internal(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (code, msg) = match self {
            ApiError::NotFound => (StatusCode::NOT_FOUND, "not found".to_string()),
            ApiError::Bad(m) => (StatusCode::BAD_REQUEST, m),
            ApiError::Busy(m) => (StatusCode::SERVICE_UNAVAILABLE, m),
            ApiError::Internal(e) => {
                tracing::error!("{e:#}");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal error".to_string())
            }
        };
        (code, Json(json!({ "error": msg }))).into_response()
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

async fn status(State(st): State<Arc<AppState>>) -> ApiResult<Value> {
    let total: i64 = st.db.call(|c| Ok(c.query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))?)).await?;
    Ok(Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "scanning": st.scanning.load(Ordering::SeqCst),
        "items": total,
        "ffmpeg": st.ffmpeg_ok,
        "ffprobe": st.ffprobe_ok,
        "encoder": st.cfg.transcode.video_encoder,
        "tmdb": st.tmdb.is_some(),
    })))
}

#[derive(Serialize)]
struct LibraryInfo {
    name: String,
    kind: &'static str,
    count: i64,
    online: bool,
}

async fn libraries(State(st): State<Arc<AppState>>) -> ApiResult<Vec<LibraryInfo>> {
    let counts: std::collections::HashMap<String, i64> = st
        .db
        .call(|c| {
            Ok(c.prepare("SELECT library, COUNT(*) FROM media GROUP BY library")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    Ok(Json(
        st.cfg
            .libraries
            .iter()
            .map(|l| LibraryInfo {
                name: l.name.clone(),
                kind: l.kind.as_str(),
                count: counts.get(&l.name).copied().unwrap_or(0),
                online: l.path.is_dir(),
            })
            .collect(),
    ))
}

async fn query_media(st: &AppState, where_sql: &'static str, args: Vec<String>, tail: &'static str) -> Result<Vec<Media>, ApiError> {
    Ok(st
        .db
        .call(move |c| {
            let sql = format!("SELECT {MEDIA_COLS} {MEDIA_FROM} WHERE {where_sql} {tail}");
            let mut stmt = c.prepare_cached(&sql)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(args.iter()), Media::from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await?)
}

#[derive(Serialize)]
struct Home {
    #[serde(rename = "continue")]
    continue_watching: Vec<Media>,
    recent: Vec<Media>,
    /// Newest first: movies, and for each show one of its episodes (the first) to stand for it.
    favorites: Vec<Media>,
}

async fn home(State(st): State<Arc<AppState>>) -> ApiResult<Home> {
    let continue_watching = query_media(
        &st,
        // Video only: a half-played song isn't something to "continue watching".
        "p.watched = 0 AND p.position > 0 AND m.kind != 'track'",
        vec![],
        "ORDER BY p.updated_at DESC LIMIT 20",
    )
    .await?;
    let recent = query_media(&st, "m.kind != 'track'", vec![], "ORDER BY m.added_at DESC, m.id DESC LIMIT 30").await?;
    let favorites = query_media(
        &st,
        "m.id IN (SELECT media_id FROM favorite WHERE media_id IS NOT NULL) \
         OR m.id IN (SELECT (SELECT e.id FROM media e WHERE e.library = f.library AND e.show = f.show \
                     AND e.kind != 'track' ORDER BY e.season IS NULL, e.season, e.episode, e.title LIMIT 1) \
                     FROM favorite f WHERE f.show IS NOT NULL)",
        vec![],
        "ORDER BY (SELECT MAX(f.added_at) FROM favorite f WHERE f.media_id = m.id \
                   OR (f.show IS NOT NULL AND f.library = m.library AND f.show = m.show)) DESC",
    )
    .await?;
    Ok(Json(Home { continue_watching, recent, favorites }))
}

#[derive(Deserialize)]
struct ListQuery {
    library: Option<String>,
    q: Option<String>,
}

async fn list_media(State(st): State<Arc<AppState>>, Query(q): Query<ListQuery>) -> ApiResult<Vec<Media>> {
    let tail = "ORDER BY m.title COLLATE NOCASE";
    let items = match (q.library, q.q.filter(|s| !s.trim().is_empty())) {
        (Some(lib), None) => query_media(&st, "m.library = ?1", vec![lib], tail).await?,
        (lib, Some(search)) => {
            // Case- and accent-insensitive and typo-tolerant: done in Rust (see search.rs).
            let items = query_media(&st, "?1 = '' OR m.library = ?1", vec![lib.unwrap_or_default()], "").await?;
            // CPU work (a few ms per thousand items): keep it off the async threads.
            tokio::task::spawn_blocking(move || crate::search::rank(items, &search, 300))
                .await
                .map_err(anyhow::Error::from)?
        }
        (None, None) => query_media(&st, "1", vec![], tail).await?,
    };
    Ok(Json(items))
}

async fn media_detail(State(st): State<Arc<AppState>>, Path(id): Path<i64>) -> ApiResult<Value> {
    let m = st.db.get(id).await?.ok_or(ApiError::NotFound)?;
    let decision = stream::decide(&m);
    let subtitles = subs::list(&st, &m).await;
    // Subtitles inside the file: extracted now, so they're ready when playback starts.
    if subtitles.iter().any(|s| s.embedded) {
        subs::prefetch(st.clone(), m.clone());
    }
    // Audio tracks to choose from (video files only; music has one).
    let audio = if st.ffprobe_ok && !stream::is_audio_only(&m) {
        crate::probe::audio_tracks(&st.cfg.transcode.ffprobe, &m.path, m.mtime).await
    } else {
        vec![]
    };
    // Episodes of the same show, for "next episode".
    let siblings: Vec<i64> = if m.kind == "episode" {
        let (lib, show) = (m.library.clone(), m.show.clone());
        st.db
            .call(move |c| {
                Ok(c.prepare(
                    "SELECT id FROM media WHERE library = ?1 AND show IS ?2 AND kind = 'episode' \
                     ORDER BY season, episode, title",
                )?
                .query_map(params![lib, show], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
            })
            .await?
    } else {
        vec![]
    };
    let next = siblings.iter().position(|&x| x == id).and_then(|i| siblings.get(i + 1)).copied();
    let meta = crate::metadata::get(&st, m.meta_key.clone()).await?;
    let intro = if m.show.is_some() { crate::intro::get(&st, m.id, m.mtime).await? } else { None };
    Ok(Json(json!({
        "media": m,
        "playback": decision,
        "subtitles": subtitles,
        "audio": audio,
        "next": next,
        "meta": meta,
        "intro": intro,
        "ffmpeg": st.ffmpeg_ok,
    })))
}

#[derive(Deserialize)]
struct ProgressBody {
    position: f64,
    duration: Option<f64>,
    watched: Option<bool>,
}

async fn set_progress(
    State(st): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(b): Json<ProgressBody>,
) -> Result<StatusCode, ApiError> {
    let m = st.db.get(id).await?.ok_or(ApiError::NotFound)?;
    let duration = b.duration.or(m.duration).unwrap_or(0.0);
    let watched = b.watched.unwrap_or(duration > 0.0 && b.position >= duration * 0.92);
    let position = if watched { 0.0 } else { b.position.max(0.0) };
    st.db
        .call(move |c| {
            if position < 1.0 && !watched {
                c.execute("DELETE FROM progress WHERE media_id = ?1", [id])?;
            } else {
                c.execute(
                    "INSERT INTO progress (media_id, position, watched, updated_at) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT(media_id) DO UPDATE SET position = ?2, watched = ?3, updated_at = ?4",
                    params![id, position, watched as i64, now()],
                )?;
            }
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A movie (`media_id`) or a show (`library` + `show`), and whether it's to be a favorite.
#[derive(Deserialize)]
struct FavoriteBody {
    media_id: Option<i64>,
    library: Option<String>,
    show: Option<String>,
    favorite: bool,
}

/// PUT /api/favorites: adds or removes a favorite.
async fn set_favorite(State(st): State<Arc<AppState>>, Json(b): Json<FavoriteBody>) -> Result<StatusCode, ApiError> {
    let on = b.favorite;
    match (b.media_id, b.library, b.show) {
        (Some(id), _, _) => {
            let m = st.db.get(id).await?.ok_or(ApiError::NotFound)?;
            if m.kind == "track" || m.kind == "episode" {
                return Err(ApiError::Bad("songs and episodes can't be favorites (a show can)".into()));
            }
            st.db
                .call(move |c| {
                    if on {
                        c.execute("INSERT OR IGNORE INTO favorite (media_id, added_at) VALUES (?1, ?2)", params![id, now()])?;
                    } else {
                        c.execute("DELETE FROM favorite WHERE media_id = ?1", [id])?;
                    }
                    Ok(())
                })
                .await?;
        }
        (None, Some(lib), Some(show)) if !show.is_empty() => {
            st.db
                .call(move |c| {
                    if on {
                        c.execute(
                            "INSERT OR IGNORE INTO favorite (library, show, added_at) VALUES (?1, ?2, ?3)",
                            params![lib, show, now()],
                        )?;
                    } else {
                        c.execute("DELETE FROM favorite WHERE library = ?1 AND show = ?2", params![lib, show])?;
                    }
                    Ok(())
                })
                .await?;
        }
        _ => return Err(ApiError::Bad("give media_id, or library and show".into())),
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn scan(State(st): State<Arc<AppState>>) -> impl IntoResponse {
    st.scan_requested.notify_one();
    (StatusCode::ACCEPTED, [(header::CACHE_CONTROL, "no-store")], Json(json!({ "ok": true })))
}
