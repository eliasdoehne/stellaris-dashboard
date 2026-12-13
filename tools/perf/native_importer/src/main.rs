mod clausewitz_json;
mod extract_full;
mod proc_core;
mod proc_events;
mod schema;
mod sink;
mod state;
mod writer_compat;
mod writer_v2;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use rusqlite::Connection;

use crate::extract_full::{extract_save_direct, extract_save_overlapped, OwnedSave};
use crate::proc_core::run_all_processors;
use crate::schema::{COMPAT_INDEXES_SQL, COMPAT_TABLES_SQL, V2_INDEXES_SQL, V2_TABLES_SQL};
use crate::sink::NullSink;
use crate::state::CampaignState;
use crate::writer_compat::CompatSqliteSink;
use crate::writer_v2::V2SqliteSink;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SchemaMode {
    Compat,
    V2,
}

fn configure_sqlite(conn: &Connection, bulk_unsafe_sync: bool, journal_off: bool) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA page_size = 8192;
         PRAGMA cache_size = -64000;
         PRAGMA temp_store = MEMORY;
         PRAGMA mmap_size = 268435456;
         PRAGMA foreign_keys = OFF;",
    )?;
    if journal_off {
        conn.execute_batch(
            "PRAGMA locking_mode = EXCLUSIVE;
             PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;",
        )?;
    } else if bulk_unsafe_sync {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = OFF;",
        )?;
    } else {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;",
        )?;
    }
    Ok(())
}

fn init_schema(conn: &Connection, mode: SchemaMode, create_indexes_now: bool) -> rusqlite::Result<()> {
    match mode {
        SchemaMode::Compat => {
            conn.execute_batch(COMPAT_TABLES_SQL)?;
            if create_indexes_now {
                conn.execute_batch(COMPAT_INDEXES_SQL)?;
            }
        }
        SchemaMode::V2 => {
            conn.execute_batch(V2_TABLES_SQL)?;
            if create_indexes_now {
                conn.execute_batch(V2_INDEXES_SQL)?;
            }
        }
    }
    Ok(())
}

fn create_deferred_indexes(conn: &Connection, mode: SchemaMode) -> rusqlite::Result<()> {
    match mode {
        SchemaMode::Compat => conn.execute_batch(COMPAT_INDEXES_SQL)?,
        SchemaMode::V2 => conn.execute_batch(V2_INDEXES_SQL)?,
    }
    Ok(())
}

/// Live single-save-at-a-time mode:
/// Overlapped streaming inflate + parallel direct extract -> immediate WAL transaction commit.
/// Reports per-save latency breakdown (read+extract, db+commit, drop, total).
fn run_live_mode(
    db_path: &Path,
    game_name: &str,
    saves: &[PathBuf],
    mode: SchemaMode,
    extract_workers: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    if db_path.exists() {
        let _ = std::fs::remove_file(db_path);
        let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
    }
    let t_total0 = Instant::now();
    let conn = Connection::open(db_path)?;
    configure_sqlite(&conn, false, false)?;
    init_schema(&conn, mode, true)?;
    let t_schema = t_total0.elapsed();

    let mut state = CampaignState::new(game_name.to_string());
    let mut sum_ext_ms = 0.0f64;
    let mut sum_db_ms = 0.0f64;
    let mut sum_drop_ms = 0.0f64;
    let mut total_raw_bytes = 0usize;

    for (i, path) in saves.iter().enumerate() {
        let t0 = Instant::now();
        let zip_bytes = std::fs::read(path)?;
        let owned = if extract_workers == 0 {
            extract_save_direct(&zip_bytes, true)
                .map_err(|e| format!("extract {:?}: {}", path, e))?
        } else {
            extract_save_overlapped(&zip_bytes, extract_workers, true)
                .map_err(|e| format!("extract {:?}: {}", path, e))?
        };
        let t1 = Instant::now();
        let save_raw_len = owned.raw_len();
        total_raw_bytes += save_raw_len;

        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let res = match mode {
            SchemaMode::Compat => {
                let mut sink = CompatSqliteSink::new(&conn);
                run_all_processors(&mut state, owned.data(), &mut sink)
            }
            SchemaMode::V2 => {
                let mut sink = V2SqliteSink::new(&conn);
                run_all_processors(&mut state, owned.data(), &mut sink)
            }
        };
        res?;
        conn.execute_batch("COMMIT;")?;
        let t2 = Instant::now();

        drop(owned);
        drop(zip_bytes);
        let t3 = Instant::now();

        let ext_ms = (t1 - t0).as_secs_f64() * 1000.0;
        let db_ms = (t2 - t1).as_secs_f64() * 1000.0;
        let drop_ms = (t3 - t2).as_secs_f64() * 1000.0;
        sum_ext_ms += ext_ms;
        sum_db_ms += db_ms;
        sum_drop_ms += drop_ms;
        if saves.len() <= 20 || i == 0 || i + 1 == saves.len() {
            println!(
                "  [{:2}/{}] {:26} ({:5.1} MB) | ext={:5.1}ms  db+commit={:5.1}ms  drop={:4.1}ms  total={:5.1}ms",
                i + 1,
                saves.len(),
                path.file_name().unwrap_or_default().to_string_lossy(),
                save_raw_len as f64 / 1e6,
                ext_ms,
                db_ms,
                drop_ms,
                ext_ms + db_ms + drop_ms
            );
        }
    }
    let wall_s = t_total0.elapsed().as_secs_f64();
    let db_bytes = std::fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
    println!(
        "SUMMARY [live {}] saves={} wall={:.3}s (schema={:.1}ms, ext={:.1}ms, db={:.1}ms, drop={:.1}ms) | avg={:.1}ms/save | raw={:.1}MB | db={:.2}MiB",
        if mode == SchemaMode::Compat { "compat" } else { "v2" },
        saves.len(),
        wall_s,
        t_schema.as_secs_f64() * 1000.0,
        sum_ext_ms,
        sum_db_ms,
        sum_drop_ms,
        (wall_s * 1000.0) / saves.len().max(1) as f64,
        total_raw_bytes as f64 / 1e6,
        db_bytes as f64 / (1024.0 * 1024.0),
    );
    Ok(())
}

/// Pipelined Bulk Campaign Import:
/// `workers` threads unzip & run `extract_save_direct` in parallel -> bounded reorder buffer
/// (max `workers + 2` in-flight saves to cap RSS!) -> 1 dedicated SQLite writer thread with
/// single bulk transaction + optional deferred secondary indexes!
fn run_bulk_pipelined(
    db_path: &Path,
    game_name: &str,
    saves: &[PathBuf],
    mode: SchemaMode,
    workers: usize,
    defer_indexes: bool,
    journal_off: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if db_path.exists() {
        let _ = std::fs::remove_file(db_path);
        let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
    }
    let t0 = Instant::now();
    let conn = Connection::open(db_path)?;
    configure_sqlite(&conn, true, journal_off)?;
    init_schema(&conn, mode, !defer_indexes)?;

    let workers = workers.max(1);
    let next_idx = Arc::new(Mutex::new(0usize));
    // Bounded channel caps in-flight uncompressed saves in RAM (RSS-conscious).
    let (tx, rx) = mpsc::sync_channel::<(usize, Result<OwnedSave, String>)>(workers.min(3));
    // Offload OwnedSave deallocation off the single-threaded SQLite writer!
    let (drop_tx, drop_rx) = mpsc::sync_channel::<OwnedSave>(2);

    let mut total_raw_bytes = 0usize;
    let mut writer_db_ms = 0.0f64;
    let mut writer_err: Option<String> = None;

    std::thread::scope(|scope| {
        scope.spawn(move || {
            while let Ok(old) = drop_rx.recv() {
                drop(old);
            }
        });
        for _ in 0..workers {
            let next_idx = next_idx.clone();
            let tx = tx.clone();
            scope.spawn(move || loop {
                let idx = {
                    let mut g = next_idx.lock().unwrap();
                    let cur = *g;
                    if cur >= saves.len() {
                        break;
                    }
                    *g += 1;
                    cur
                };
                let res = std::fs::read(&saves[idx])
                    .map_err(|e| format!("read {:?}: {}", saves[idx], e))
                    .and_then(|bytes| extract_save_direct(&bytes, true));
                if tx.send((idx, res)).is_err() {
                    break;
                }
            });
        }
        drop(tx);

        // Dedicated chronological SQLite writer on main thread
        let mut state = CampaignState::new(game_name.to_string());
        let mut pending: BTreeMap<usize, OwnedSave> = BTreeMap::new();
        let mut expected = 0usize;

        if let Err(e) = conn.execute_batch("BEGIN IMMEDIATE;") {
            writer_err = Some(e.to_string());
            return;
        }

        while let Ok((idx, res)) = rx.recv() {
            match res {
                Ok(owned) => {
                    pending.insert(idx, owned);
                }
                Err(e) => {
                    writer_err = Some(e);
                    break;
                }
            }
            while let Some(owned) = pending.remove(&expected) {
                total_raw_bytes += owned.raw_len();
                let tw0 = Instant::now();
                let r = match mode {
                    SchemaMode::Compat => {
                        let mut sink = CompatSqliteSink::new(&conn);
                        run_all_processors(&mut state, owned.data(), &mut sink)
                    }
                    SchemaMode::V2 => {
                        let mut sink = V2SqliteSink::new(&conn);
                        run_all_processors(&mut state, owned.data(), &mut sink)
                    }
                };
                writer_db_ms += tw0.elapsed().as_secs_f64() * 1000.0;
                let _ = drop_tx.send(owned);
                if let Err(e) = r {
                    writer_err = Some(format!("db save {}: {}", expected, e));
                    break;
                }
                expected += 1;
            }
            if writer_err.is_some() {
                break;
            }
        }
        drop(drop_tx);
        if writer_err.is_none() {
            if let Err(e) = conn.execute_batch("COMMIT;") {
                writer_err = Some(e.to_string());
            }
        }
    });

    if let Some(e) = writer_err {
        return Err(e.into());
    }

    let t_idx0 = Instant::now();
    if defer_indexes {
        create_deferred_indexes(&conn, mode)?;
    }
    // Restore safe durability & WAL so final .db file is self-contained & ready for readers
    if journal_off {
        conn.execute_batch(
            "PRAGMA locking_mode = NORMAL;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;",
        )?;
    } else {
        conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA wal_checkpoint(TRUNCATE);")?;
    }
    let idx_ms = t_idx0.elapsed().as_secs_f64() * 1000.0;
    let wall_s = t0.elapsed().as_secs_f64();
    let db_bytes = std::fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);

    println!(
        "SUMMARY [bulk {} {}w defer={} joff={}] saves={} wall={:.3}s (writer_cpu={:.1}ms, idx+ckpt={:.1}ms) | avg={:.1}ms/save ({:.1} saves/s, {:.2} GB/s) | raw={:.1}MB | db={:.2}MiB",
        if mode == SchemaMode::Compat { "compat" } else { "v2" },
        workers,
        defer_indexes,
        journal_off,
        saves.len(),
        wall_s,
        writer_db_ms,
        idx_ms,
        (wall_s * 1000.0) / saves.len().max(1) as f64,
        saves.len() as f64 / wall_s,
        (total_raw_bytes as f64 / 1e9) / wall_s,
        total_raw_bytes as f64 / 1e6,
        db_bytes as f64 / (1024.0 * 1024.0),
    );
    Ok(())
}

/// Pure in-memory benchmark (`NullSink`) isolating Rust 45-processor logic from SQLite I/O.
fn run_null_bench(game_name: &str, saves: &[PathBuf]) -> Result<(), Box<dyn std::error::Error>> {
    let mut state = CampaignState::new(game_name.to_string());
    let mut sink = NullSink::new();
    let mut sum_ext = 0.0;
    let mut sum_proc = 0.0;
    let mut raw_bytes = 0usize;

    for p in saves {
        let t0 = Instant::now();
        let bytes = std::fs::read(p)?;
        let owned = extract_save_direct(&bytes, true)?;
        let t1 = Instant::now();
        raw_bytes += owned.raw_len();
        run_all_processors(&mut state, owned.data(), &mut sink)?;
        let t2 = Instant::now();
        sum_ext += (t1 - t0).as_secs_f64() * 1000.0;
        sum_proc += (t2 - t1).as_secs_f64() * 1000.0;
    }
    println!(
        "SUMMARY [null-sink 1t] saves={} raw={:.1}MB | ext={:.1}ms ({:.1}ms/save) | rust_45_procs={:.1}ms ({:.2}ms/save) | rows_emitted={}",
        saves.len(),
        raw_bytes as f64 / 1e6,
        sum_ext,
        sum_ext / saves.len().max(1) as f64,
        sum_proc,
        sum_proc / saves.len().max(1) as f64,
        sink.rows_emitted
    );
    Ok(())
}

/// Benchmarks representative dashboard analytical read queries on Compat v1 vs Evolved v2 DBs.
fn run_query_bench(compat_db: &Path, v2_db: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let c1 = Connection::open(compat_db)?;
    let c2 = Connection::open(v2_db)?;
    let iters = 50;

    let bench = |name: &str, conn: &Connection, sql: &str| -> rusqlite::Result<(f64, i64)> {
        let mut stmt = conn.prepare(sql)?;
        // warmup
        let mut count = 0i64;
        let mut rows = stmt.query([])?;
        while rows.next()?.is_some() {
            count += 1;
        }
        drop(rows);
        let t0 = Instant::now();
        for _ in 0..iters {
            let mut rows = stmt.query([])?;
            while rows.next()?.is_some() {}
        }
        let avg_ms = (t0.elapsed().as_secs_f64() * 1000.0) / iters as f64;
        let _ = name;
        Ok((avg_ms, count))
    };

    let queries: [(&str, &str, &str); 5] = [
        (
            "Q1: Country timeseries (all dates, real countries)",
            "SELECT c.country_id, cd.date, cd.military_power, cd.economy_power, cd.tech_power, cd.net_energy, cd.net_alloys FROM country_data cd JOIN country c ON cd.country_id = c.country_id WHERE c.country_type = 'default' ORDER BY c.country_id, cd.date",
            "SELECT c.country_id, cd.date, cd.military_power, cd.economy_power, cd.tech_power, cd.net_energy, cd.net_alloys FROM country_data cd JOIN country c ON cd.country_id = c.country_id WHERE c.country_type = 'default' ORDER BY c.country_id, cd.date",
        ),
        (
            "Q2: Player full budget breakdown across timeline",
            "SELECT cd.date, sd.text, bi.net_energy, bi.net_alloys FROM budget_item bi JOIN country_data cd ON bi.country_data_id = cd.country_data_id JOIN shared_description sd ON bi.budget_item_description_id = sd.description_id WHERE cd.country_id = 1 ORDER BY cd.date",
            "SELECT be.date, sp.text, be.res_id, be.val FROM budget_entry be JOIN str_pool sp ON be.cat_id = sp.id WHERE be.country_id = 1 AND be.res_id IN (0, 3) ORDER BY be.date",
        ),
        (
            "Q3: Player historical timeline ledger (sorted by date)",
            "SELECT he.start_date_days, he.event_type, sd.text FROM historical_event he LEFT JOIN shared_description sd ON he.description_id = sd.description_id WHERE he.country_id = 1 ORDER BY he.start_date_days",
            "SELECT he.start_date, he.event_type_id, sp.text FROM historical_event he LEFT JOIN str_pool sp ON he.desc_id = sp.id WHERE he.country_id = 1 ORDER BY he.start_date",
        ),
        (
            "Q4: Pop breakdown by job for player across campaign",
            "SELECT cd.date, sd.text, pj.pop_count, pj.happiness FROM popstats_job pj JOIN country_data cd ON pj.country_data_id = cd.country_data_id JOIN shared_description sd ON pj.job_description_id = sd.description_id WHERE cd.country_id = 1 ORDER BY cd.date",
            "SELECT pa.date, sp.text, pa.pop_count, pa.happiness FROM popstats_agg pa JOIN str_pool sp ON pa.key_id = sp.id WHERE pa.country_id = 1 AND pa.dim = 2 ORDER BY pa.date",
        ),
        (
            "Q5: Galaxy map snapshot (systems + owner at max date)",
            "SELECT s.system_id, s.coordinate_x, s.coordinate_y, so.owner_country_id FROM system s LEFT JOIN system_ownership so ON so.system_id = s.system_id AND so.start_date_days <= 43200 AND so.end_date_days >= 43200",
            "SELECT s.system_id, s.x, s.y, so.owner_country_id FROM system s LEFT JOIN system_ownership so ON so.system_id = s.system_id AND so.start_date <= 43200 AND so.end_date >= 43200",
        ),
    ];

    println!("Dashboard Analytical Read Query Benchmark ({} iters each):", iters);
    for (name, q1, q2) in &queries {
        let (t1, r1) = bench(name, &c1, q1)?;
        let (t2, r2) = bench(name, &c2, q2)?;
        println!(
            "  {:52} | compat={:6.3}ms ({:5} rows) | v2={:6.3}ms ({:5} rows) | speedup={:.2}x",
            name,
            t1,
            r1,
            t2,
            r2,
            t1 / t2.max(0.0001)
        );
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("Usage:");
        eprintln!("  native_importer live-compat <db_path> <game_name> <workers> <save1.sav>...");
        eprintln!("  native_importer live-v2     <db_path> <game_name> <workers> <save1.sav>...");
        eprintln!("  native_importer bulk-compat <db_path> <game_name> <workers> <defer_idx:0|1> <save1.sav>...");
        eprintln!("  native_importer bulk-v2     <db_path> <game_name> <workers> <defer_idx:0|1> <save1.sav>...");
        eprintln!("  native_importer null        <game_name> <save1.sav>...");
        eprintln!("  native_importer queries     <compat_db> <v2_db>");
        std::process::exit(1);
    }

    match args[1].as_str() {
        "live-compat" => {
            let db = PathBuf::from(&args[2]);
            let game = &args[3];
            let workers: usize = args[4].parse()?;
            let saves: Vec<PathBuf> = args[5..].iter().map(PathBuf::from).collect();
            run_live_mode(&db, game, &saves, SchemaMode::Compat, workers)?;
        }
        "live-v2" => {
            let db = PathBuf::from(&args[2]);
            let game = &args[3];
            let workers: usize = args[4].parse()?;
            let saves: Vec<PathBuf> = args[5..].iter().map(PathBuf::from).collect();
            run_live_mode(&db, game, &saves, SchemaMode::V2, workers)?;
        }
        "bulk-compat" => {
            let db = PathBuf::from(&args[2]);
            let game = &args[3];
            let workers: usize = args[4].parse()?;
            let mode_flag: u8 = args[5].parse().unwrap_or(1);
            let defer = mode_flag >= 1;
            let joff = mode_flag >= 2;
            let saves: Vec<PathBuf> = args[6..].iter().map(PathBuf::from).collect();
            run_bulk_pipelined(&db, game, &saves, SchemaMode::Compat, workers, defer, joff)?;
        }
        "bulk-v2" => {
            let db = PathBuf::from(&args[2]);
            let game = &args[3];
            let workers: usize = args[4].parse()?;
            let mode_flag: u8 = args[5].parse().unwrap_or(1);
            let defer = mode_flag >= 1;
            let joff = mode_flag >= 2;
            let saves: Vec<PathBuf> = args[6..].iter().map(PathBuf::from).collect();
            run_bulk_pipelined(&db, game, &saves, SchemaMode::V2, workers, defer, joff)?;
        }
        "null" => {
            let game = &args[2];
            let saves: Vec<PathBuf> = args[3..].iter().map(PathBuf::from).collect();
            run_null_bench(game, &saves)?;
        }
        "queries" => {
            run_query_bench(Path::new(&args[2]), Path::new(&args[3]))?;
        }
        other => return Err(format!("Unknown command: {}", other).into()),
    }
    Ok(())
}
