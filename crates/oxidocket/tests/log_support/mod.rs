// SPDX-License-Identifier: MPL-2.0

//! Captures what is logged, for tests that a secret never is, and that count
//! statements.
#![allow(dead_code, clippy::unwrap_used)]

use std::{
    io::Write,
    sync::{Arc, LazyLock, Mutex},
};

use tracing::{Dispatch, level_filters::LevelFilter};

/// `tracing` keeps for the whole process whether a line of code logs. With one
/// subscriber, the thread that gets there first decides that by its own, and a
/// test that captures nothing says no: a capture on another thread then stays
/// empty. With several, all are asked. These two are there before the first
/// capture, and let nothing through.
static SEVERAL: LazyLock<[Dispatch; 2]> = LazyLock::new(|| {
    [(); 2].map(|()| {
        let silent = tracing_subscriber::fmt().with_max_level(LevelFilter::OFF);
        Dispatch::new(silent.finish())
    })
});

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
        self.capture_only("trace")
    }
    /// Capture what this filter lets through, as in `RUST_LOG`.
    pub fn capture_only(&self, filter: &str) -> tracing::subscriber::DefaultGuard {
        LazyLock::force(&SEVERAL);
        let writer = self.clone();
        tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish(),
        )
    }
    /// How many SQL statements were run: a request that does more for what is
    /// hidden than for what is missing tells them apart by its time.
    pub fn statements(&self) -> usize {
        self.sql().len()
    }
    /// The SQL statements that were run.
    pub fn sql(&self) -> Vec<String> {
        let text = self.text();
        let logged = text.split("sqlx::query:").skip(1);
        logged
            .map(|l| l.split(" rows_affected=").next().unwrap().trim().to_owned())
            .collect()
    }
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// How many statements `work` sends to the database.
pub async fn statements<T>(work: impl Future<Output = T>) -> (usize, T) {
    let logs = Logs::default();
    let _guard = logs.capture();
    let out = work.await;
    let n = logs.statements();
    assert!(n > 0, "statements are logged");
    (n, out)
}

/// Otherwise a test that something is not logged can pass because nothing is.
#[test]
fn a_thread_that_captures_nothing_does_not_stop_a_capture() {
    fn say() {
        tracing::debug!("said");
    }
    let logs = Logs::default();
    let _guard = logs.capture();
    std::thread::spawn(say).join().unwrap();
    say();
    assert_eq!(logs.text().matches("said").count(), 1);
}
