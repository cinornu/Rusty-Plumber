use crate::ffi::{self, BookOp, Site, Sites};
use rusqlite::{Connection, params};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
};

type Command = (BookOp, String, u16);
pub struct Book {
    queue: Option<mpsc::SyncSender<Command>>,
    view: Arc<Mutex<Sites>>,
    worker: Option<thread::JoinHandle<()>>,
}
fn open(root: PathBuf) -> rusqlite::Result<Connection> {
    let db = Connection::open(root.join("sessions.sqlite3"))?;
    db.busy_timeout(std::time::Duration::from_millis(500))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS sites(
        host TEXT NOT NULL COLLATE NOCASE, port INTEGER NOT NULL, favorite INTEGER NOT NULL DEFAULT 0,
        seen INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(host,port))")?;
    Ok(db)
}
fn update(db: &Connection, (op, host, port): Command) -> rusqlite::Result<()> {
    let sql = match op {
        BookOp::Visit => {
            "INSERT INTO sites(host,port,seen) VALUES (?1,?2,unixepoch())
            ON CONFLICT(host,port) DO UPDATE SET seen=excluded.seen"
        }
        BookOp::Favorite => {
            "INSERT INTO sites(host,port,favorite) VALUES (?1,?2,1)
            ON CONFLICT(host,port) DO UPDATE SET favorite=1"
        }
        BookOp::Forget => "UPDATE sites SET seen=0 WHERE host=?1 AND port=?2",
        BookOp::Unfavorite => "UPDATE sites SET favorite=0 WHERE host=?1 AND port=?2",
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    let tx = db.unchecked_transaction()?;
    tx.execute(sql, params![host, port])?;
    tx.execute("DELETE FROM sites WHERE seen=0 AND favorite=0", [])?;
    tx.commit()
}
fn list(db: &Connection) -> rusqlite::Result<Vec<Site>> {
    db.prepare("SELECT host,port,favorite,seen FROM sites ORDER BY seen DESC,rowid DESC")?
        .query_map([], |r| {
            Ok(Site {
                host: r.get(0)?,
                port: r.get(1)?,
                favorite: r.get(2)?,
                seen: r.get(3)?,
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
impl Book {
    pub fn change(&self, op: BookOp, host: String, port: u16) -> bool {
        !host.is_empty()
            && port > 0
            && self
                .queue
                .as_ref()
                .is_some_and(|q| q.try_send((op, host, port)).is_ok())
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
        update(&db, (op, "demo".into(), port)).unwrap();
    }
    drop(db);
    let db = open(dir.path().into()).unwrap();
    let rows = list(&db).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].port == 2222 && rows[0].seen > 0 && !rows[0].favorite);
    assert!(rows[1].port == 22 && rows[1].seen == 0 && rows[1].favorite);
    update(&db, (BookOp::Unfavorite, "demo".into(), 22)).unwrap();
    assert_eq!(list(&db).unwrap().len(), 1);
}
