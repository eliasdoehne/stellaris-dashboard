//! Native Rust serving-layer acceleration (read-only SQLite -> compact JSON / Voronoi geometry).
//!
//! Pure-Rust submodules (`jw`, `voronoi`, `galaxy`, `graphs`) stay independent of PyO3 so
//! `cargo test` runs without linking `libpython`. `py_api` exposes thin GIL-released PyO3 bindings.

pub mod galaxy;
pub mod graphs;
pub mod jw;
pub mod py_api;
pub mod voronoi;

use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

/// Open a campaign SQLite database read-only with a bounded 8 MB page cache.
///
/// The cache is freed as soon as the returned `Connection` drops, keeping server RSS bounded
/// across many campaigns.
pub fn open_readonly(db_path: &str) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(30))?;
    conn.execute_batch("PRAGMA query_only = ON; PRAGMA cache_size = -8192;")?;
    Ok(conn)
}
