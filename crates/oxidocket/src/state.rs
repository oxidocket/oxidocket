// SPDX-License-Identifier: MPL-2.0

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
    /// Memory for large answers, of this pod.
    pub answers: crate::answers::Rooms,
    /// The same and more for people who are not signed on.
    pub visitors: crate::public::Visitors,
    /// Who may search, or change many issues, now, on this pod.
    pub turns: Arc<crate::search::guard::Turns>,
    pub shutdown: crate::coord::shutdown::Shutdown,
    /// Per-pod administration state: the instance-settings cache and more.
    pub instance: Arc<crate::admin::settings::Instance>,
    /// Per-pod, hard-bounded cache of every user's decrypted username,
    /// display name and email address: fragment search and name ordering
    /// (see `users::directory`).
    pub directory: Arc<crate::users::directory::UserDirectory>,
    /// Base URL of the server that stands in for the email provider. Only in
    /// test builds, where no real provider is ever called (see `crate::email`).
    #[cfg(feature = "testing")]
    pub email_stub: Arc<std::sync::OnceLock<String>>,
}

impl AppState {
    /// The key and the directory of decrypted names, for matching and
    /// sorting people.
    pub fn people(&self) -> crate::users::directory::People<'_> {
        crate::users::directory::People {
            key: &self.config.secret_key,
            directory: &self.directory,
        }
    }

    pub fn new(db: PgPool, config: Config) -> Self {
        // Feature hooks into work tracking (work::hooks), once per process.
        crate::agile::install_hooks();
        crate::search::boards::install();
        let events = Events::default();
        let directory = Arc::new(crate::users::directory::UserDirectory::new(&events));
        crate::users::directory::register(
            &crate::users::directory::database_name(&db.connect_options()),
            &config.secret_key,
            &directory,
        );
        let connections = db.options().get_max_connections();
        Self {
            portability_db: crate::portability::job_pool(&db),
            db,
            config: Arc::new(config),
            instance: Arc::new(crate::admin::settings::Instance::new(&events)),
            directory,
            events,
            jobs: Arc::new(crate::app::job_registry()),
            metrics: Arc::default(),
            answers: crate::answers::Rooms::default(),
            visitors: crate::public::Visitors::new(connections),
            turns: Arc::new(crate::search::guard::Turns::new(connections)),
            shutdown: crate::coord::shutdown::Shutdown::default(),
            #[cfg(feature = "testing")]
            email_stub: Arc::default(),
        }
    }
}
