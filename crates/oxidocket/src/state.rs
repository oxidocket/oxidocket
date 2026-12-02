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
    /// Exports and imports only (see `portability::job_pool`).
    pub portability_db: PgPool,
    pub config: Arc<Config>,
    pub events: Events,
    pub jobs: Arc<JobRegistry>,
    pub metrics: Arc<crate::metrics::Metrics>,
    pub shutdown: crate::coord::shutdown::Shutdown,
    /// Per-pod administration state: the instance-settings cache and more.
    pub instance: Arc<crate::admin::settings::Instance>,
    /// Per-pod, hard-bounded cache of the decrypted addresses behind the
    /// administrator's email search.
    pub emails: Arc<crate::users::directory::EmailDirectory>,
}

impl AppState {
    pub fn new(db: PgPool, config: Config) -> Self {
        // Feature hooks into work tracking (work::hooks), once per process.
        crate::agile::install_hooks();
        crate::search::boards::install();
        let events = Events::default();
        Self {
            portability_db: crate::portability::job_pool(&db),
            db,
            config: Arc::new(config),
            instance: Arc::new(crate::admin::settings::Instance::new(&events)),
            emails: Arc::new(crate::users::directory::EmailDirectory::new(&events)),
            events,
            jobs: Arc::new(crate::app::job_registry()),
            metrics: Arc::default(),
            shutdown: crate::coord::shutdown::Shutdown::default(),
        }
    }
}
