//! `oxidocket` binary.
//!
//! ```text
//! oxidocket serve     # run migrations (unless OXIDOCKET_SKIP_MIGRATIONS=1), API, UI, workers
//! oxidocket migrate   # apply migrations and exit (Kubernetes Job / Helm hook)
//! oxidocket openapi   # print the OpenAPI document as JSON
//! oxidocket healthcheck  # exit 0 if the local server answers /healthz (container HEALTHCHECK)
//! oxidocket create-admin <username>  # create an administrator; the password comes
//!                                    # from OXIDOCKET_ADMIN_PASSWORD or standard input
//! ```

use anyhow::Context;
use oxidocket::{
    api, app, bootstrap, config, config::Config, coord::jobs, db, healthcheck, metrics,
    state::AppState, telemetry,
};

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
            db::prepare(&pool, &config.secret_key).await?;
            tracing::info!("migrations applied");
            Ok(())
        }
        "healthcheck" => healthcheck::probe(config::listen_from_env()?).await,
        "create-admin" => create_admin(std::env::args().skip(2).collect()).await,
        "serve" => serve().await,
        other => {
            eprintln!(
                "unknown command {other:?}; expected serve | migrate | openapi | healthcheck | create-admin"
            );
            std::process::exit(2);
        }
    }
}

/// The password for `create-admin`: `OXIDOCKET_ADMIN_PASSWORD`, else one line
/// of standard input. Never a command-line argument, which would end up in
/// shell history and process listings.
fn admin_password() -> anyhow::Result<String> {
    use std::io::{BufRead, IsTerminal};
    if let Some(pw) = std::env::var("OXIDOCKET_ADMIN_PASSWORD")
        .ok()
        .filter(|p| !p.is_empty())
    {
        return Ok(pw);
    }
    let stdin = std::io::stdin();
    let pw = if stdin.is_terminal() {
        // Typed at a terminal: no echo, and asked twice to catch typos.
        let first = rpassword::prompt_password("Password for the new administrator: ")?;
        let again = rpassword::prompt_password("Repeat the password: ")?;
        if first != again {
            anyhow::bail!("the passwords don't match");
        }
        first
    } else {
        let mut line = String::new();
        stdin.lock().read_line(&mut line)?;
        line.trim_end_matches(['\r', '\n']).to_owned()
    };
    if pw.is_empty() {
        anyhow::bail!("no password given on standard input or in OXIDOCKET_ADMIN_PASSWORD");
    }
    Ok(pw)
}

/// `oxidocket create-admin <username>`: create a local administrator, for the
/// first account or to recover access. Runs migrations first (unless
/// `OXIDOCKET_SKIP_MIGRATIONS=1`).
async fn create_admin(args: Vec<String>) -> anyhow::Result<()> {
    if args.len() > 1 {
        eprintln!(
            "oxidocket create-admin takes only a username. Passwords are never read from the \
             command line; if you typed one, it may now be in your shell history."
        );
        std::process::exit(2);
    }
    let Some(username) = args.into_iter().next().filter(|u| !u.trim().is_empty()) else {
        eprintln!(
            "usage: oxidocket create-admin <username>\n\
             The password is read from OXIDOCKET_ADMIN_PASSWORD or standard input, e.g.\n  \
             printf '%s' \"$PASSWORD\" | oxidocket create-admin admin"
        );
        std::process::exit(2);
    };
    let config = Config::from_env()?;
    telemetry::init(config.log_json);
    let password = admin_password()?;
    let pool = db::connect(&config)
        .await
        .context("connecting to database")?;
    if std::env::var("OXIDOCKET_SKIP_MIGRATIONS").as_deref() == Ok("1") {
        db::verify_key(&pool, &config.secret_key).await?;
        // Old pods may still be writing: clean up even without migrations.
        // Not fatal: the hourly housekeeping retries.
        if let Err(e) = bootstrap::housekeeping_once(&pool).await {
            tracing::warn!(error = %e, "cleaning rollout leftovers failed");
        }
    } else {
        db::prepare(&pool, &config.secret_key).await?;
    }
    match bootstrap::create_admin(&pool, &username, &password).await {
        Ok(_) => {
            println!(
                "Created administrator {:?}. Sign in with that username and password.",
                username.trim()
            );
            Ok(())
        }
        Err(oxidocket::error::ApiError::Validation(fields)) => {
            for (field, messages) in fields {
                eprintln!("{field}: {}", messages.join("; "));
            }
            std::process::exit(1);
        }
        Err(e) => Err(anyhow::anyhow!("{e}")),
    }
}

async fn serve() -> anyhow::Result<()> {
    let mut cleanup_in_background = false;
    let config = Config::from_env()?;
    telemetry::init(config.log_json);
    tracing::info!(?config, "starting OxiDocket {}", env!("CARGO_PKG_VERSION"));

    let pool = db::connect(&config)
        .await
        .context("connecting to database")?;
    if std::env::var("OXIDOCKET_SKIP_MIGRATIONS").as_deref() == Ok("1") {
        db::verify_key(&pool, &config.secret_key).await?;
        // Old pods may still be writing: the cleanup of what they left runs in
        // the background once the listener is bound (a long history must not
        // delay readiness; the hourly housekeeping repeats it).
        cleanup_in_background = true;
    } else {
        db::prepare(&pool, &config.secret_key).await?;
    }
    if let Some(pw) = &config.bootstrap_admin_password {
        bootstrap::ensure_admin(&pool, pw)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    }

    bootstrap::warn_if_setup_required(&pool)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let listen = config.listen;
    let worker_count = config.workers;
    let state = AppState::new(pool.clone(), config);
    state.events.spawn_listener(pool.clone());
    let workers = jobs::spawn_workers(&state, worker_count);
    bootstrap::spawn_housekeeping(pool);
    metrics::spawn_server(&state)
        .await
        .context("starting metrics listener")?;

    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!(%listen, "listening");
    if cleanup_in_background {
        let db = state.db.clone();
        tokio::spawn(async move {
            if let Err(e) = bootstrap::housekeeping_once(&db).await {
                tracing::warn!(error = %e, "cleaning rollout leftovers failed");
            }
        });
    }
    axum::serve(
        listener,
        app::build(&state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(state.shutdown.clone()))
    .await?;
    // Workers stopped claiming at the signal; give in-flight jobs time to finish.
    if tokio::time::timeout(WORKER_DRAIN, jobs::drain(workers))
        .await
        .is_err()
    {
        tracing::warn!("in-flight jobs still running; they are retried after their lease expires");
    }
    tracing::info!("shut down cleanly");
    Ok(())
}

/// Jobs drain in parallel with HTTP (workers stop claiming at the signal);
/// this caps any extra wait once HTTP is done. A job cut off by SIGKILL is
/// re-queued when its lease expires.
const WORKER_DRAIN: std::time::Duration = std::time::Duration::from_secs(30);

/// Kubernetes sends SIGTERM; developers press Ctrl-C.
async fn shutdown_signal(shutdown: oxidocket::coord::shutdown::Shutdown) {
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
    tracing::info!("shutdown signal received, draining connections and jobs");
    shutdown.begin();
}
