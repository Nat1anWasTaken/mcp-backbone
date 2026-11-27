//! Database migrations: the framework's, then the service's, each tracked in
//! its own table, plus a one-time adoption of a database a service created
//! before it used the framework.

use std::borrow::Cow;

use anyhow::{Context, bail};
use sqlx::{PgPool, migrate::Migrator};

/// The table the framework's migrations are tracked in.
pub const CORE_TABLE: &str = "_mcp_backbone_migrations";

/// The table a service's migrations are tracked in; see [`crate::service_migrator!`].
pub const SERVICE_TABLE: &str = "_service_migrations";

/// The framework's own migrations.
pub static CORE: Migrator = Migrator {
    table_name: Cow::Borrowed(CORE_TABLE),
    ..sqlx::migrate!("./migrations")
};

/// The last framework migration a legacy database is reshaped into by its
/// [`Adoption`]; later ones run on it as usual.
pub const CORE_BASELINE: i64 = 1;

/// A service's migrations from its `migrations` directory, tracked in
/// [`SERVICE_TABLE`]:
///
/// ```ignore
/// static MIGRATOR: sqlx::migrate::Migrator = mcp_backbone::service_migrator!("./migrations");
/// ```
#[macro_export]
macro_rules! service_migrator {
    ($path:literal) => {
        ::sqlx::migrate::Migrator {
            table_name: ::std::borrow::Cow::Borrowed($crate::migrate::SERVICE_TABLE),
            ..::sqlx::migrate!($path)
        }
    };
}

/// How a database created by a service before it used the framework (its
/// migrations tracked in sqlx's default `_sqlx_migrations`) becomes one.
pub struct Adoption {
    /// The legacy migrations the database must have applied, all of them
    /// and no others, for the SQL to know its shape.
    pub legacy_versions: &'static [i64],
    /// Runs first: reshapes the legacy tables the framework also has (such
    /// as `users`, `agent_sessions` and `tool_calls`) into its schema as of
    /// [`CORE_BASELINE`], down to constraint and index names.
    pub before: &'static str,
    /// Runs once the framework's baseline created the tables the legacy
    /// database lacked: moves data into them (e.g. a legacy link table into
    /// `links`), and leaves the service's tables as of `service_baseline`.
    pub after: &'static str,
    /// The last service migration whose result the SQL produces; it and
    /// those before it are recorded as applied without running.
    pub service_baseline: Option<i64>,
}

const LEGACY_TABLE: &str = "_sqlx_migrations";

/// Brings the database up to date: adopts a legacy database when there is
/// one, then runs the framework's migrations and the service's.
pub async fn run(
    db: &PgPool,
    service: Option<&Migrator>,
    adoption: Option<&Adoption>,
) -> anyhow::Result<()> {
    adopt(db, service, adoption).await?;
    CORE.run(db)
        .await
        .context("running the framework's migrations")?;
    if let Some(service) = service {
        service
            .run(db)
            .await
            .context("running the service's migrations")?;
    }
    Ok(())
}

async fn table_exists(conn: &mut sqlx::PgConnection, name: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(name)
        .fetch_one(conn)
        .await
}

/// Adopts the database if it is a legacy one, in one transaction, so a
/// failure leaves it as it was.
async fn adopt(
    db: &PgPool,
    service: Option<&Migrator>,
    adoption: Option<&Adoption>,
) -> anyhow::Result<()> {
    let mut tx = db.begin().await?;
    // Serializes concurrent starts; released with the transaction.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('mcp-backbone adoption'))")
        .execute(&mut *tx)
        .await?;
    if !table_exists(&mut tx, LEGACY_TABLE).await? || table_exists(&mut tx, CORE_TABLE).await? {
        return Ok(());
    }
    let Some(adoption) = adoption else {
        bail!(
            "the database was set up before this service used mcp-backbone \
             ({LEGACY_TABLE} exists), but the service provides no adoption for it"
        );
    };
    let applied: Vec<(i64, bool)> =
        sqlx::query_as("SELECT version, success FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *tx)
            .await?;
    let versions: Vec<i64> = applied.iter().map(|(version, _)| *version).collect();
    if applied.iter().any(|(_, success)| !success) || versions != adoption.legacy_versions {
        bail!(
            "the legacy database has migrations {versions:?} applied, but adoption expects \
             exactly {:?}; upgrade it with the service's last pre-backbone release first",
            adoption.legacy_versions
        );
    }
    tracing::info!(?versions, "adopting a legacy database");
    sqlx::raw_sql(adoption.before)
        .execute(&mut *tx)
        .await
        .context("running the adoption's `before` SQL")?;
    CORE.run_direct(Some(CORE_BASELINE), &mut *tx, false)
        .await
        .context("completing the framework's baseline")?;
    sqlx::raw_sql(adoption.after)
        .execute(&mut *tx)
        .await
        .context("running the adoption's `after` SQL")?;
    sqlx::query("ALTER TABLE _sqlx_migrations RENAME TO _legacy_sqlx_migrations")
        .execute(&mut *tx)
        .await?;
    if let (Some(service), Some(baseline)) = (service, adoption.service_baseline) {
        service
            .run_direct(Some(baseline), &mut *tx, true)
            .await
            .context("recording the service's baseline")?;
    }
    tx.commit().await?;
    tracing::info!("adopted the legacy database");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    static LEGACY: Migrator = sqlx::migrate!("./tests/legacy/migrations");

    const ADOPTION: Adoption = Adoption {
        legacy_versions: &[1],
        before: include_str!("../tests/legacy/before.sql"),
        after: include_str!("../tests/legacy/after.sql"),
        service_baseline: None,
    };

    #[sqlx::test(migrations = false)]
    async fn fresh_databases_get_the_core_schema(db: PgPool) {
        run(&db, None, None).await.unwrap();
        let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM _mcp_backbone_migrations")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(applied, CORE.iter().count() as i64);
        // Running again is a no-op.
        run(&db, None, None).await.unwrap();
    }

    #[sqlx::test(migrations = false)]
    async fn legacy_databases_need_a_matching_adoption(db: PgPool) {
        LEGACY.run(&db).await.unwrap();
        let err = run(&db, None, None).await.unwrap_err();
        assert!(err.to_string().contains("provides no adoption"), "{err}");
        let wrong = Adoption {
            legacy_versions: &[1, 2],
            ..ADOPTION
        };
        let err = run(&db, None, Some(&wrong)).await.unwrap_err();
        assert!(err.to_string().contains("expects exactly [1, 2]"), "{err}");
        // Nothing changed.
        let legacy: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
            .fetch_one(&db)
            .await
            .unwrap();
        assert!(legacy);
    }

    #[sqlx::test(migrations = false)]
    async fn adoption_keeps_rows_and_matches_a_fresh_schema(db: PgPool) {
        LEGACY.run(&db).await.unwrap();
        sqlx::raw_sql(include_str!("../tests/legacy/fixtures.sql"))
            .execute(&db)
            .await
            .unwrap();
        run(&db, None, Some(&ADOPTION)).await.unwrap();
        // Idempotent afterwards.
        run(&db, None, Some(&ADOPTION)).await.unwrap();

        let subject: String = sqlx::query_scalar("SELECT subject FROM users")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(subject, "legacy-1");

        let fresh = crate::testing::TempDatabase::new(&db).await;
        run(&fresh.pool, None, None).await.unwrap();
        assert_eq!(
            crate::testing::schema(&db).await,
            crate::testing::schema(&fresh.pool).await
        );
        fresh.drop().await;
    }
}
