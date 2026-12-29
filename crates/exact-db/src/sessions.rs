//! Server-side sessions for the browser UI. Lives in our own additive table (`exact_rust_session`) so
//! Django can keep running against the same database during the transition.

use crate::internal;
use chrono::{DateTime, Utc};
use exact_core::Result;
use sqlx::PgPool;

pub const MIGRATIONS: [&str; 20] = [
    include_str!("../migrations/0001_sessions.sql"),
    include_str!("../migrations/0002_session_impersonation.sql"),
    include_str!("../migrations/0003_challenges_invitations.sql"),
    include_str!("../migrations/0004_image_repairs.sql"),
    include_str!("../migrations/0005_pyramid_registration.sql"),
    include_str!("../migrations/0006_registration_jobs.sql"),
    include_str!("../migrations/0007_registration_plugins.sql"),
    include_str!("../migrations/0008_registration_jobs_in_pluginjob.sql"),
    include_str!("../migrations/0009_user_read_only.sql"),
    include_str!("../migrations/0010_user_welcomed.sql"),
    include_str!("../migrations/0011_segmentation_jobs.sql"),
    include_str!("../migrations/0012_linked_volumes.sql"),
    include_str!("../migrations/0013_user_prefs.sql"),
    include_str!("../migrations/0014_plugin_seen.sql"),
    include_str!("../migrations/0015_type_group.sql"),
    include_str!("../migrations/0016_token_scope.sql"),
    include_str!("../migrations/0017_token_products.sql"),
    include_str!("../migrations/0018_studies.sql"),
    include_str!("../migrations/0019_ui_plugins.sql"),
    include_str!("../migrations/0020_study_members.sql"),
];

/// Whether the tables that every request needs exist: the account flags (`exact_rust_user_flags` with `welcomed_at`, read by each
/// authentication) and the sessions. When not, `exact-cli migrate` has not been run for this version.
pub async fn schema_ready(pool: &PgPool) -> Result<bool> {
    sqlx::query_scalar(
        "SELECT to_regclass('exact_rust_session') IS NOT NULL AND EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name = 'exact_rust_user_flags' AND column_name = 'welcomed_at') AND EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name = 'exact_rust_user_flags' AND column_name = 'prefs') AND to_regclass('exact_rust_segmentation_job') IS NOT NULL AND to_regclass('exact_rust_linked_volume') IS NOT NULL AND to_regclass('exact_rust_plugin_seen') IS NOT NULL AND to_regclass('exact_rust_type_group') IS NOT NULL AND to_regclass('exact_rust_token_scope') IS NOT NULL AND to_regclass('exact_rust_study_vote') IS NOT NULL AND to_regclass('exact_rust_ui_plugin_user') IS NOT NULL AND EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name = 'exact_rust_study_item' AND column_name = 'members')",
    )
    .fetch_one(pool)
    .await
    .map_err(internal)
}

/// Applies the migrations (each one additive and repeatable). A migration that creates tables with foreign keys needs short locks on
/// busy tables (images, annotations, users); while the old server or a worker is running, that can deadlock or wait. So each one runs
/// with a lock timeout and is tried again when PostgreSQL reports a deadlock (40P01), a lock timeout (55P03) or a serialization failure:
/// the migration is a single transaction, so a failed attempt leaves nothing behind.
pub async fn migrate(pool: &PgPool) -> Result<()> {
    const ATTEMPTS: u32 = 8;
    for (n, m) in MIGRATIONS.iter().enumerate() {
        let mut attempt = 1;
        loop {
            let mut conn = pool.acquire().await.map_err(internal)?;
            sqlx::query("SET lock_timeout = '10s'")
                .execute(&mut *conn)
                .await
                .map_err(internal)?;
            let r = sqlx::raw_sql(m).execute(&mut *conn).await;
            let _ = sqlx::query("RESET lock_timeout").execute(&mut *conn).await;
            match r {
                Ok(_) => break,
                Err(sqlx::Error::Database(e))
                    if attempt < ATTEMPTS
                        && matches!(e.code().as_deref(), Some("40P01" | "55P03" | "40001")) =>
                {
                    eprintln!(
                        "migration {:04}: {} (attempt {attempt}/{ATTEMPTS}), trying again",
                        n + 1,
                        e.message()
                    );
                    drop(conn);
                    tokio::time::sleep(std::time::Duration::from_millis(500 * u64::from(attempt)))
                        .await;
                    attempt += 1;
                }
                Err(e) => return Err(internal(e)),
            }
        }
    }
    Ok(())
}

/// What the table stores for a session key: its SHA-256, so a copy of the table (a backup, an injection that reads it) holds no
/// cookie that could be used.
pub fn stored_key(key: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(key.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub async fn create(
    pool: &PgPool,
    key: &str,
    csrf: &str,
    user_id: i64,
    impersonator_id: Option<i64>,
    expires_at: DateTime<Utc>,
) -> Result<()> {
    sqlx::query("INSERT INTO exact_rust_session (key, csrf, user_id, impersonator_id, expires_at) VALUES ($1, $2, $3, $4, $5)")
        .bind(stored_key(key))
        .bind(csrf)
        .bind(user_id)
        .bind(impersonator_id)
        .bind(expires_at)
        .execute(pool)
        .await
        .map_err(internal)?;
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SessionRow {
    pub user_id: i64,
    pub csrf: String,
    pub impersonator_id: Option<i64>,
}

/// A valid, unexpired session.
pub async fn lookup(pool: &PgPool, key: &str) -> Result<Option<SessionRow>> {
    sqlx::query_as("SELECT user_id, csrf, impersonator_id FROM exact_rust_session WHERE key = $1 AND expires_at > now()")
        .bind(stored_key(key))
        .fetch_optional(pool)
        .await
        .map_err(internal)
}

pub async fn delete(pool: &PgPool, key: &str) -> Result<()> {
    sqlx::query("DELETE FROM exact_rust_session WHERE key = $1")
        .bind(stored_key(key))
        .execute(pool)
        .await
        .map_err(internal)?;
    Ok(())
}

pub async fn purge_expired(pool: &PgPool) -> Result<u64> {
    Ok(
        sqlx::query("DELETE FROM exact_rust_session WHERE expires_at <= now()")
            .execute(pool)
            .await
            .map_err(internal)?
            .rows_affected(),
    )
}
