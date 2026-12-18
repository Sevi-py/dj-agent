//! HTTP + WebSocket API (see docs/API.md).

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Multipart, Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Form, Json, Router};
use dj_core::library::{ClientMessage, Job, ServerMessage, StemBackendInfo, Track};
use dj_core::protocol::{Command, CommandResult, EngineState};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{broadcast, mpsc};
use tower_http::compression::CompressionLayer;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

use crate::agent::radio;
use crate::agent::{AgentState, NewRequest, SongRequest};
use crate::app::App;
use crate::sessions::Sessions;

const MAX_UPLOAD: usize = 300 * 1024 * 1024;

pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

fn bad_request(e: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, e.to_string())
}

fn internal(e: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

pub fn router(sessions: Arc<Sessions>, web_dist: Option<PathBuf>) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
            origin.to_str().map(is_trusted_origin).unwrap_or(false)
        }))
        .allow_methods(Any)
        .allow_headers(Any);

    let api = Router::new()
        .route("/state", get(state))
        .route("/command", post(command))
        .route("/commands", post(commands))
        .route("/schema", get(schema))
        .route("/agent", get(agent_state).post(agent))
        .route("/agent/activity", get(agent_activity))
        .route("/requests", post(request_song))
        .route("/requests/{id}", delete(dismiss_request))
        .route("/line", post(line))
        .route("/tracks", get(tracks))
        .route("/tracks/upload", post(upload).layer(DefaultBodyLimit::max(MAX_UPLOAD)))
        .route("/tracks/{id}/waveform", get(waveform))
        .route("/tracks/{id}/stems", post(separate))
        .route("/library/rescan", post(rescan))
        .route("/jobs", get(jobs))
        .route("/stems/backend", get(stem_backend))
        .route("/stems/stop", post(stop_stems))
        .route("/ws", get(ws))
        .route("/audio", get(audio))
        .route("/audio/opus", get(compressed_audio))
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn(guard_origin))
        .layer(cors)
        .layer(middleware::from_fn_with_state(sessions.clone(), choose_decks));

    let mut router = Router::new().nest("/api", api);
    if let Some(dist) = web_dist {
        let index = ServeFile::new(dist.join("index.html"));
        router = router.fallback_service(ServeDir::new(dist).fallback(index));
    }
    let public = Router::new()
        .route("/radio", get(|| async { Html(include_str!("radio.html")) }))
        .route("/radio/chat", post(radio::chat).layer(DefaultBodyLimit::max(16 * 1024)))
        .route("/radio/call", post(radio::call))
        .route("/radio/phone", get(|| async { Html(include_str!("../../../calls/call.html")) }))
        .route("/radio/state", get(radio::state))
        .route("/radio/live", get(radio::live_state))
        .route("/radio/request", post(radio::submit).layer(DefaultBodyLimit::max(2048)))
        .route("/radio/audio", get(audio))
        .route("/radio/audio/opus", get(compressed_audio))
        .route("/radio/worker.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript")], include_str!("radio-worker.js")) }))
        .route("/radio/output.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript")], include_str!("radio-output.js")) }))
        .layer(CompressionLayer::new())
        .layer(Extension(sessions.root.clone()))
        .layer(middleware::from_fn(guard_origin));
    router
        .layer(middleware::from_fn_with_state(sessions.clone(), require_login))
        .merge(public)
        .route("/api/health", get(|| async { Json(serde_json::json!({ "ok": true })) }))
        .route("/login", get(|| async { Html(LOGIN) }).post(login))
        .with_state(sessions)
}

// ---------------------------------------------------------------- login

const LOGIN: &str = include_str!("login.html");

#[derive(serde::Deserialize)]
struct Login {
    password: String,
}

async fn login(State(sessions): State<Arc<Sessions>>, headers: HeaderMap, Form(form): Form<Login>) -> Response {
    let secure = headers.get("x-forwarded-proto").is_some_and(|p| p == "https");
    match sessions.login(&form.password, secure) {
        Some(cookie) => ([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response(),
        None => {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let page = LOGIN.replace("<!--error-->", "<p role=\"alert\">Wrong password. Try again.</p>");
            (StatusCode::UNAUTHORIZED, Html(page)).into_response()
        }
    }
}

async fn require_login(State(sessions): State<Arc<Sessions>>, req: Request, next: Next) -> Response {
    if sessions.signed_in(req.headers()) {
        next.run(req).await
    } else if req.uri().path() == "/" {
        Redirect::to("/radio").into_response()
    } else if req.uri().path().starts_with("/api/") {
        ApiError(StatusCode::UNAUTHORIZED, "sign in first".into()).into_response()
    } else {
        Redirect::to("/login").into_response()
    }
}

/// Hand every request the decks of its session.
async fn choose_decks(State(sessions): State<Arc<Sessions>>, mut req: Request, next: Next) -> Response {
    let Some(app) = sessions.app(req.headers()) else {
        return ApiError(StatusCode::UNAUTHORIZED, "sign in first".into()).into_response();
    };
    req.extensions_mut().insert(app);
    next.run(req).await
}

// ---------------------------------------------------------------- origin guard

/// Local dev servers, Tauri, and anything listed in DJ_ALLOWED_ORIGINS.
fn is_trusted_origin(origin: &str) -> bool {
    let host = origin.split("://").nth(1).unwrap_or("");
    let name = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host);
    matches!(name, "localhost" | "127.0.0.1" | "[::1]" | "tauri.localhost")
        || std::env::var("DJ_ALLOWED_ORIGINS")
            .map(|v| v.split(',').any(|o| o.trim().trim_end_matches('/') == origin))
            .unwrap_or(false)
}

/// Browsers send `Origin` on WebSocket upgrades and cross-site form posts, neither of
/// which CORS blocks. Reject unknown origins so random websites can't drive the decks.
async fn guard_origin(headers: HeaderMap, req: Request, next: Next) -> Response {
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        let same_host = headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|host| origin.split("://").nth(1) == Some(host));
        if !same_host && !is_trusted_origin(origin) {
            return ApiError(StatusCode::FORBIDDEN, format!("origin {origin} not allowed")).into_response();
        }
    }
    next.run(req).await
}

// ---------------------------------------------------------------- handlers

async fn state(Extension(app): Extension<Arc<App>>) -> Json<EngineState> {
    Json(app.engine.lock().peek())
}

async fn command(Extension(app): Extension<Arc<App>>, Json(cmd): Json<Command>) -> Json<CommandResult> {
    Json(app.execute(cmd))
}

async fn commands(Extension(app): Extension<Arc<App>>, Json(cmds): Json<Vec<Command>>) -> Json<Vec<CommandResult>> {
    Json(cmds.into_iter().map(|c| app.execute(c)).collect())
}

async fn agent_activity(Extension(app): Extension<Arc<App>>) -> impl IntoResponse {
    ([(header::CACHE_CONTROL, "no-store")], Json(app.agent.activity()))
}

async fn agent_state(Extension(app): Extension<Arc<App>>) -> Json<AgentState> {
    Json(app.agent.state())
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum AgentRequest {
    Message { message: String },
    Enabled { enabled: bool },
}

async fn agent(Extension(app): Extension<Arc<App>>, body: axum::body::Bytes) -> Result<Json<AgentState>, ApiError> {
    let request = serde_json::from_slice(&body)
        .map_err(|_| bad_request("expected {\"message\": string} or {\"enabled\": boolean}"))?;
    match request {
        AgentRequest::Message { message } => app.agent.message(&message).map(Json).map_err(bad_request),
        AgentRequest::Enabled { enabled } => Ok(Json(app.agent.set_enabled(&app, enabled))),
    }
}

async fn request_song(Extension(app): Extension<Arc<App>>, Json(new): Json<NewRequest>) -> Result<Json<SongRequest>, ApiError> {
    app.agent.request(&app, new).map(Json).map_err(bad_request)
}

async fn dismiss_request(Extension(app): Extension<Arc<App>>, Path(id): Path<u64>) -> Json<AgentState> {
    Json(app.agent.dismiss_request(id))
}

#[derive(serde::Deserialize)]
struct Line {
    url: String,
}

async fn line(Extension(app): Extension<Arc<App>>, Json(line): Json<Line>) -> Result<StatusCode, ApiError> {
    app.agent.line_open(&line.url).map(|()| StatusCode::NO_CONTENT).map_err(bad_request)
}

async fn schema() -> Json<serde_json::Value> {
    Json(serde_json::to_value(schemars::schema_for!(Command)).unwrap_or_default())
}

async fn tracks(Extension(app): Extension<Arc<App>>) -> Json<Vec<Track>> {
    Json(app.library.tracks())
}

async fn waveform(Extension(app): Extension<Arc<App>>, Path(id): Path<String>) -> Result<Response, ApiError> {
    // Only ids the library knows, so `id` can never be used as a path.
    if app.library.get(&id).is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, "unknown track".into()));
    }
    let bytes = app
        .library
        .waveform(&id)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "waveform not analyzed yet".into()))?;
    Ok(([(header::CONTENT_TYPE, "application/json")], bytes).into_response())
}

async fn separate(Extension(app): Extension<Arc<App>>, Path(id): Path<String>) -> Result<Json<Job>, ApiError> {
    app.start_stems(&id).map(Json).map_err(bad_request)
}

async fn rescan(Extension(app): Extension<Arc<App>>) -> Result<Json<Vec<Track>>, ApiError> {
    app.rescan().map_err(internal)?;
    Ok(Json(app.library.tracks()))
}

async fn upload(Extension(app): Extension<Arc<App>>, mut form: Multipart) -> Result<Json<Vec<Track>>, ApiError> {
    let mut saved = 0;
    while let Some(field) = form.next_field().await.map_err(bad_request)? {
        let Some(name) = field.file_name().map(str::to_string) else { continue };
        let bytes = field.bytes().await.map_err(bad_request)?;
        app.library.save_upload(&name, &bytes).map_err(bad_request)?;
        saved += 1;
    }
    if saved == 0 {
        return Err(bad_request("no files in upload"));
    }
    app.rescan().map_err(internal)?;
    Ok(Json(app.library.tracks()))
}

async fn jobs(Extension(app): Extension<Arc<App>>) -> Json<Vec<Job>> {
    Json(app.jobs())
}

async fn stem_backend(Extension(app): Extension<Arc<App>>) -> Json<StemBackendInfo> {
    Json(app.stems.info().await)
}

async fn stop_stems(Extension(app): Extension<Arc<App>>) -> Result<Json<serde_json::Value>, ApiError> {
    app.stems.stop_session().await.map_err(internal)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---------------------------------------------------------------- websocket

async fn audio(Extension(app): Extension<Arc<App>>, upgrade: WebSocketUpgrade) -> Response {
    audio_stream(app, upgrade, None)
}

async fn compressed_audio(Extension(app): Extension<Arc<App>>, upgrade: WebSocketUpgrade) -> Response {
    if app.engine.lock().sample_rate() != 48000 {
        return StatusCode::NOT_ACCEPTABLE.into_response();
    }
    let Ok(mut encoder) = opus::Encoder::new(48000, opus::Channels::Stereo, opus::Application::Audio) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let _ = encoder.set_bitrate(opus::Bitrate::Bits(160_000));
    audio_stream(app, upgrade, Some(encoder))
}

fn audio_stream(app: Arc<App>, upgrade: WebSocketUpgrade, mut codec: Option<opus::Encoder>) -> Response {
    upgrade.on_upgrade(move |mut socket| async move {
        // Assemble exact 20 ms frames across arbitrary device callback boundaries.
        let mut pcm = Vec::with_capacity(8192);
        let mut feed = app.audio.subscribe();
        loop {
            tokio::select! {
                incoming = socket.recv() => match incoming {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Text(text))) if codec.is_some() => {
                        let Ok(rate @ (32 | 48 | 64 | 96 | 128 | 160)) = text.parse::<i32>() else { break };
                        if let Some(encoder) = codec.as_mut() {
                            let _ = encoder.set_bitrate(opus::Bitrate::Bits(rate * 1000));
                        }
                    }
                    _ => break,
                },
                packet = feed.recv() => match packet {
                    Ok(bytes) => {
                        if let Some(encoder) = codec.as_mut() {
                            pcm.extend(bytes[4..].chunks_exact(2).map(|p| i16::from_le_bytes([p[0], p[1]])));
                            let mut frames = pcm.chunks_exact(960 * 2);
                            for frame in &mut frames {
                                let Ok(packet) = encoder.encode_vec(frame, 1500) else { return };
                                if socket.send(Message::Binary(packet.into())).await.is_err() { return; }
                            }
                            let consumed = pcm.len() - frames.remainder().len();
                            pcm.drain(..consumed);
                        } else if socket.send(Message::Binary(bytes)).await.is_err() { break; }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => break,
                    Err(_) => break,
                }
            }
        }
    })
}

async fn ws(Extension(app): Extension<Arc<App>>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| client(app, socket))
}

async fn client(app: Arc<App>, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let mut feed = app.tx.subscribe();
    let (direct_tx, mut direct_rx) = mpsc::unbounded_channel::<String>();

    let hello = [
        serde_json::to_string(&ServerMessage::Library { tracks: app.library.tracks() }),
        serde_json::to_string(&ServerMessage::Jobs { jobs: app.jobs() }),
        Ok(app.agent.frame()),
    ];
    for json in hello.into_iter().flatten() {
        if sink.send(Message::Text(json.into())).await.is_err() {
            return;
        }
    }

    let writer = tokio::spawn(async move {
        loop {
            let text: String = tokio::select! {
                biased;
                m = direct_rx.recv() => match m {
                    Some(m) => m,
                    None => break,
                },
                m = feed.recv() => match m {
                    Ok(m) => m.to_string(),
                    // A slow client just skips ahead to fresh state.
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            };
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    while let Some(Ok(msg)) = stream.next().await {
        let text = match msg {
            Message::Text(t) => t,
            Message::Close(_) => break,
            _ => continue,
        };
        let (id, result) = match serde_json::from_str::<ClientMessage>(text.as_str()) {
            Ok(ClientMessage::Command { id, command }) => (id, app.execute(command)),
            Err(e) => {
                // Recover the id so the client can match the error to its request.
                let id = serde_json::from_str::<serde_json::Value>(text.as_str())
                    .ok()
                    .and_then(|v| v.get("id")?.as_str().map(String::from));
                (id.or(Some(String::new())), CommandResult::err(format!("invalid message: {e}")))
            }
        };
        if let Some(id) = id {
            if let Ok(json) = serde_json::to_string(&ServerMessage::Ack { id, result }) {
                let _ = direct_tx.send(json);
            }
        }
    }
    writer.abort();
}
