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
    /// those before it are recorded as applied without running, and those
    /// after it run within the adoption. Required when the service has
    /// migrations, and only then.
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
    adopt(db, &CORE, service, adoption).await?;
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
/// failure leaves it as it was: reshapes it, then brings both the
/// framework's migrations (`core`) and the service's up to date, so no
/// adopted database is left half migrated.
async fn adopt(
    db: &PgPool,
    core: &Migrator,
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
    match (service, adoption.service_baseline) {
        (Some(_), None) => bail!(
            "the service has migrations, but its adoption sets no `service_baseline`: set it \
             to the last service migration the adoption's SQL produces the result of"
        ),
        (None, Some(baseline)) => bail!(
            "the adoption sets `service_baseline` ({baseline}), but the service has no \
             migrations: pass them with `App::migrations`"
        ),
        _ => {}
    }
    tracing::info!(?versions, "adopting a legacy database");
    sqlx::raw_sql(adoption.before)
        .execute(&mut *tx)
        .await
        .context("running the adoption's `before` SQL")?;
    core.run_direct(Some(CORE_BASELINE), &mut *tx, false)
        .await
        .context("completing the framework's baseline")?;
    sqlx::raw_sql(adoption.after)
        .execute(&mut *tx)
        .await
        .context("running the adoption's `after` SQL")?;
    sqlx::query("ALTER TABLE _sqlx_migrations RENAME TO _legacy_sqlx_migrations")
        .execute(&mut *tx)
        .await?;
    core.run_direct(None, &mut *tx, false)
        .await
        .context("running the framework's migrations after its baseline")?;
    if let (Some(service), Some(baseline)) = (service, adoption.service_baseline) {
        service
            .run_direct(Some(baseline), &mut *tx, true)
            .await
            .context("recording the service's baseline")?;
        service
            .run_direct(None, &mut *tx, false)
            .await
            .context("running the service's migrations after its baseline")?;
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

    /// A migrator tracked in `table` with `migrations`, as `(version, sql)`.
    fn migrator(table: &'static str, migrations: &[(i64, &'static str)]) -> Migrator {
        use sqlx::{
            SqlStr,
            migrate::{Migration, MigrationType},
        };
        Migrator {
            migrations: Cow::Owned(
                migrations
                    .iter()
                    .map(|&(version, sql)| {
                        Migration::new(
                            version,
                            Cow::Owned(format!("migration {version}")),
                            MigrationType::Simple,
                            SqlStr::from_static(sql),
                            false,
                        )
                    })
                    .collect(),
            ),
            table_name: Cow::Borrowed(table),
            ..Migrator::DEFAULT
        }
    }

    /// [`CORE`] plus a later migration with `sql`.
    fn core_plus(sql: &'static str) -> Migrator {
        let mut core = CORE.migrations.to_vec();
        let last = core.iter().map(|migration| migration.version).max();
        let later = migrator(CORE_TABLE, &[(last.unwrap_or(CORE_BASELINE) + 1, sql)]);
        core.extend(later.migrations.iter().cloned());
        Migrator {
            migrations: Cow::Owned(core),
            ..later
        }
    }

    async fn exists(db: &PgPool, table: &str) -> bool {
        sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(table)
            .fetch_one(db)
            .await
            .unwrap()
    }

    /// Whether `db` is still the legacy database, untouched.
    async fn still_legacy(db: &PgPool) {
        assert!(exists(db, LEGACY_TABLE).await);
        assert!(!exists(db, CORE_TABLE).await);
        assert!(!exists(db, SERVICE_TABLE).await);
        assert!(!exists(db, "links").await);
    }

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
        still_legacy(&db).await;
    }

    #[sqlx::test(migrations = false)]
    async fn service_migrations_and_baselines_go_together(db: PgPool) {
        LEGACY.run(&db).await.unwrap();
        let service = migrator(SERVICE_TABLE, &[(1, "CREATE TABLE notes (id int)")]);
        let err = run(&db, Some(&service), Some(&ADOPTION)).await.unwrap_err();
        assert!(err.to_string().contains("no `service_baseline`"), "{err}");
        let baselined = Adoption {
            service_baseline: Some(1),
            ..ADOPTION
        };
        let err = run(&db, None, Some(&baselined)).await.unwrap_err();
        assert!(err.to_string().contains("no migrations"), "{err}");
        still_legacy(&db).await;
    }

    #[sqlx::test(migrations = false)]
    async fn adoption_runs_every_migration_after_the_baselines(db: PgPool) {
        LEGACY.run(&db).await.unwrap();
        let core = core_plus("CREATE TABLE core_later (id int)");
        let service = migrator(
            SERVICE_TABLE,
            &[
                // Produced by the adoption's SQL, so never run.
                (1, "SELECT * FROM no_such_table"),
                (2, "CREATE TABLE service_later (id int)"),
            ],
        );
        let adoption = Adoption {
            service_baseline: Some(1),
            ..ADOPTION
        };
        adopt(&db, &core, Some(&service), Some(&adoption))
            .await
            .unwrap();
        assert!(exists(&db, "core_later").await);
        assert!(exists(&db, "service_later").await);
        let applied: Vec<i64> =
            sqlx::query_scalar("SELECT version FROM _service_migrations ORDER BY version")
                .fetch_all(&db)
                .await
                .unwrap();
        assert_eq!(applied, [1, 2]);
        // Starting again changes nothing.
        adopt(&db, &core, Some(&service), Some(&adoption))
            .await
            .unwrap();
    }

    #[sqlx::test(migrations = false)]
    async fn a_failing_migration_after_a_baseline_undoes_the_adoption(db: PgPool) {
        LEGACY.run(&db).await.unwrap();
        let adoption = Adoption {
            service_baseline: Some(1),
            ..ADOPTION
        };
        let service = migrator(
            SERVICE_TABLE,
            &[
                (1, "CREATE TABLE notes (id int)"),
                (2, "SELECT * FROM no_such_table"),
            ],
        );
        let err = run(&db, Some(&service), Some(&adoption)).await.unwrap_err();
        assert!(
            format!("{err:#}").contains("the service's migrations after its baseline"),
            "{err:#}"
        );
        still_legacy(&db).await;

        let core = core_plus("SELECT * FROM no_such_table");
        let fine = migrator(SERVICE_TABLE, &[(1, "CREATE TABLE notes (id int)")]);
        let err = adopt(&db, &core, Some(&fine), Some(&adoption))
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("the framework's migrations after its baseline"),
            "{err:#}"
        );
        still_legacy(&db).await;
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
