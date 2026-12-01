use std::sync::Arc;

use sqlx::PgPool;

use crate::{
    config::Config,
    coord::{events::Events, jobs::JobRegistry},
};

/// Shared, cheaply clonable application state.
#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub config: Arc<Config>,
    pub events: Events,
    pub jobs: Arc<JobRegistry>,
    pub metrics: Arc<crate::metrics::Metrics>,
    pub shutdown: crate::coord::shutdown::Shutdown,
}

impl AppState {
    pub fn new(db: PgPool, config: Config) -> Self {
        Self {
            db,
            config: Arc::new(config),
            events: Events::default(),
            jobs: Arc::new(crate::app::job_registry()),
            metrics: Arc::default(),
            shutdown: crate::coord::shutdown::Shutdown::default(),
        }
    }
}
