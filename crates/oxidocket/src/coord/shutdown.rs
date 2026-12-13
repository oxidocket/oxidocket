// SPDX-License-Identifier: MPL-2.0

//! Process-wide graceful-shutdown signal, shared by everything that must wind
//! down on SIGTERM: job workers stop claiming, long-lived streams end.
//! It lives in [`crate::state::AppState`], so tests get their own.

use std::sync::Arc;

use tokio::sync::watch;

#[derive(Clone, Debug)]
pub struct Shutdown(Arc<watch::Sender<bool>>);

impl Default for Shutdown {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(false)))
    }
}

impl Shutdown {
    /// Start shutting down. Idempotent.
    pub fn begin(&self) {
        self.0.send_replace(true);
    }

    pub fn is_triggered(&self) -> bool {
        *self.0.borrow()
    }

    /// Resolves once [`begin`](Self::begin) has been called.
    pub async fn triggered(&self) {
        let mut rx = self.0.subscribe();
        // Only errors if the sender is dropped, which `self` prevents.
        let _ = rx.wait_for(|stopping| *stopping).await;
    }
}
