# Native Rust Save-to-SQLite Importer (`native_importer`)

Full end-to-end native Rust backend prototype for Stellaris Dashboard: reads `.sav` zip archives, extracts all fields required by the 45 timeline processors directly into typed Rust structs, maintains persistent in-memory campaign state (zero `SELECT`s during import), and writes directly to SQLite via `rusqlite` prepared statements.

## Architecture

1. **Zero-copy streaming extraction (`src/extract_full.rs`):**
   - Reuses `rust_parser::{simd_scan, scalar, zip_io}` (AVX2 structural scanning + `zlib-rs` pure-Rust inflate + `crc32fast`).
   - Two execution modes:
     - `extract_save_direct`: single-thread one-shot inflate + direct extract into `SaveData<'a>` (used by parallel bulk workers — zero cross-thread merge overhead).
     - `extract_save_overlapped`: overlapped streaming inflate + concurrent CRC32 + AVX2 boundary scanner + parallel shard workers (for single-save live latency on large 65–115 MB late-game saves).
2. **Persistent in-memory campaign state (`src/state.rs`):**
   - Keeps entity IDs, open event spans, `shared_description` interner, and monotonic primary-key counters in `FxHashMap`s across saves, eliminating all SQLAlchemy ORM hydration, `StoredRows` scans, and per-processor `SAVEPOINT`s.
   - Raw-byte hash fast-paths (`name_raw_hash`, `deposits_sig`) skip JSON re-serialization and CRC32 hashing on ~97% of unchanged planets, systems, and leaders.
3. **All 45 timeline processors (`src/proc_core.rs`, `src/proc_events.rs`):**
   - Full feature parity across all 43 tables via a pluggable `&mut dyn DbSink` (`src/sink.rs`):
     - `NullSink`: isolates pure extract + processor CPU from SQLite I/O.
     - `CompatSqliteSink` (`src/writer_compat.rs`): 100% drop-in compatible with the existing 43-table schema and 70 secondary indexes (`src/schema.rs`).
     - `V2SqliteSink` (`src/writer_v2.rs`): Evolved SQLite schema (`STRICT`, `WITHOUT ROWID`, sparse `budget_entry`, bitpacked flags/ships, integer enum IDs, 8 composite indexes).
4. **Pipelined bulk ingestion (`src/main.rs`):**
   - `N` worker threads unzip & extract in parallel into a bounded reorder channel -> 1 chronological SQLite writer thread (single transaction, optional deferred index build + atomic `journal_mode=OFF` build restoring `WAL` at completion) -> background deallocator thread so freeing 50–110 MB buffers never stalls the writer.

## Usage

```bash
cd tools/perf/native_importer
cargo test
cargo build --release

# Pure CPU benchmark (no SQLite)
target/release/native_importer null my_game save1.sav save2.sav ...

# Live single-save mode (per-save WAL COMMIT; workers=0 uses direct 1t, workers=2..3 uses overlapped)
target/release/native_importer live-compat out.db my_game 2 save1.sav save2.sav ...
target/release/native_importer live-v2     out_v2.db my_game 2 save1.sav save2.sav ...

# Bulk pipelined campaign import (flag: 0=immediate idx, 1=deferred idx + WAL, 2=deferred idx + atomic journal=OFF)
target/release/native_importer bulk-compat out.db my_game 4 2 save1.sav ...
target/release/native_importer bulk-v2     out_v2.db my_game 4 2 save1.sav ...

# Analytical read query benchmark (Compat v1 vs Evolved v2)
target/release/native_importer queries out.db out_v2.db
```
