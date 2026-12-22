# `rust_parser`

PyO3 extension that imports Stellaris `.sav` files into the game databases and computes the territories of the galaxy map.

| Module | Role |
|---|---|
| `zip_io.rs` | Reads a zip entry (`zlib-rs` inflate, CRC32 check) into a `PaddedBytes` buffer. Falls back to the `zip` crate for ZIP64 and non-standard archives. |
| `simd_scan.rs`, `scalar.rs` | Scanning for whitespace, tokens, quoted strings and closing braces (AVX2, SSE2 or scalar); number parsing. |
| `importer/extract_full.rs` | Reads `meta` and `gamestate` into typed records that borrow from the buffer, while the save is still being inflated where possible. |
| `importer/clausewitz_json.rs` | Values stored as JSON (names), dates, digests and tables of game keys. |
| `importer/proc_core.rs`, `importer/proc_events.rs` | The processors: compare a save with the `CampaignState` (`state.rs`) and emit changed rows and events. |
| `importer/sink.rs`, `importer/schema.sql` | SQL statements and table definitions. |
| `importer/hydrate.rs` | Rebuilds the `CampaignState` from an existing database. |
| `voronoi.rs` | System territories and borders of the galaxy map. |

Python API: `CampaignImporter` (imports saves of one game and keeps the state between them, see [docs/import-worker.md](../../../docs/import-worker.md)) and `compute_galaxy_voronoi`. All release the GIL while they work.

## Things to know

- `PaddedBytes` has 64 zero bytes after the data, so that the SIMD scanners can read whole blocks without checking for the end.
- `str::from_utf8_unchecked` in `extract_full.rs` relies on the UTF-8 check of the buffer before it is read.
- `schema.sql` is generated from `datamodel.py`: run `uv run python -m stellarisdashboard.schema` after changing the models, then rebuild the extension. See `stellarisdashboard/schema.py`.

## Testing

```bash
cargo test                                 # in this folder
uv run pytest test/native_importer_test.py # in the repository root, after `uv sync` rebuilt the extension
```
