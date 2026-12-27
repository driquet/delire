use std::{
    fs, io,
    path::{Path, absolute},
    str::FromStr,
    time::Duration,
};

use anyhow::{Context, bail, ensure};
use sqlx::{
    ConnectOptions, Connection, Sqlite, SqlitePool, Transaction,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};
use ulid::Ulid;

const FILE: &str = "delire.db";

/// Opens (creating if needed) the database in `data_dir` and runs migrations.
pub async fn open(data_dir: &Path) -> anyhow::Result<SqlitePool> {
    fs::create_dir_all(data_dir)?;
    let file = data_dir.join(FILE);
    // SQLite would let everyone read it; its own files next to it take its mode. If this fails, the
    // file is there already, or SQLite fails too and says why.
    let _ = create_private(&file);
    let options = SqliteConnectOptions::new()
        .filename(file)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal);
    connect(options, 8).await
}

/// A private in-memory database, for tests. One connection, so every query sees the same data.
pub async fn memory() -> anyhow::Result<SqlitePool> {
    connect(SqliteConnectOptions::from_str("sqlite::memory:")?, 1).await
}

async fn connect(options: SqliteConnectOptions, max: u32) -> anyhow::Result<SqlitePool> {
    let options = options
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new()
        .max_connections(max)
        .connect_with(options)
        .await?;
    let before_emails: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('users') WHERE name = 'username')",
    )
    .fetch_one(&pool)
    .await?;
    ensure!(
        !before_emails,
        "this database is from a development version of délire, with usernames instead of emails, \
         and cannot be opened; it was left as it is. Move it away, or set another data directory, \
         to start afresh"
    );
    sqlx::migrate!().run(&pool).await?;
    Ok(pool)
}

/// Starts a transaction that reads and then writes. It takes the write lock before reading: SQLite
/// refuses at once, without waiting, such a transaction when another one wrote in between.
pub async fn write(db: &SqlitePool) -> sqlx::Result<Transaction<'static, Sqlite>> {
    db.begin_with("BEGIN IMMEDIATE").await
}

/// Writes a consistent copy of the database in `data_dir` to `file`, even while a server uses it.
/// A file already there is replaced only with `force`, and only once the new copy is complete.
pub async fn backup(data_dir: &Path, file: &Path, force: bool) -> anyhow::Result<()> {
    let source = data_dir.join(FILE);
    let source = source
        .canonicalize()
        .with_context(|| format!("reading the database {}", source.display()))?;

    let shown = file.display();
    let file = absolute(file)?;
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        bail!("{shown} is not a file name");
    };
    let dir = dir
        .canonicalize()
        .with_context(|| format!("reading the directory {}", dir.display()))?;
    // Through a symlink, what it points to is replaced, not the link.
    let target = file.canonicalize().unwrap_or_else(|_| dir.join(name));
    let dir = target.parent().context("no parent directory")?;
    // SQLite's own files too, there or not: it would take a copy put in their place for its own.
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut live = source.clone().into_os_string();
        live.push(suffix);
        // Some file systems ignore case.
        ensure!(
            !target.as_os_str().eq_ignore_ascii_case(&live),
            "{shown} belongs to the live database"
        );
    }
    ensure!(
        !target.exists() || target.is_file(),
        "{shown} is not a regular file"
    );

    if !force {
        // Takes the name at once, so that nothing that appears there meanwhile is replaced.
        create_private(&target).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => {
                anyhow::anyhow!("{shown} already exists; --force replaces it")
            }
            _ => anyhow::Error::new(e).context(format!("creating {shown}")),
        })?;
    }
    let partial = dir.join(format!(".delire-{}.tmp", Ulid::generate()));
    let result = async {
        create_private(&partial)?;
        snapshot(&source, &partial).await?;
        fs::rename(&partial, &target)?;
        anyhow::Ok(())
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_file(&partial);
        if !force {
            let _ = fs::remove_file(&target);
        }
    }
    result.with_context(|| format!("backing up to {shown}"))
}

/// Creates an empty file that only its owner can read: a database holds password hashes and secrets.
fn create_private(path: &Path) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path).map(drop)
}

/// Copies the database to `to`, an empty file.
async fn snapshot(source: &Path, to: &Path) -> anyhow::Result<()> {
    let to = to.to_str().context("the path is not valid UTF-8")?;
    let mut db = SqliteConnectOptions::new()
        .filename(source)
        .read_only(true)
        .busy_timeout(Duration::from_secs(5))
        // Slow is normal here, and cron mails whatever is printed.
        .disable_statement_logging()
        .connect()
        .await?;
    sqlx::query("VACUUM INTO ?")
        .bind(to)
        .execute(&mut db)
        .await?;
    db.close().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// A fresh directory, its name awkward to put in SQL.
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("delire {name}'s {}", Ulid::generate()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn youtube_videos_of_0_1_0_lose_the_minute_counted_for_all_of_them() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        run(include_str!("../migrations/0001_init.sql")).await;
        run("INSERT INTO lists (id, name, created_at) VALUES ('l', 'L', '')").await;
        run(
            "INSERT INTO items (id, list_id, url, canonical_url, title, type, importance, \
             read_minutes, created_at, updated_at) \
             SELECT column1, 'l', '', column2, '', column3, 'low', column4, '', '' FROM (VALUES \
             ('counted', 'https://www.youtube.com/watch?v=a', 'other', 1), \
             ('given', 'https://www.youtube.com/watch?v=b', 'video', 12), \
             ('elsewhere', 'https://vimeo.com/1', 'video', 1), \
             ('article', 'https://example.org/', 'article', 1))",
        )
        .await;
        run(include_str!("../migrations/0002_youtube_length.sql")).await;
        let items: Vec<(String, Option<i64>)> =
            sqlx::query_as("SELECT id, read_minutes FROM items ORDER BY rowid")
                .fetch_all(&pool)
                .await
                .unwrap();
        let kept = |id: &str, minutes| (id.to_owned(), minutes);
        let expected = [
            kept("counted", None),
            kept("given", Some(12)),
            kept("elsewhere", Some(1)),
            kept("article", Some(1)),
        ];
        assert_eq!(items, expected);
    }

    #[tokio::test]
    async fn statuses_of_0_1_0_start_without_snoozes() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        run(include_str!("../migrations/0001_init.sql")).await;
        run("PRAGMA foreign_keys = OFF; \
             INSERT INTO statuses (item_id, user_id, status, deadline, favourite, note, changed_at) \
             VALUES ('i', 'u', 'unread', '2027-01-01T00:00:00Z', 1, 'N', '')")
        .await;
        run(include_str!("../migrations/0003_snoozes.sql")).await;
        let row: (String, bool, String, i64) =
            sqlx::query_as("SELECT deadline, favourite, note, snoozes FROM statuses")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(row, ("2027-01-01T00:00:00Z".into(), true, "N".into(), 0));
    }

    #[tokio::test]
    async fn items_of_0_3_0_have_no_source_and_outlive_a_new_one() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        run(include_str!("../migrations/0001_init.sql")).await;
        run(
            "INSERT INTO lists (id, name, created_at) VALUES ('l', 'L', ''); \
             INSERT INTO sources (id, list_id, url, name, importance, checked_at, created_at) \
             VALUES ('s', 'l', 'u', 'Blog', 'low', '', ''); \
             INSERT INTO items (id, list_id, url, canonical_url, title, type, source, importance, \
             created_at, updated_at) VALUES ('old', 'l', '', 'a', 'T', 'rss', 'Blog', 'low', '', '')",
        )
        .await;
        run(include_str!("../migrations/0005_item_sources.sql")).await;
        run(
            "INSERT INTO items (id, list_id, url, canonical_url, title, type, source, importance, \
             created_at, updated_at, source_id) \
             VALUES ('new', 'l', '', 'b', 'T', 'rss', 'Blog', 'low', '', '', 's')",
        )
        .await;
        let items = async || -> Vec<(String, Option<String>, Option<String>)> {
            sqlx::query_as("SELECT id, source, source_id FROM items ORDER BY rowid")
                .fetch_all(&pool)
                .await
                .unwrap()
        };
        let item = |id: &str, source: Option<&str>| {
            (id.to_owned(), Some("Blog".into()), source.map(Into::into))
        };
        assert_eq!(items().await, [item("old", None), item("new", Some("s"))]);
        run("DELETE FROM sources").await;
        assert_eq!(items().await, [item("old", None), item("new", None)]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_new_database_is_private_and_an_old_one_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("private");
        let mode = |name: &str| {
            let file = fs::metadata(dir.join(name)).unwrap();
            file.permissions().mode() & 0o777
        };
        let db = open(&dir).await.unwrap();
        for name in names(&dir) {
            assert_eq!(mode(&name), 0o600, "{name}");
        }
        db.close().await;
        fs::set_permissions(dir.join(FILE), fs::Permissions::from_mode(0o640)).unwrap();
        open(&dir).await.unwrap().close().await;
        assert_eq!(mode(FILE), 0o640);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_database_with_usernames_is_refused_and_kept() {
        let dir = temp_dir("old");
        let mut db = SqliteConnectOptions::new()
            .filename(dir.join(FILE))
            .create_if_missing(true)
            .connect()
            .await
            .unwrap();
        sqlx::raw_sql(
            "CREATE TABLE users (id TEXT, username TEXT); INSERT INTO users VALUES ('1', 'alice')",
        )
        .execute(&mut db)
        .await
        .unwrap();
        let error = open(&dir).await.unwrap_err().to_string();
        assert!(error.contains("usernames instead of emails"), "{error}");
        let kept: (String, i64) =
            sqlx::query_as("SELECT username, (SELECT count(*) FROM sqlite_schema) FROM users")
                .fetch_one(&mut db)
                .await
                .unwrap();
        assert_eq!(kept, ("alice".into(), 1));
        db.close().await.unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn backup_during_writes() {
        let dir = temp_dir("writes");
        let (data, copies) = (dir.join("data"), dir.join("copies"));
        fs::create_dir(&copies).unwrap();
        let db = open(&data).await.unwrap();
        // Two rows in each transaction: a consistent copy has both or neither.
        sqlx::raw_sql("CREATE TABLE a (n INTEGER); CREATE TABLE b (n INTEGER, pad BLOB)")
            .execute(&db)
            .await
            .unwrap();
        let written = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0));
        let (pool, count) = (db.clone(), written.clone());
        let writer = tokio::spawn(async move {
            for n in 1..=i64::MAX {
                let mut tx = pool.begin().await.unwrap();
                for sql in [
                    "INSERT INTO a VALUES (?)",
                    "INSERT INTO b VALUES (?, randomblob(5000))",
                ] {
                    sqlx::query(sql).bind(n).execute(&mut *tx).await.unwrap();
                }
                tx.commit().await.unwrap();
                count.store(n, std::sync::atomic::Ordering::SeqCst);
            }
        });
        let written = || written.load(std::sync::atomic::Ordering::SeqCst);
        while written() < 50 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }

        let copy = copies.join("copy.db");
        for force in [false, true, true] {
            let before = written();
            backup(&data, &copy, force).await.unwrap();
            // The writer goes on.
            let after = written();
            while written() == after {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            assert_eq!(names(&copies), ["copy.db"]);
            let mut db = SqliteConnectOptions::new()
                .filename(&copy)
                .read_only(true)
                .connect()
                .await
                .unwrap();
            let check: String = sqlx::query_scalar("PRAGMA integrity_check")
                .fetch_one(&mut db)
                .await
                .unwrap();
            assert_eq!(check, "ok");
            let (a, b): (i64, i64) =
                sqlx::query_as("SELECT (SELECT count(*) FROM a), (SELECT count(*) FROM b)")
                    .fetch_one(&mut db)
                    .await
                    .unwrap();
            assert_eq!(a, b);
            assert!(a >= before);
            db.close().await.unwrap();
        }
        writer.abort();
        let _ = writer.await;
        db.close().await;
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn backup_refusals_leave_everything_alone() {
        let dir = temp_dir("refusals");
        let (data, copies) = (dir.join("data"), dir.join("copies"));
        fs::create_dir(&copies).unwrap();
        let refused = async |data: &Path, file: &Path, force: bool| {
            format!("{:#}", backup(data, file, force).await.unwrap_err())
        };
        let copy = copies.join("copy.db");

        let error = refused(&data, &copy, false).await;
        assert!(error.contains("reading the database"), "{error}");
        assert!(!data.exists());

        open(&data).await.unwrap().close().await;
        fs::write(&copy, "previous").unwrap();
        let error = refused(&data, &copy, false).await;
        assert!(error.contains("already exists"), "{error}");
        let error = refused(&data, &dir.join("missing/copy.db"), false).await;
        assert!(error.contains("missing"), "{error}");
        let error = refused(&data, &copies, true).await;
        assert!(error.contains("not a regular file"), "{error}");

        // The live database, by any name.
        let mut live: Vec<_> = ["delire.db", "delire.db-wal", "delire.db-shm", "DELIRE.DB"]
            .map(|name| data.join(name))
            .to_vec();
        live.push(copies.join("../data/delire.db"));
        #[cfg(unix)]
        {
            let link = dir.join("link");
            std::os::unix::fs::symlink(data.join(FILE), &link).unwrap();
            live.push(link);
            let link = dir.join("data-link");
            std::os::unix::fs::symlink(&data, &link).unwrap();
            live.push(link.join("delire.db-wal"));
        }
        let before = fs::read(data.join(FILE)).unwrap();
        for file in live {
            for force in [false, true] {
                let error = refused(&data, &file, force).await;
                assert!(error.contains("live database"), "{error}");
            }
        }
        assert_eq!(fs::read(data.join(FILE)).unwrap(), before);
        assert_eq!(names(&data), [FILE]);

        // A copy that fails halfway.
        let broken = dir.join("broken");
        fs::create_dir(&broken).unwrap();
        fs::write(broken.join(FILE), "not a database".repeat(100)).unwrap();
        refused(&broken, &copy, true).await;
        refused(&broken, &copies.join("other.db"), false).await;
        assert_eq!(names(&copies), ["copy.db"]);
        assert_eq!(fs::read(&copy).unwrap(), b"previous");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&copy, fs::Permissions::from_mode(0o644)).unwrap();
            backup(&data, &copy, true).await.unwrap();
            let mode = fs::metadata(&copy).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
