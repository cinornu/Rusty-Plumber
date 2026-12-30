use crate::ffi::{self, BookOp, Site, Sites};
use rusqlite::{Connection, params};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
};

type Command = (BookOp, String, u16, String, bool);
pub struct Book {
    queue: Option<mpsc::SyncSender<Command>>,
    view: Arc<Mutex<Sites>>,
    worker: Option<thread::JoinHandle<()>>,
}
fn open(root: PathBuf) -> rusqlite::Result<Connection> {
    let path = crate::paths::resolve_data_entry(&root, "sessions.sqlite3");
    let check_paths = || {
        crate::paths::ensure_directory(path.parent().unwrap())?;
        crate::paths::check_entry(&path)?;
        for name in [
            "sessions.sqlite3-journal",
            "sessions.sqlite3-wal",
            "sessions.sqlite3-shm",
        ] {
            crate::paths::check_entry(&path.with_file_name(name))?;
        }
        Ok::<(), std::io::Error>(())
    };
    check_paths().map_err(|e| {
        rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
            Some(e.to_string()),
        )
    })?;
    let mut db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_millis(500))?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS sites(
        host TEXT NOT NULL COLLATE NOCASE, port INTEGER NOT NULL, favorite INTEGER NOT NULL DEFAULT 0,
        seen INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(host,port))")?;
    if !tx.column_exists(None, c"sites", c"alias")? {
        tx.execute(
            "ALTER TABLE sites ADD COLUMN alias TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    if !tx.column_exists(None, c"sites", c"sftp")? {
        tx.execute(
            "ALTER TABLE sites ADD COLUMN sftp INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
    }
    tx.commit()?;
    Ok(db)
}
fn update(db: &Connection, (op, host, port, alias, sftp): Command) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    match op {
        BookOp::Visit => tx.execute(
            "INSERT INTO sites(host,port,seen,sftp) VALUES (?1,?2,unixepoch(),?3)
            ON CONFLICT(host,port) DO UPDATE SET seen=excluded.seen, sftp=excluded.sftp",
            params![host, port, i64::from(sftp)],
        )?,
        BookOp::Favorite => tx.execute(
            "INSERT INTO sites(host,port,favorite,alias) VALUES (?1,?2,1,?3)
            ON CONFLICT(host,port) DO UPDATE SET favorite=1,
            alias=coalesce(nullif(excluded.alias,''),sites.alias)",
            params![host, port, alias],
        )?,
        BookOp::Forget => tx.execute(
            "UPDATE sites SET seen=0 WHERE host=?1 AND port=?2",
            params![host, port],
        )?,
        BookOp::Unfavorite => tx.execute(
            "UPDATE sites SET favorite=0 WHERE host=?1 AND port=?2",
            params![host, port],
        )?,
        BookOp::SetAlias => tx.execute(
            "UPDATE sites SET alias=?3 WHERE host=?1 AND port=?2",
            params![host, port, alias],
        )?,
        BookOp::ClearHistory => tx.execute("UPDATE sites SET seen=0 WHERE seen<>0", [])?,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    tx.execute("DELETE FROM sites WHERE seen=0 AND favorite=0", [])?;
    tx.commit()
}
fn list(db: &Connection) -> rusqlite::Result<Vec<Site>> {
    db.prepare(
        "SELECT host,port,favorite,seen,alias,sftp FROM sites ORDER BY seen DESC,rowid DESC",
    )?
    .query_map([], |r| {
        Ok(Site {
            host: r.get(0)?,
            port: r.get(1)?,
            favorite: r.get(2)?,
            seen: r.get(3)?,
            alias: r.get(4)?,
            sftp: r.get::<_, i64>(5)? != 0,
        })
    })?
    .collect()
}
pub fn open_book(root: String) -> Box<Book> {
    let view = Arc::new(Mutex::new(Sites::default()));
    let state = view.clone();
    let (queue, rx) = mpsc::sync_channel(128);
    let worker = thread::spawn(move || {
        let db = open(root.into());
        let mut cmd = None;
        loop {
            let rows = match &db {
                Ok(c) => cmd
                    .take()
                    .map_or(Ok(()), |v| update(c, v))
                    .and_then(|_| list(c)),
                Err(_) => Err(rusqlite::Error::InvalidQuery),
            };
            {
                let mut data = state.lock().unwrap();
                data.version += 1;
                data.failed = rows.is_err();
                if let Ok(rows) = rows {
                    data.entries = rows;
                }
            }
            ffi::wake();
            let Ok(next) = rx.recv() else { break };
            cmd = Some(next);
        }
    });
    Box::new(Book {
        queue: Some(queue),
        view,
        worker: Some(worker),
    })
}
fn valid_alias(value: &str) -> bool {
    value.encode_utf16().count() <= 64
        && !value.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
impl Book {
    pub fn change(&self, op: BookOp, host: String, port: u16, alias: String) -> bool {
        let alias = alias.trim();
        if (op != BookOp::ClearHistory && !crate::trust::valid_target(&host, port))
            || !valid_alias(alias)
        {
            return false;
        }
        self.queue
            .as_ref()
            .is_some_and(|q| q.try_send((op, host, port, alias.into(), true)).is_ok())
    }
    pub fn visit(&self, host: String, port: u16, sftp: bool) -> bool {
        if !crate::trust::valid_target(&host, port) {
            return false;
        }
        self.queue.as_ref().is_some_and(|q| {
            q.try_send((BookOp::Visit, host, port, String::new(), sftp))
                .is_ok()
        })
    }
    pub fn sites(&self, seen: u64) -> Sites {
        let data = self.view.lock().unwrap();
        if data.version == seen {
            Sites::default()
        } else {
            data.clone()
        }
    }
}
impl Drop for Book {
    fn drop(&mut self) {
        self.queue.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
#[test]
fn history_and_favorites_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(dir.path().into()).unwrap();
    for (op, port) in [
        (BookOp::Visit, 22),
        (BookOp::Favorite, 22),
        (BookOp::Visit, 2222),
        (BookOp::Forget, 22),
    ] {
        update(&db, (op, "demo".into(), port, String::new(), true)).unwrap();
    }
    drop(db);
    let db = open(dir.path().into()).unwrap();
    let rows = list(&db).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].port == 2222 && rows[0].seen > 0 && !rows[0].favorite && rows[0].sftp);
    assert!(rows[1].port == 22 && rows[1].seen == 0 && rows[1].favorite && rows[1].sftp);
    update(
        &db,
        (BookOp::Unfavorite, "demo".into(), 22, String::new(), true),
    )
    .unwrap();
    assert_eq!(list(&db).unwrap().len(), 1);
}

#[test]
fn migrate_profiles_and_clear_only_history() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = Connection::open(dir.path().join("sessions.sqlite3")).unwrap();
    legacy.execute_batch("CREATE TABLE sites(
        host TEXT NOT NULL COLLATE NOCASE, port INTEGER NOT NULL, favorite INTEGER NOT NULL DEFAULT 0,
        seen INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(host,port));
        INSERT INTO sites VALUES ('Example.org',22,1,123),('example.org',2222,0,456);").unwrap();
    drop(legacy);
    let db = open(dir.path().into()).unwrap();
    let rows = list(&db).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[1].favorite && rows[1].alias.is_empty() && rows[1].seen == 123 && rows[1].sftp);
    let change = |op, port, name: &str| {
        update(&db, (op, "example.org".into(), port, name.into(), true)).unwrap()
    };
    change(BookOp::SetAlias, 22, "개발");
    change(BookOp::SetAlias, 2222, "임시");
    update(
        &db,
        (
            BookOp::Visit,
            "example.org".into(),
            22,
            String::new(),
            false,
        ),
    )
    .unwrap();
    change(BookOp::Favorite, 22, "");
    change(BookOp::Favorite, 443, "직접 등록");
    let rows = list(&db).unwrap();
    assert_eq!(rows[0].alias, "개발");
    assert!(!rows[0].sftp);
    assert_eq!(rows[1].alias, "임시");
    assert!(rows[1].sftp);
    assert!(rows[2].seen == 0 && rows[2].favorite && rows[2].sftp);
    change(BookOp::ClearHistory, 0, "");
    drop(db);
    let db = open(dir.path().into()).unwrap();
    let rows = list(&db).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.seen == 0 && r.favorite));
    assert_eq!(rows[1].alias, "개발");
    assert!(!rows[1].sftp);
    update(
        &db,
        (
            BookOp::SetAlias,
            "example.org".into(),
            22,
            String::new(),
            true,
        ),
    )
    .unwrap();
    assert!(list(&db).unwrap()[1].alias.is_empty());
    assert!(valid_alias("한글") && valid_alias(""));
    assert!(
        !valid_alias("fake\n[target]")
            && !valid_alias("\u{202e}test")
            && !valid_alias(&"a".repeat(65))
    );
}

#[cfg(unix)]
#[test]
fn sqlite_rejects_linked_sidecars() {
    use std::{fs, os::unix::fs::symlink};

    for name in [
        "sessions.sqlite3-journal",
        "sessions.sqlite3-wal",
        "sessions.sqlite3-shm",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let data = crate::paths::data_dir(dir.path());
        fs::create_dir(&data).unwrap();
        let target = dir.path().join("outside");
        fs::write(&target, b"untouched").unwrap();
        symlink(&target, data.join(name)).unwrap();
        let error = open(dir.path().into()).unwrap_err();
        assert!(
            matches!(error, rusqlite::Error::SqliteFailure(code, Some(message))
            if code.extended_code.get() == rusqlite::ffi::SQLITE_CANTOPEN
                && message.contains("Symbolic link or reparse point"))
        );
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        assert!(!data.join("sessions.sqlite3").exists());
    }
}
