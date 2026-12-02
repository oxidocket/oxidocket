//! Staged archives (`portability_chunks`) are sealed at rest: an export or an
//! upload sits in the database for 24 hours and an instance export carries
//! every email address, so the stored bytes must tell someone with only the
//! database nothing. Downloads and imports see the archive unchanged.
#![allow(
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::assert_is_empty,
    clippy::cast_possible_truncation
)]

mod common;
mod portability_support;
mod work_support;

use common::TestApp;
use futures_util::TryStreamExt;
use oxidocket::{
    portability::{
        codec::CHUNK,
        format::ScopeKind,
        store::{self, NewArchive},
    },
    users::backfill,
};
use sqlx::PgPool;
use uuid::Uuid;

const NEEDLE: &str = "zelda.quuxington@distinct-mail.example";

/// The stored chunk bytes of an archive, in order, exactly as in the table.
async fn stored_chunks(pool: &PgPool, archive: &str) -> Vec<Vec<u8>> {
    sqlx::query_scalar("SELECT data FROM portability_chunks WHERE archive_id = $1 ORDER BY seq")
        .bind(archive.parse::<Uuid>().unwrap())
        .fetch_all(pool)
        .await
        .unwrap()
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

fn new_archive(id: Uuid, owner: Uuid) -> NewArchive<'static> {
    NewArchive {
        id,
        kind: "export",
        scope: ScopeKind::Instance,
        source: "oxidocket",
        project_ids: vec![],
        created_by: owner,
        filename: "x.tar.zst".into(),
    }
}

/// What someone with only the database sees: not the archive, compressed or
/// not, because the chunks are sealed; while the download is the archive.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn stored_chunks_are_sealed_and_downloads_are_unchanged(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    let who = app.user("exported").await;
    app.set_email(who.id, Some(NEEDLE)).await;
    let res = app.post("/api/v1/admin/export").token(&root).send().await;
    res.assert_status(202);
    let job = res.json["job_id"].as_str().unwrap().to_owned();
    portability_support::run_jobs(&app).await;
    let download = app
        .get(&format!("/api/v1/exports/{job}/download"))
        .token(&root)
        .send()
        .await;
    download.assert_status(200);

    // The control: the downloaded archive, decompressed, carries the address
    // (users own their data; the archive is not the database).
    let plain = zstd::decode_all(&download.bytes[..]).unwrap();
    assert!(contains(&plain, NEEDLE));

    // The stored bytes are not that archive, and not any zstd stream.
    let chunks = stored_chunks(&pool, &job).await;
    assert!(!chunks.is_empty());
    let stored: Vec<u8> = chunks.concat();
    assert!(!contains(&stored, NEEDLE));
    assert!(!contains(&stored, "quuxington"));
    for chunk in &chunks {
        assert_eq!(chunk[0], 1, "sealed format version");
        assert!(zstd::decode_all(&chunk[..]).is_err());
        assert!(
            zstd::decode_all(&chunk[25..]).is_err(),
            "past version and nonce"
        );
    }
    assert!(zstd::decode_all(&stored[..]).is_err());
    assert_ne!(stored, download.bytes);
    // Sealing adds 41 bytes a chunk (version, nonce, tag) and nothing else.
    assert_eq!(stored.len(), download.bytes.len() + 41 * chunks.len());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn chunks_cannot_be_swapped_reordered_or_corrupted(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let key = app.state.config.secret_key.clone();
    let owner = app.admin("root").await;
    let mut conn = pool.acquire().await.unwrap();
    let mut archives = Vec::new();
    for n in 0..2u8 {
        let id = Uuid::now_v7();
        let bytes: Vec<u8> = (0..(2 * CHUNK + 10)).map(|i| (i % 251) as u8 ^ n).collect();
        store::save(&mut conn, &key, new_archive(id, owner.id), &bytes)
            .await
            .unwrap();
        archives.push((id, bytes));
    }
    let read = |id: Uuid| {
        let (pool, key) = (pool.clone(), key.clone());
        async move {
            store::stream(pool, key, id)
                .try_fold(Vec::new(), |mut acc, b| async move {
                    acc.extend_from_slice(&b);
                    Ok(acc)
                })
                .await
        }
    };
    // Intact: byte for byte what was saved.
    assert_eq!(read(archives[0].0).await.unwrap(), archives[0].1);
    assert_eq!(read(archives[1].0).await.unwrap(), archives[1].1);

    // Chunks 0 and 1 of the first archive trade places.
    sqlx::query("UPDATE portability_chunks SET seq = 100 + seq WHERE archive_id = $1 AND seq < 2")
        .bind(archives[0].0)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE portability_chunks SET seq = 101 - seq WHERE archive_id = $1 AND seq >= 100",
    )
    .bind(archives[0].0)
    .execute(&pool)
    .await
    .unwrap();
    assert!(read(archives[0].0).await.is_err(), "reordered");

    // Chunks copied from the second archive into the first.
    sqlx::query("DELETE FROM portability_chunks WHERE archive_id = $1")
        .bind(archives[0].0)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO portability_chunks SELECT $1, seq, data FROM portability_chunks WHERE archive_id = $2",
    )
    .bind(archives[0].0)
    .bind(archives[1].0)
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        read(archives[0].0).await.is_err(),
        "moved to another archive"
    );

    // A flipped bit.
    sqlx::query("UPDATE portability_chunks SET data = set_byte(data, 30, get_byte(data, 30) # 1) WHERE archive_id = $1 AND seq = 1")
        .bind(archives[1].0)
        .execute(&pool)
        .await
        .unwrap();
    assert!(read(archives[1].0).await.is_err(), "corrupted");
}

/// Archives staged before chunks were sealed are treated as expired and
/// deleted by the backfill (it runs at every start).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn plain_chunks_from_before_the_upgrade_are_deleted(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let key = app.state.config.secret_key.clone();
    let owner = app.admin("root").await;
    let mut conn = pool.acquire().await.unwrap();
    let (old, new) = (Uuid::now_v7(), Uuid::now_v7());
    for id in [old, new] {
        store::save(&mut conn, &key, new_archive(id, owner.id), b"hello archive")
            .await
            .unwrap();
    }
    // `old` is rewritten the way the previous release stored it.
    let plain = zstd::encode_all(&b"holds old.stored@distinct-mail.example"[..], 1).unwrap();
    sqlx::query("UPDATE portability_chunks SET data = $2 WHERE archive_id = $1")
        .bind(old)
        .bind(&plain)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(backfill::purge_unsealed_archives(&pool).await.unwrap(), 1);
    let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM portability_archives")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(left, [new]);
    assert_eq!(backfill::purge_unsealed_archives(&pool).await.unwrap(), 0);
}

/// A new pod asked for an archive that an old pod staged unsealed answers
/// with a clear problem before any header goes out, not a 200 with no body.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_unreadable_stored_export_is_refused_before_the_download_starts(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    let res = app.post("/api/v1/admin/export").token(&root).send().await;
    res.assert_status(202);
    let job = res.json["job_id"].as_str().unwrap().to_owned();
    portability_support::run_jobs(&app).await;
    let url = format!("/api/v1/exports/{job}/download");
    app.get(&url).token(&root).send().await.assert_status(200);

    // The way an old pod stored it: plain bytes.
    sqlx::query("UPDATE portability_chunks SET data = $2 WHERE archive_id = $1 AND seq = 0")
        .bind(job.parse::<Uuid>().unwrap())
        .bind(b"plain zstd-ish bytes".as_slice())
        .execute(&pool)
        .await
        .unwrap();
    let res = app.get(&url).token(&root).send().await;
    res.assert_status(409);
    assert!(
        res.json["detail"]
            .as_str()
            .unwrap()
            .contains("export it again"),
        "{}",
        res.text()
    );
}
