mod agent;
mod app;
mod http;
mod library;
mod sessions;
mod stems;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::serve::ListenerExt;
use dj_core::{output, Engine};
use parking_lot::Mutex;

fn env_path(key: &str, default: PathBuf) -> PathBuf {
    std::env::var_os(key).map(PathBuf::from).unwrap_or(default)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,symphonia=warn,symphonia_bundle_mp3=error".into()),
        )
        .init();

    let root = env_path("DJ_ROOT", std::env::current_dir()?);
    let data_dir = env_path("DJ_DATA_DIR", root.join("data"));
    let library = library::Library::new(env_path("DJ_LIBRARY_DIR", root.join("library")), data_dir.clone())?;

    // The engine runs at the output device's native rate to avoid OS resampling.
    // With a login everyone has their own engine and listens in the browser.
    let password = std::env::var("DJ_PASSWORD").ok().filter(|p| !p.is_empty());
    let device = if password.is_none() { output::probe_output() } else { None };
    let sample_rate = device.map(|i| i.sample_rate).unwrap_or(sessions::SAMPLE_RATE);
    let engine = Arc::new(Mutex::new(Engine::new(sample_rate)));
    if password.is_none() {
        output::start(engine.clone())?;
        let e = engine.lock();
        tracing::info!(sample_rate, device = e.audio_device.as_deref().unwrap_or("none"), "audio engine running");
    }

    let stems = stems::StemService::new(stems::StemConfig::from_env(&root, &data_dir));
    stems.spawn_idle_watchdog();

    let app = app::App::new(engine, library, stems);
    app.rescan()?;
    #[cfg(unix)]
    tokio::spawn(rescan_on_hangup(app.clone()));
    let sessions = match password {
        Some(password) => sessions::Sessions::private(app.clone(), password),
        None => sessions::Sessions::shared(app.clone()),
    };
    tokio::spawn(sessions.clone().run());

    let dist = env_path("DJ_WEB_DIST", root.join("apps/web/dist"));
    let dist = dist.join("index.html").exists().then_some(dist);
    let serving_ui = dist.is_some();

    let host = std::env::var("DJ_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = std::env::var("DJ_PORT").unwrap_or_else(|_| "7878".into());
    let addr: SocketAddr = format!("{host}:{port}").parse().context("invalid DJ_HOST/DJ_PORT")?;
    let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("bind {addr}"))?;
    tracing::info!("listening on http://{addr}{}", if serving_ui { " (serving web UI)" } else { "" });

    // Control messages are tiny: send them immediately instead of batching (Nagle).
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    axum::serve(listener, http::router(sessions, dist))
        .with_graceful_shutdown(async {
            shutdown_signal().await;
        })
        .await?;

    // Don't leave a Colab GPU running (and burning quota) after we quit.
    tracing::info!("shutting down; releasing the Colab GPU if one is running…");
    let stop = app.stems.stop_session();
    match tokio::time::timeout(std::time::Duration::from_secs(60), stop).await {
        Ok(Err(e)) => tracing::warn!("could not stop the Colab session: {e:#}"),
        Err(_) => tracing::warn!("timed out stopping the Colab session"),
        Ok(Ok(())) => {}
    }
    Ok(())
}

/// SIGHUP rescans the library, for tools that add songs to the folder.
#[cfg(unix)]
async fn rescan_on_hangup(app: Arc<app::App>) {
    use tokio::signal::unix::{signal, SignalKind};
    let Ok(mut hangup) = signal(SignalKind::hangup()) else { return };
    while hangup.recv().await.is_some() {
        if let Err(e) = app.rescan() {
            tracing::warn!("rescan failed: {e:#}");
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = terminate => {} }
}
