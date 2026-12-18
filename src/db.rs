use crate::id;
use crate::search::History;
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One row per run of a command.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS history (
    id        TEXT PRIMARY KEY,  -- UUID, 32 hex digits
    timestamp INTEGER NOT NULL,  -- start, ns since the Unix epoch
    duration  INTEGER NOT NULL,  -- ns; -1 while running
    exit      INTEGER NOT NULL,  -- exit status; -1 while running
    command   TEXT NOT NULL,
    cwd       TEXT NOT NULL,
    session   TEXT NOT NULL,     -- one id per shell
    hostname  TEXT NOT NULL      -- host:user
);
";

const VERSION: i64 = 1;

pub struct Db {
    conn: Connection,
}

/// A command about to run.
pub struct Start<'a> {
    pub command: &'a str,
    pub cwd: &'a str,
    pub session: &'a str,
    pub hostname: &'a str,
    /// Nanoseconds since the Unix epoch.
    pub timestamp: i64,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

/// `$CTRLRSEARCH_DB`, or `ctrlrsearch/history.db` in the XDG data directory.
pub fn default_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("CTRLRSEARCH_DB").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        // A relative one would mean another history in every directory.
        if path.is_relative() {
            bail!(
                "CTRLRSEARCH_DB has to be an absolute path, not {}",
                path.display()
            );
        }
        return Ok(path);
    }
    Ok(data_home()?.join("ctrlrsearch/history.db"))
}

fn data_home() -> Result<PathBuf> {
    // A relative XDG_DATA_HOME is to be ignored, says the specification.
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|d| d.is_absolute())
    {
        return Ok(dir);
    }
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .context("HOME is not set, so there is no place for the history: set CTRLRSEARCH_DB")?;
    Ok(PathBuf::from(home).join(".local/share"))
}

impl Db {
    /// Opens the history at `path`, creating it, and the folder it is in, on
    /// first use: readable by the owner only, since a shell history tends to
    /// hold a secret or two.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty())
            && !dir.exists()
        {
            create_private_dir(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        }
        // Made here, not by SQLite: SQLite would create the file as the umask
        // allows, readable by others until a chmod, and whoever opened it in
        // between could go on reading. The -wal and -shm files that SQLite
        // adds get the permissions of this one.
        create_private_file(path).with_context(|| format!("cannot open {}", path.display()))?;
        let conn =
            Connection::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        // Several shells write at once; rather wait for a lock than drop a command.
        conn.busy_timeout(Duration::from_secs(5))?;
        // While another shell switches the new file to its journal mode,
        // SQLite does not wait for the lock but gives up at once. Every
        // step is harmless to repeat, so it is tried again for a while.
        let mut tries = 0;
        let version = loop {
            match Self::prepare(&conn, path) {
                Err(err) if tries < 200 && is_busy(&err) => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                result => break result?,
            }
        };
        if version != VERSION {
            bail!(
                "{} has format {version}, this ctrlrsearch knows format {VERSION}: update ctrlrsearch",
                path.display()
            );
        }
        conn.execute_batch("PRAGMA synchronous = NORMAL")?;
        Ok(Db { conn })
    }

    /// Creates the table in a new file. Returns the format of the file.
    fn prepare(conn: &Connection, path: &Path) -> Result<i64> {
        let version = |conn: &Connection| -> rusqlite::Result<i64> {
            conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        };
        let found = version(conn)?;
        if found != 0 {
            return Ok(found);
        }
        // New, unless it is another program's database that CTRLRSEARCH_DB
        // points at. That one is not ours to change.
        let tables: i64 = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
        // The version read once more: another shell may have created the
        // history just now, tables and version in one step.
        if tables > 0 && version(conn)? == 0 {
            bail!(
                "{} is some other database, not a ctrlrsearch history",
                path.display()
            );
        }
        // WAL: readers (the picker) never block the writers (the hooks).
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        // In one step: several shells may be creating the history at once.
        conn.execute_batch(&format!(
            "BEGIN IMMEDIATE; {SCHEMA} PRAGMA user_version = {VERSION}; COMMIT;"
        ))?;
        Ok(version(conn)?)
    }

    /// Opens the history at `path` if there is one. For what only makes
    /// sense on an existing history, and must not bring a deleted one back.
    pub fn open_existing(path: &Path) -> Result<Option<Self>> {
        if path.exists() {
            Self::open(path).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Records a command that is about to run and returns the entry's id.
    pub fn start(&self, entry: &Start) -> Result<String> {
        let id = id::new();
        self.conn.execute(
            "INSERT INTO history (id, timestamp, duration, exit, command, cwd, session, hostname)
             VALUES (?1, ?2, -1, -1, ?3, ?4, ?5, ?6)",
            params![
                id,
                entry.timestamp,
                entry.command,
                entry.cwd,
                entry.session,
                entry.hostname
            ],
        )?;
        Ok(id)
    }

    /// Records that the command of entry `id` finished at `now` with `exit`.
    /// False if there is no such running entry.
    pub fn end(&self, id: &str, exit: i64, now: i64) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE history SET exit = ?2, duration = max(?3 - timestamp, 0)
             WHERE id = ?1 AND duration = -1",
            params![id, exit, now],
        )?;
        Ok(changed > 0)
    }

    /// The whole history, as seen from the directory `cwd` in shell `session`.
    pub fn history(&self, cwd: &str, session: &str) -> Result<History> {
        let mut stmt = self
            .conn
            .prepare("SELECT command, timestamp, cwd = ?1, session = ?2 FROM history")?;
        let mut rows = stmt.query(params![cwd, session])?;
        let mut history = History::builder();
        while let Some(row) = rows.next()? {
            // Not `get::<String>`: that would fail the whole picker on one
            // command that is not valid UTF-8.
            let command = String::from_utf8_lossy(row.get_ref(0)?.as_bytes()?);
            history.add(&command, row.get(1)?, row.get(2)?, row.get(3)?);
        }
        Ok(history.finish())
    }

    /// Deletes every run of `command`, overwriting it in the file as well.
    pub fn forget(&self, command: &str) -> Result<usize> {
        self.conn
            .query_row("PRAGMA secure_delete = ON", [], |_| Ok(()))?;
        let deleted = self
            .conn
            .execute("DELETE FROM history WHERE command = ?1", [command])?;
        // The deleted rows still sit in the write-ahead log, until it is
        // folded into the file; that has to wait while another picker reads.
        for _ in 0..20 {
            let busy: i64 = self
                .conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
            if busy == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(deleted)
    }
}

fn is_busy(err: &anyhow::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
    err.downcast_ref::<rusqlite::Error>()
        .and_then(rusqlite::Error::sqlite_error_code)
        .is_some_and(|code| matches!(code, DatabaseBusy | DatabaseLocked))
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// An empty file that only its owner can read and write, unless there is a
/// file at `path` already; that one is left as it is.
fn create_private_file(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Scope;

    fn temp() -> (tempfile::TempDir, Db) {
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(&tmp.path().join("data/ctrlrsearch/history.db")).unwrap();
        (tmp, db)
    }

    fn start(db: &Db, command: &str, timestamp: i64) -> String {
        db.start(&Start {
            command,
            cwd: "/work",
            session: "s1",
            hostname: "box:me",
            timestamp,
        })
        .unwrap()
    }

    /// id, timestamp, duration, exit, command, cwd, session, hostname.
    type Row = (String, i64, i64, i64, String, String, String, String);

    fn rows(db: &Db) -> Vec<Row> {
        db.conn
            .prepare("SELECT * FROM history ORDER BY timestamp")
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn records_a_command_from_start_to_end() {
        let (_tmp, db) = temp();
        let id = start(&db, "sleep 1", 1_000);
        assert_eq!(id.len(), 32);
        assert_eq!(
            rows(&db),
            [(
                id.clone(),
                1_000,
                -1,
                -1,
                "sleep 1".into(),
                "/work".into(),
                "s1".into(),
                "box:me".into()
            )]
        );
        assert!(db.end(&id, 130, 4_000).unwrap());
        let row = &rows(&db)[0];
        assert_eq!((row.2, row.3), (3_000, 130));
    }

    #[test]
    fn ending_twice_or_an_unknown_entry_changes_nothing() {
        let (_tmp, db) = temp();
        let id = start(&db, "true", 1_000);
        assert!(db.end(&id, 0, 2_000).unwrap());
        assert!(!db.end(&id, 1, 9_000).unwrap());
        assert!(!db.end("nope", 1, 9_000).unwrap());
        let row = &rows(&db)[0];
        assert_eq!((row.2, row.3), (1_000, 0));
    }

    #[test]
    fn a_clock_that_went_backwards_gives_no_negative_duration() {
        let (_tmp, db) = temp();
        let id = start(&db, "true", 5_000);
        db.end(&id, 0, 4_000).unwrap();
        assert_eq!(rows(&db)[0].2, 0);
    }

    #[test]
    fn the_same_command_can_start_twice_in_the_same_instant() {
        let (_tmp, db) = temp();
        assert_ne!(start(&db, "ls", 7), start(&db, "ls", 7));
        assert_eq!(rows(&db).len(), 2);
    }

    #[test]
    fn the_history_is_private_to_its_owner() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, db) = temp();
        start(&db, "ls", 1);
        let dir = tmp.path().join("data/ctrlrsearch");
        let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            assert_eq!(mode(&path), 0o600, "{}", path.display());
        }
    }

    #[test]
    fn the_history_file_is_private_from_the_moment_it_exists() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("h.db");
        create_private_file(&path).unwrap();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        // An existing file keeps what is in it.
        std::fs::write(&path, b"data").unwrap();
        create_private_file(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"data");
    }

    #[test]
    fn reopens_an_existing_history() {
        let (tmp, db) = temp();
        start(&db, "ls", 1);
        drop(db);
        let db = Db::open(&tmp.path().join("data/ctrlrsearch/history.db")).unwrap();
        start(&db, "pwd", 2);
        assert_eq!(rows(&db).len(), 2);
    }

    #[test]
    fn refuses_a_history_from_a_newer_version() {
        let (tmp, db) = temp();
        db.conn.execute_batch("PRAGMA user_version = 2").unwrap();
        drop(db);
        let err = Db::open(&tmp.path().join("data/ctrlrsearch/history.db"))
            .err()
            .unwrap();
        assert!(err.to_string().contains("format 2"), "{err}");
    }

    #[test]
    fn loads_the_history_relative_to_a_directory_and_session() {
        let (_tmp, db) = temp();
        start(&db, "ls", 1);
        start(&db, "ls", 5);
        db.start(&Start {
            command: "make",
            cwd: "/elsewhere",
            session: "s2",
            hostname: "box:me",
            timestamp: 3,
        })
        .unwrap();
        let history = db.history("/work", "s2").unwrap();
        let texts = |scope| -> Vec<String> {
            history
                .candidates(scope, false)
                .iter()
                .map(|&h| history.text(h).to_owned())
                .collect()
        };
        assert_eq!(texts(Scope::All), ["ls", "make"]);
        assert_eq!(texts(Scope::Directory), ["ls"]);
        assert_eq!(texts(Scope::Session), ["make"]);
    }

    #[test]
    fn a_command_that_is_not_valid_utf8_still_loads() {
        let (_tmp, db) = temp();
        start(&db, "ls", 1);
        db.conn
            .execute("UPDATE history SET command = CAST(x'6c73ff' AS TEXT)", [])
            .unwrap();
        let history = db.history("/", "s").unwrap();
        assert_eq!(history.commands()[0].text, "ls\u{fffd}");
    }

    #[test]
    fn forgets_every_run_of_a_command() {
        let (_tmp, db) = temp();
        start(&db, "export TOKEN=hunter2", 1);
        start(&db, "export TOKEN=hunter2", 2);
        start(&db, "ls", 3);
        assert_eq!(db.forget("export TOKEN=hunter2").unwrap(), 2);
        assert_eq!(rows(&db).len(), 1);
        assert_eq!(db.forget("export TOKEN=hunter2").unwrap(), 0);
    }

    #[test]
    fn a_forgotten_command_is_gone_from_the_files_too() {
        let (tmp, db) = temp();
        start(&db, "export TOKEN=hunter2-very-secret", 1);
        start(&db, "ls", 2);
        db.forget("export TOKEN=hunter2-very-secret").unwrap();
        for entry in std::fs::read_dir(tmp.path().join("data/ctrlrsearch")).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            let found = bytes
                .windows(b"hunter2-very-secret".len())
                .any(|w| w == b"hunter2-very-secret");
            assert!(!found, "still in {}", path.display());
        }
    }

    #[test]
    fn refuses_to_take_over_another_programs_database() {
        // With CTRLRSEARCH_DB pointing at it by mistake.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("other.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE history (id TEXT, command TEXT)")
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        let err = Db::open(&path).err().unwrap();
        assert!(err.to_string().contains("some other database"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn many_shells_can_create_the_history_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("h.db");
        std::thread::scope(|scope| {
            for i in 0..32 {
                let path = &path;
                scope.spawn(move || {
                    let db = Db::open(path).unwrap();
                    start(&db, &format!("command {i}"), i);
                });
            }
        });
        assert_eq!(rows(&Db::open(&path).unwrap()).len(), 32);
    }

    /// Not a test: prints how long the picker's work takes on a history the
    /// size of a few years of heavy use.
    /// `cargo test --release -- --ignored --nocapture timings`
    #[test]
    #[ignore]
    fn timings() {
        use crate::search::Searcher;
        use std::time::Instant;
        const ROWS: i64 = 150_000;
        let (_tmp, db) = temp();
        let words = [
            "git",
            "status",
            "commit",
            "-m",
            "cargo",
            "test",
            "--release",
            "docker",
            "run",
            "kubectl",
            "get",
            "pods",
            "ssh",
            "prod",
            "ls",
            "-la",
            "cd",
            "src",
            "make",
            "build",
            "npm",
            "install",
            "curl",
            "https://example.com/api/v1/items",
            "grep",
            "-rn",
            "TODO",
            "vim",
            "README.md",
            "python3",
            "manage.py",
            "migrate",
            "rg",
            "--files",
            "tmux",
        ];
        db.conn.execute_batch("BEGIN").unwrap();
        let mut seed = 42u64;
        let mut next = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for i in 0..ROWS {
            // About 3 runs per distinct command, as in a real history.
            let variant = next(ROWS as u64 / 3);
            let mut command = String::new();
            let mut pick = variant;
            for _ in 0..3 + variant % 5 {
                command.push_str(words[(pick % words.len() as u64) as usize]);
                command.push(' ');
                pick = pick / words.len() as u64 + variant % 7;
            }
            command.push_str(&variant.to_string());
            db.conn
                .execute(
                    "INSERT INTO history VALUES (?1, ?2, 1, 0, ?3, ?4, ?5, 'box:me')",
                    params![
                        format!("{i:032x}"),
                        i * 1_000_000_000,
                        command,
                        format!("/home/me/project{}", next(40)),
                        format!("session{}", i / 200),
                    ],
                )
                .unwrap();
        }
        db.conn.execute_batch("COMMIT").unwrap();

        let t = Instant::now();
        let history = db.history("/home/me/project7", "session749").unwrap();
        println!(
            "load {ROWS} rows, {} distinct: {:?}",
            history.commands().len(),
            t.elapsed()
        );
        let t = Instant::now();
        let all = history.candidates(Scope::All, true);
        println!("candidates: {:?}", t.elapsed());
        let mut searcher = Searcher::default();
        for query in [
            "g",
            "git",
            "git st",
            "dkr rn",
            "kubectl get pods 4711",
            "zzzzqq",
        ] {
            let t = Instant::now();
            let hits = searcher.search(&history, &all, query);
            println!("search {query:?}: {} hits in {:?}", hits.len(), t.elapsed());
        }
        let t = Instant::now();
        start(&db, "one more", ROWS * 1_000_000_000);
        println!("start: {:?}", t.elapsed());
        let t = Instant::now();
        db.forget("one more").unwrap();
        println!("forget: {:?}", t.elapsed());
    }
}
