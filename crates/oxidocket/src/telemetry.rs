// SPDX-License-Identifier: MPL-2.0

use tracing_subscriber::{EnvFilter, fmt, prelude::*};

/// Structured logs to stdout (JSON in containers). Filter with `RUST_LOG`.
pub fn init(json: bool) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,oxidocket=debug,sqlx=warn,tower_http=info"));
    let registry = tracing_subscriber::registry().with(filter);
    if json {
        registry
            .with(fmt::layer().json().flatten_event(true))
            .init();
    } else {
        registry.with(fmt::layer()).init();
    }
}
