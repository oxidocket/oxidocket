// SPDX-License-Identifier: MPL-2.0

//! Static UI serving: SPA fallback and cache headers. Vite emits content-hashed
//! files under `assets/`, which never change and can be cached forever; the
//! entry document and unhashed public files must always revalidate so a
//! deploy is picked up immediately.

mod common;

use common::TestApp;
use oxidocket::{app, config::Config, state::AppState};
use sqlx::PgPool;

const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const REVALIDATE: &str = "no-cache";

fn ui_app(pool: PgPool) -> (TestApp, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("odk-ui-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(dir.join("assets")).expect("mkdir");
    std::fs::write(
        dir.join("index.html"),
        "<!doctype html><title>OxiDocket</title>",
    )
    .expect("index");
    std::fs::write(dir.join("assets/index-AbC123.js"), "export {}").expect("asset");
    std::fs::write(dir.join("theme-boot.js"), "void 0").expect("boot");
    let mut config = Config::for_tests("postgres://unused");
    config.ui_dir = Some(dir.clone());
    let state = AppState::new(pool, config);
    let router = app::build(&state);
    (TestApp { state, router }, dir)
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hashed_assets_are_immutable_and_documents_revalidate(pool: PgPool) {
    let (app, dir) = ui_app(pool);

    let asset = app.get("/assets/index-AbC123.js").send().await;
    asset.assert_status(200);
    assert_eq!(asset.header("cache-control"), Some(IMMUTABLE));

    for path in ["/", "/index.html", "/projects/OXI", "/theme-boot.js"] {
        let res = app.get(path).send().await;
        res.assert_status(200);
        assert_eq!(res.header("cache-control"), Some(REVALIDATE), "{path}");
    }

    // A missing hashed asset falls back to index.html; it must not be cached forever.
    let missing = app.get("/assets/gone-XyZ.js").send().await;
    assert_ne!(missing.header("cache-control"), Some(IMMUTABLE));

    // API responses are untouched by the UI cache policy.
    let api = app.get("/api/v1/meta").send().await;
    assert_ne!(api.header("cache-control"), Some(IMMUTABLE));

    std::fs::remove_dir_all(dir).ok();
}
