//! `oxidocket` binary.
//!
//! ```text
//! oxidocket serve     # run migrations (unless OXIDOCKET_SKIP_MIGRATIONS=1), API, UI, workers
//! oxidocket migrate   # apply migrations and exit (Kubernetes Job / Helm hook)
//! oxidocket openapi   # print the OpenAPI document as JSON
//! ```

use anyhow::Context;
use oxidocket::{api, app, bootstrap, config::Config, coord::jobs, db, state::AppState, telemetry};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cmd = std::env::args().nth(1).unwrap_or_else(|| "serve".into());
    match cmd.as_str() {
        "openapi" => {
            println!("{}", serde_json::to_string_pretty(&api::openapi())?);
            Ok(())
        }
        "migrate" => {
            let config = Config::from_env()?;
            telemetry::init(config.log_json);
            let pool = db::connect(&config)
                .await
                .context("connecting to database")?;
            db::migrate(&pool).await.context("running migrations")?;
            tracing::info!("migrations applied");
            Ok(())
        }
        "serve" => serve().await,
        other => {
            eprintln!("unknown command {other:?}; expected serve | migrate | openapi");
            std::process::exit(2);
        }
    }
}

async fn serve() -> anyhow::Result<()> {
    let config = Config::from_env()?;
    telemetry::init(config.log_json);
    tracing::info!(?config, "starting OxiDocket {}", env!("CARGO_PKG_VERSION"));

    let pool = db::connect(&config)
        .await
        .context("connecting to database")?;
    if std::env::var("OXIDOCKET_SKIP_MIGRATIONS").as_deref() != Ok("1") {
        db::migrate(&pool).await.context("running migrations")?;
    }
    if let Some(pw) = &config.bootstrap_admin_password {
        bootstrap::ensure_admin(&pool, pw)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    }

    let listen = config.listen;
    let workers = config.workers;
    let state = AppState::new(pool.clone(), config);
    state.events.spawn_listener(pool.clone());
    jobs::spawn_workers(&state, workers);
    bootstrap::spawn_housekeeping(pool);

    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!(%listen, "listening");
    axum::serve(
        listener,
        app::build(&state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    tracing::info!("shut down cleanly");
    Ok(())
}

/// Kubernetes sends SIGTERM; developers press Ctrl-C.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { () = ctrl_c => {}, () = term => {} }
    tracing::info!("shutdown signal received, draining connections");
    oxidocket::api::events::begin_shutdown();
}
