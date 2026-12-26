// SPDX-License-Identifier: MPL-2.0

//! Captures what is logged, for tests that a secret never is.
#![allow(dead_code, clippy::unwrap_used)]

use std::{
    io::Write,
    sync::{Arc, Mutex, Once},
};

/// Everything logged on this thread while the guard lives.
#[derive(Clone, Default)]
pub struct Logs(Arc<Mutex<Vec<u8>>>);

impl Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logs {
    /// Capture at the most verbose level an operator can choose.
    pub fn capture(&self) -> tracing::subscriber::DefaultGuard {
        // Whether anybody listens is remembered for the whole process. Tests on
        // other threads, where nobody does, must not switch it off for this one.
        static LISTEN: Once = Once::new();
        LISTEN.call_once(|| {
            let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
        });
        let writer = self.clone();
        let guard = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish(),
        );
        tracing::callsite::rebuild_interest_cache();
        guard
    }
    /// How many SQL statements were run: a request that does more for what is
    /// hidden than for what is missing tells them apart by its time.
    pub fn statements(&self) -> usize {
        self.text().matches("sqlx::query:").count()
    }
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}
