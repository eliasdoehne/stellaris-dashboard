# `rust_parser`

PyO3 native extension that reads Stellaris `.sav` archives and parses Clausewitz text (`gamestate` and `meta`) into Python `dict`/`list` trees.

## Architecture

Parsing runs in three stages, with the Python GIL released (`py.detach`) across stages 1 and 2:

```
.sav file ─► zip_io (inflate + CRC32) ─► tape (SIMD zero-copy tape) ─► py_bridge (Python dicts)
```

| Module | Role |
|---|---|
| `zip_io.rs` | Single-read ZIP parser + one-shot `zlib-rs` inflate into `PaddedBytes` + `crc32fast` check. Falls back to `zip::ZipArchive` for ZIP64 / non-standard archives. |
| `tape.rs` | Single-pass parser emitting a flat `Vec<TapeEntry>` (8 bytes/entry) referencing slices of the raw buffer. |
| `simd_scan.rs` | Character-class lookup tables and portable scalar scanners (used on non-AVX2 targets and rare non-ASCII UTF-8 tokens). |
| `scalar.rs` | Lazy `nom`-compatible scalar classifier (`i64` / `fast-float2` `f64` / date / string). |
| `py_bridge.rs` | 100% safe PyO3 converter from `Tape` to Python objects, with bounded string interning and pre-sized lists. |
| `importer/` | Sole save-to-SQLite native importer (`CampaignImporter`, `import_save_to_sqlite`, `import_campaign_to_sqlite`): zero-copy streaming extractor + persistent in-memory `CampaignState` with SQLite startup hydration (`hydrate.rs`) + `replace_existing` support + all 45 timeline processors writing the exact 43-table schema via bundled `rusqlite`. |
| `parser.rs`, `file_io.rs`, `convert.rs` | `#[cfg(test)]` only. The original `nom` parser is kept in `[dev-dependencies]` as the reference oracle for 0-diff parity tests. |

## Non-Obvious Design Details

1. **64-byte SIMD tail padding (`PaddedBytes`).**
   Every buffer allocates `len + 64` bytes with the trailing 64 bytes zeroed. This lets the AVX2 scanner load aligned 64-byte windows (`pos & !63`) up to `len` without per-load bounds checks or scalar tail loops.

2. **Flat 8-byte `TapeEntry(u64)` layout.**
   Each entry packs `offset: u32` (bits `0..32`, supports saves up to 4 GiB), `payload: u28` (bits `32..60`), and `Tag: u4` (bits `60..64`).
   - For scalars/keys/colors, `payload` is the byte length.
   - For `MapOpen` / `ListOpen`, `payload` is the exclusive `end_idx` in the tape, making subtree skipping O(1) with no separate `Close` token.
   - No string interning or number parsing happens during Pass 1.

3. **64-byte cache-line AVX2 bitmask window (`Avx2MaskWindow`).**
   Rather than scanning byte-by-byte or calling SIMD per token, `reload()` classifies 64 aligned bytes at once into three `u64` bitmasks (`m_non_ws`, `m_stop`, `m_qt_bs`):
   - A single `vpshufb` nibble LUT encodes **both** unquoted delimiters (any non-zero bit) and ASCII whitespace (bits `0x60`) with zero false positives across all 128 ASCII bytes.
   - Each token scan or whitespace skip is then a single right-shift + `trailing_zeros()` (`tzcnt`).
   - `reload()` is `#[inline(never)]` intentionally: keeping AVX2 setup out of line shrinks the hot map/list loops into the CPU uop cache and avoids YMM register pressure across tokens.
   - Non-ASCII bytes (`>= 0x80`, typically <30 bytes in a 100 MB save) are caught via `_mm256_movemask_epi8` and UTF-8-validated locally on that window, avoiding a second full-file DRAM pass.

4. **Explicit hybrid stack (`FastStack`).**
   Uses an inline `[Frame; 512]` stack array (zero heap allocation for normal saves and deep-nesting tests), spilling to a `Vec` only beyond depth 512.

5. **Exact `nom` semantic parity quirks.**
   The original `nom` parser defined a few subtle behaviors that existing Python processors and tests rely on; keep these intact when editing:
   - `{}` (empty braces) parses as an empty **list** (`[]`), whereas `{ k= }` (valueless key only) parses as an empty **dict** (`{}`).
   - Valueless keys (`event_id= scope={...}` or trailing `value=`) are omitted.
   - Quoted strings are returned **raw** (escapes `\"` and `\\` are not unescaped).
   - `nom::double` accepts **unsigned** 3-letter `inf`/`nan` (case-insensitive) as floats, **not** signed `-inf`/`+nan` or `infinity`, and rejects any number immediately followed by valid unquoted characters (`influence`, `nano_shipyard`).
   - Repeated keys in a map become a list; if an existing list value receives a second list value for the same key for the first time, both are wrapped into a nested list (`[[...], [...]]`).
   - Map keys that parse as ASCII `i64` become Python `int` dict keys in `py_bridge.rs` (intentional minor difference from `nom`: distinct raw spellings of the same integer such as `1` and `01` share the Python `int` key and deterministically merge into a list rather than overwriting depending on `HashMap` iteration order).

6. **Isolated `unsafe` invariants.**
   All `unsafe` code is confined to `tape.rs`:
   - AVX2 intrinsics are gated on `is_x86_feature_detected!("avx2")` and read strictly within `PaddedBytes` (`len + 64`).
   - Register-pinned `Vec<TapeEntry>` cursor writes check capacity before every write and sync `set_len` before returning (including on error).
   - `str::from_utf8_unchecked` is only called after UTF-8 validation (local non-ASCII window validation on AVX2, `simdutf8` on scalar fallback).

## Testing

```bash
cd stellarisdashboard/parsing/rust_parser
cargo test                  # Rust unit + nom parity + 64B boundary + zip_io tests
cargo check --release       # Verify 0 warnings in release build
```

From the repository root:

```bash
uv sync                     # Rebuilds the Python extension via maturin
uv run pytest test/parser_test.py
```
