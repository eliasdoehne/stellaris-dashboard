use rusqlite::{Connection, OpenFlags};
use rustc_hash::FxHashMap;
use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_CONNS_PER_GAME: usize = 6;

pub struct DbPool {
    db_dir: PathBuf,
    pools: Mutex<FxHashMap<String, VecDeque<Connection>>>,
}

impl DbPool {
    pub fn new(db_dir: PathBuf) -> Self {
        Self {
            db_dir,
            pools: Mutex::new(FxHashMap::default()),
        }
    }

    pub fn db_file(&self, game_id: &str) -> PathBuf {
        self.db_dir.join(format!("{}.db", game_id))
    }

    pub fn open_readonly(path: &Path) -> rusqlite::Result<Connection> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.pragma_update(None, "query_only", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "cache_size", -16000i64)?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        Ok(conn)
    }

    pub fn checkout(self: &Arc<Self>, game_id: &str) -> rusqlite::Result<PooledConn> {
        let maybe_conn = {
            let mut pools = self.pools.lock().unwrap();
            pools.get_mut(game_id).and_then(|q| q.pop_front())
        };
        let conn = match maybe_conn {
            Some(c) => c,
            None => Self::open_readonly(&self.db_file(game_id))?,
        };
        Ok(PooledConn {
            pool: Arc::clone(self),
            game_id: game_id.to_string(),
            conn: Some(conn),
        })
    }

    pub fn invalidate_game(&self, game_id: &str) {
        let mut pools = self.pools.lock().unwrap();
        pools.remove(game_id);
    }

    fn return_conn(&self, game_id: String, conn: Connection) {
        let mut pools = self.pools.lock().unwrap();
        let q = pools.entry(game_id).or_default();
        if q.len() < MAX_CONNS_PER_GAME {
            q.push_back(conn);
        }
    }
}

pub struct PooledConn {
    pool: Arc<DbPool>,
    game_id: String,
    conn: Option<Connection>,
}

impl Deref for PooledConn {
    type Target = Connection;
    fn deref(&self) -> &Self::Target {
        self.conn.as_ref().unwrap()
    }
}

impl DerefMut for PooledConn {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.conn.as_mut().unwrap()
    }
}

impl Drop for PooledConn {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.pool.return_conn(std::mem::take(&mut self.game_id), conn);
        }
    }
}
