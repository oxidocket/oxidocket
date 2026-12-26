// SPDX-License-Identifier: MPL-2.0

//! Captures what is logged, for tests that a secret never is, and that count
//! statements.
#![allow(dead_code, clippy::unwrap_used)]

use std::{
    io::Write,
    sync::{Arc, Mutex},
};

use sqlx::PgPool;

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
        let writer = self.clone();
        tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish(),
        )
    }
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// How many statements `work` sends to the database.
pub async fn statements<T>(pool: &PgPool, work: impl Future<Output = T>) -> (usize, T) {
    // What is logged at all is decided for the process: one at a time, and
    // other tests may just have switched it off.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    for _ in 0..100 {
        let logs = Logs::default();
        let guard = logs.capture();
        let count = || logs.text().matches("sqlx::query: ").count();
        sqlx::query("SELECT 1").execute(pool).await.unwrap();
        if count() == 0 {
            continue;
        }
        let before = count();
        let out = work.await;
        let n = count() - before;
        drop(guard);
        assert!(n > 3, "statements are logged");
        return (n, out);
    }
    panic!("statements are not logged");
}
