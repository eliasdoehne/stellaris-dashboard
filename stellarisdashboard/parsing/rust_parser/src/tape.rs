//! Zero-copy structural tape parser for Clausewitz save files.
//!
//! Architecture (v3 — Compact Op-Cache 64B AVX2 Bitmask Scanner + Tight Map/List Loops):
//! - Separates 64-byte AVX2 cache-line mask computation into a single cold reload function so the
//!   hot parsing loops stay tiny (~2 KB, 100% resident in the CPU uop cache) with zero live YMM
//!   register pressure.
//! - Runs dedicated tight inner loops for Map entries and List entries (touching the container
//!   stack ONLY on `{` and `}`, never per scalar token!).
//! - Uses a stack-allocated fixed `[Frame; 512]` array (spilling to heap only for extreme depth).
//! - Validates UTF-8 ONLY on the rare tokens containing non-ASCII bytes (~20 bytes in 110 MB),
//!   avoiding a second full-file DRAM pass!
//! - Writes compact 8-byte (`u64`) `TapeEntry` records through a register-pinned output pointer.
//! - 100% semantic parity with `parser.rs` (`nom`).

use crate::scalar::{self, Scalar};
use crate::simd_scan::{self, ASCII_UNQUOTED_OK, is_ascii_ws};
use crate::zip_io::PaddedBytes;

/// 4-bit entry tag stored in bits 60..64 of `TapeEntry`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    MapOpen = 0,
    ListOpen = 1,
    KeyUnquoted = 2,
    KeyQuoted = 3,
    ValUnquoted = 4,
    ValQuoted = 5,
    ValColor = 6,
}

impl Tag {
    #[inline(always)]
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Tag::MapOpen,
            1 => Tag::ListOpen,
            2 => Tag::KeyUnquoted,
            3 => Tag::KeyQuoted,
            4 => Tag::ValUnquoted,
            5 => Tag::ValQuoted,
            6 => Tag::ValColor,
            _ => unreachable!("invalid tape tag"),
        }
    }
}

/// Packed 8-byte tape entry:
/// - bits `0..32`:  byte offset in `raw` (supports saves up to 4 GiB)
/// - bits `32..60`: payload (28 bits, up to 268M): `end_idx` (exclusive) for `MapOpen`/`ListOpen`,
///                  or `byte_len` for keys, scalars, and colors.
/// - bits `60..64`: `Tag`
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct TapeEntry(u64);

const PAYLOAD_MASK: u64 = (1u64 << 28) - 1;

impl TapeEntry {
    #[inline(always)]
    pub fn new(tag: Tag, offset: u32, payload: u32) -> Self {
        debug_assert!((payload as u64) <= PAYLOAD_MASK);
        Self((offset as u64) | (((payload as u64) & PAYLOAD_MASK) << 32) | ((tag as u64) << 60))
    }

    #[inline(always)]
    pub fn tag(self) -> Tag {
        Tag::from_u8((self.0 >> 60) as u8)
    }

    #[inline(always)]
    pub fn offset(self) -> usize {
        (self.0 & 0xFFFF_FFFF) as usize
    }

    #[inline(always)]
    pub fn payload(self) -> usize {
        ((self.0 >> 32) & PAYLOAD_MASK) as usize
    }

    #[inline(always)]
    pub fn end_idx(self) -> usize {
        self.payload()
    }

    #[inline(always)]
    pub fn len(self) -> usize {
        self.payload()
    }

    #[inline(always)]
    pub fn set_end_idx(&mut self, end_idx: u32) {
        debug_assert!((end_idx as u64) <= PAYLOAD_MASK);
        self.0 = (self.0 & !(PAYLOAD_MASK << 32)) | (((end_idx as u64) & PAYLOAD_MASK) << 32);
    }

    #[inline(always)]
    pub fn is_container(self) -> bool {
        let t = (self.0 >> 60) as u8;
        t <= 1
    }
}

/// Complete parsed zero-copy tape owning the validated UTF-8 bytes.
pub struct Tape {
    pub raw: PaddedBytes,
    pub entries: Vec<TapeEntry>,
}

/// Borrowed view of a tape slice (used both by `Tape` and by multi-slab `ParallelTape`).
#[derive(Clone, Copy)]
pub struct TapeView<'a> {
    pub raw: &'a [u8],
    pub entries: &'a [TapeEntry],
}

impl Tape {
    #[inline]
    pub fn view(&self) -> TapeView<'_> {
        TapeView {
            raw: self.raw.as_bytes(),
            entries: &self.entries,
        }
    }
}

impl<'a> TapeView<'a> {
    #[inline(always)]
    pub fn entry(&self, idx: usize) -> TapeEntry {
        self.entries[idx]
    }

    #[inline(always)]
    pub fn bytes_of(&self, e: TapeEntry) -> &'a [u8] {
        let off = e.offset();
        &self.raw[off..off + e.len()]
    }

    #[inline(always)]
    pub fn str_of(&self, e: TapeEntry) -> &'a str {
        // SAFETY: Validated as UTF-8 during parsing.
        unsafe { std::str::from_utf8_unchecked(self.bytes_of(e)) }
    }

    /// Next sibling index after the value at `idx` (O(1) for both scalars and containers).
    #[inline(always)]
    pub fn next_after(&self, idx: usize) -> usize {
        let e = self.entries[idx];
        if e.is_container() {
            e.end_idx()
        } else {
            idx + 1
        }
    }

    #[inline]
    pub fn scalar_at(&self, idx: usize) -> Option<Scalar<'a>> {
        let e = self.entries[idx];
        match e.tag() {
            Tag::ValQuoted => Some(Scalar::Str(self.str_of(e))),
            Tag::ValUnquoted => Some(scalar::classify_unquoted(self.str_of(e))),
            _ => None,
        }
    }

    #[inline]
    pub fn color_at(&self, idx: usize) -> Option<(&'a str, f64, f64, f64)> {
        let e = self.entries[idx];
        if e.tag() != Tag::ValColor {
            return None;
        }
        parse_color_slice(self.bytes_of(e))
    }
}

fn parse_color_slice(slice: &[u8]) -> Option<(&str, f64, f64, f64)> {
    if slice.len() < 7 {
        return None;
    }
    let space = if slice.starts_with(b"rgb") {
        "rgb"
    } else if slice.starts_with(b"hsv") {
        "hsv"
    } else {
        return None;
    };
    let mut pos = 3;
    while pos < slice.len() && is_ascii_ws(slice[pos]) {
        pos += 1;
    }
    if pos >= slice.len() || slice[pos] != b'{' {
        return None;
    }
    pos += 1;
    let mut vals = [0.0f64; 3];
    for slot in &mut vals {
        while pos < slice.len() && is_ascii_ws(slice[pos]) {
            pos += 1;
        }
        let start = pos;
        while pos < slice.len() && ASCII_UNQUOTED_OK[slice[pos] as usize] {
            pos += 1;
        }
        if pos == start {
            return None;
        }
        *slot = scalar::parse_f64_ascii(&slice[start..pos])?;
    }
    while pos < slice.len() && is_ascii_ws(slice[pos]) {
        pos += 1;
    }
    if pos < slice.len() && slice[pos] == b'}' {
        Some((space, vals[0], vals[1], vals[2]))
    } else {
        None
    }
}

#[cold]
#[inline(never)]
fn try_match_color(padded: &[u8], brace_pos: usize, len: usize) -> Option<usize> {
    let mut pos = brace_pos + 1;
    for _ in 0..3 {
        while pos < len && is_ascii_ws(padded[pos]) {
            pos += 1;
        }
        let start = pos;
        while pos < len && ASCII_UNQUOTED_OK[padded[pos] as usize] {
            pos += 1;
        }
        if pos == start {
            return None;
        }
        scalar::parse_f64_ascii(&padded[start..pos])?;
    }
    while pos < len && is_ascii_ws(padded[pos]) {
        pos += 1;
    }
    if pos < len && padded[pos] == b'}' {
        Some(pos + 1)
    } else {
        None
    }
}

#[derive(Clone, Copy, Default)]
struct Frame {
    open_idx: u32,
    is_map: bool,
}

/// Fast hybrid stack: inline `[Frame; 512]` covers 100% of real saves & `test_deep_recursion_depth`
/// (depth 250) with zero heap allocations, spilling to `Vec` only if nesting exceeds 512.
struct FastStack {
    inline: [Frame; 512],
    len: usize,
    overflow: Vec<Frame>,
}

impl FastStack {
    #[inline(always)]
    fn new() -> Self {
        Self {
            inline: [Frame::default(); 512],
            len: 0,
            overflow: Vec::new(),
        }
    }

    #[inline(always)]
    fn len(&self) -> usize {
        self.len
    }

    #[inline(always)]
    fn push(&mut self, f: Frame) {
        if self.len < 512 {
            self.inline[self.len] = f;
        } else {
            self.push_overflow(f);
        }
        self.len += 1;
    }

    #[cold]
    #[inline(never)]
    fn push_overflow(&mut self, f: Frame) {
        self.overflow.push(f);
    }

    #[inline(always)]
    fn pop(&mut self) -> Frame {
        self.len -= 1;
        if self.len < 512 {
            self.inline[self.len]
        } else {
            self.overflow.pop().unwrap()
        }
    }

    #[inline(always)]
    fn top_is_map(&self) -> bool {
        let idx = self.len - 1;
        if idx < 512 {
            self.inline[idx].is_map
        } else {
            self.overflow[idx - 512].is_map
        }
    }
}

/// Parse a `PaddedBytes` gamestate/meta buffer into a zero-copy `Tape`.
pub fn parse_tape(raw: PaddedBytes) -> Result<Tape, String> {
    let len = raw.len();
    let mut entries = Vec::<TapeEntry>::with_capacity(len / 10 + 64);
    parse_range_into(raw.as_padded(), 0, len, &mut entries)?;
    Ok(Tape { raw, entries })
}

/// Parse a UTF-8 `&str` into a `Tape`.
pub fn parse_tape_str(input: &str) -> Result<Tape, String> {
    let raw = PaddedBytes::from_slice(input.as_bytes());
    let len = raw.len();
    let mut entries = Vec::<TapeEntry>::with_capacity(len / 10 + 64);
    parse_range_into(raw.as_padded(), 0, len, &mut entries)?;
    Ok(Tape { raw, entries })
}

/// Parse a top-level map slice `[start..end)` of a padded byte buffer into `entries`,
/// verifying UTF-8 on any non-ASCII chunks encountered.
pub fn parse_range_into(
    padded: &[u8],
    start: usize,
    end: usize,
    entries: &mut Vec<TapeEntry>,
) -> Result<(), String> {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 detected at runtime; caller guarantees `padded.len() >= end + 64`.
            return unsafe { parse_range_avx2_v3(padded, start, end, entries) };
        }
    }
    simdutf8::basic::from_utf8(&padded[start..end])
        .map_err(|e| format!("Invalid UTF-8 in input: {e}"))?;
    parse_range_scalar(padded, start, end, entries)
}

// ---------------------------------------------------------------------------
// v3: Compact Op-Cache 64B AVX2 MaskScanner + Tight Map / List Inner Loops
// ---------------------------------------------------------------------------

#[cfg(target_arch = "x86_64")]
struct Avx2MaskWindow {
    ptr: *const u8,
    end: usize,
    win_base: usize,
    m_non_ws: u64,
    m_stop: u64,
    m_qt_bs: u64,
    saw_bad_utf8: bool,
}

#[cfg(target_arch = "x86_64")]
impl Avx2MaskWindow {
    #[inline(always)]
    fn new(padded: &[u8], end: usize) -> Self {
        Self {
            ptr: padded.as_ptr(),
            end,
            win_base: usize::MAX,
            m_non_ws: 0,
            m_stop: 0,
            m_qt_bs: 0,
            saw_bad_utf8: false,
        }
    }

    /// Out-of-line cold reload called once per 64 bytes (~once per 8 tokens), keeping the hot
    /// parser loops compact and free of YMM register pressure!
    #[inline(never)]
    #[target_feature(enable = "avx2")]
    unsafe fn reload(&mut self, pos: usize) {
        use core::arch::x86_64::*;

        let wb = pos & !63usize;
        self.win_base = wb;

        let lo_lut = _mm256_setr_epi8(
            0x40, 0x00, 0x02, 0x02, 0x02, 0x00, 0x00, 0x00, 0x00, 0x20, 0x20, 0x19, 0x15, 0x3C,
            0x04, 0x00, 0x40, 0x00, 0x02, 0x02, 0x02, 0x00, 0x00, 0x00, 0x00, 0x20, 0x20, 0x19,
            0x15, 0x3C, 0x04, 0x00,
        );
        let hi_lut = _mm256_setr_epi8(
            0x21, 0x00, 0x42, 0x04, 0x00, 0x08, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x21, 0x00, 0x42, 0x04, 0x00, 0x08, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00,
        );
        let nibble_mask = _mm256_set1_epi8(0x0F);
        let ws_bits = _mm256_set1_epi8(0x60);
        let zero = _mm256_setzero_si256();
        let v_quote = _mm256_set1_epi8(b'"' as i8);
        let v_bs = _mm256_set1_epi8(b'\\' as i8);

        let c0 = _mm256_loadu_si256(self.ptr.add(wb) as *const __m256i);
        let c1 = _mm256_loadu_si256(self.ptr.add(wb + 32) as *const __m256i);

        let na0 = _mm256_movemask_epi8(c0) as u32 as u64;
        let na1 = _mm256_movemask_epi8(c1) as u32 as u64;
        let na = na0 | (na1 << 32);

        // If any byte in this 64-byte window is non-ASCII (happens ~5 times per 110 MB!),
        // validate UTF-8 locally right here (including up to 3 bytes before/after for boundary
        // multi-byte sequences) so we NEVER need a second full-file DRAM pass!
        if na != 0 {
            self.validate_non_ascii_window(wb);
        }

        let lo0 = _mm256_and_si256(c0, nibble_mask);
        let hi0 = _mm256_and_si256(_mm256_srli_epi16(c0, 4), nibble_mask);
        let hit0 = _mm256_and_si256(
            _mm256_shuffle_epi8(lo_lut, lo0),
            _mm256_shuffle_epi8(hi_lut, hi0),
        );
        let lo1 = _mm256_and_si256(c1, nibble_mask);
        let hi1 = _mm256_and_si256(_mm256_srli_epi16(c1, 4), nibble_mask);
        let hit1 = _mm256_and_si256(
            _mm256_shuffle_epi8(lo_lut, lo1),
            _mm256_shuffle_epi8(hi_lut, hi1),
        );

        let d0 = !(_mm256_movemask_epi8(_mm256_cmpeq_epi8(hit0, zero)) as u32) as u64;
        let d1 = !(_mm256_movemask_epi8(_mm256_cmpeq_epi8(hit1, zero)) as u32) as u64;
        self.m_stop = d0 | (d1 << 32) | na;

        let nws0 = _mm256_movemask_epi8(_mm256_cmpeq_epi8(
            _mm256_and_si256(hit0, ws_bits),
            zero,
        )) as u32 as u64;
        let nws1 = _mm256_movemask_epi8(_mm256_cmpeq_epi8(
            _mm256_and_si256(hit1, ws_bits),
            zero,
        )) as u32 as u64;
        self.m_non_ws = nws0 | (nws1 << 32);

        let qb0 = _mm256_movemask_epi8(_mm256_or_si256(
            _mm256_cmpeq_epi8(c0, v_quote),
            _mm256_cmpeq_epi8(c0, v_bs),
        )) as u32 as u64;
        let qb1 = _mm256_movemask_epi8(_mm256_or_si256(
            _mm256_cmpeq_epi8(c1, v_quote),
            _mm256_cmpeq_epi8(c1, v_bs),
        )) as u32 as u64;
        self.m_qt_bs = qb0 | (qb1 << 32);
    }

    #[cold]
    #[inline(never)]
    unsafe fn validate_non_ascii_window(&mut self, wb: usize) {
        // Expand backwards past up to 3 UTF-8 continuation bytes (10xxxxxx)
        let s_min = wb.saturating_sub(3);
        let mut s = wb;
        while s > s_min && (*self.ptr.add(s) & 0xC0) == 0x80 {
            s -= 1;
        }
        // Expand forwards past up to 3 UTF-8 continuation bytes at the end of the 64B window
        let mut e = (wb + 64).min(self.end);
        let e_max = (e + 3).min(self.end);
        while e < e_max && (*self.ptr.add(e) & 0xC0) == 0x80 {
            e += 1;
        }
        let slice = std::slice::from_raw_parts(self.ptr.add(s), e - s);
        if std::str::from_utf8(slice).is_err() {
            self.saw_bad_utf8 = true;
        }
    }

    #[inline(always)]
    unsafe fn ensure(&mut self, pos: usize) {
        if (pos & !63usize) != self.win_base {
            self.reload(pos);
        }
    }

    #[inline(always)]
    unsafe fn skip_ws(&mut self, mut pos: usize) -> usize {
        // Ultra-fast check: 0 whitespace bytes (common right after `=` or before `=`)
        if pos >= self.end || !is_ascii_ws(*self.ptr.add(pos)) {
            return pos;
        }
        loop {
            self.ensure(pos);
            let rem = self.m_non_ws >> (pos - self.win_base);
            if rem != 0 {
                pos += rem.trailing_zeros() as usize;
                return pos.min(self.end);
            }
            let next = self.win_base + 64;
            if next >= self.end {
                return self.end;
            }
            pos = next;
        }
    }

    #[inline(always)]
    unsafe fn scan_unquoted(&mut self, padded: &[u8], mut pos: usize) -> usize {
        loop {
            if pos >= self.end {
                return self.end;
            }
            self.ensure(pos);
            let rem = self.m_stop >> (pos - self.win_base);
            if rem != 0 {
                let hit = pos + rem.trailing_zeros() as usize;
                if hit >= self.end {
                    return self.end;
                }
                if *self.ptr.add(hit) >= 0x80 {
                    let e = simd_scan::scan_unquoted_scalar(padded, hit, self.end);
                    // Scalar fallback may span multiple 64B windows without calling reload(),
                    // so validate the scanned span explicitly to uphold str_of's UTF-8 invariant.
                    if std::str::from_utf8(&padded[hit..e]).is_err() {
                        self.saw_bad_utf8 = true;
                    }
                    return e;
                }
                return hit;
            }
            let next = self.win_base + 64;
            if next >= self.end {
                return self.end;
            }
            pos = next;
        }
    }

    #[inline(always)]
    unsafe fn scan_quoted(&mut self, mut pos: usize) -> Option<usize> {
        loop {
            if pos >= self.end {
                return None;
            }
            self.ensure(pos);
            let rem = self.m_qt_bs >> (pos - self.win_base);
            if rem != 0 {
                let hit = pos + rem.trailing_zeros() as usize;
                if hit >= self.end {
                    return None;
                }
                if *self.ptr.add(hit) == b'"' {
                    return Some(hit);
                }
                pos = hit + 2;
                continue;
            }
            let next = self.win_base + 64;
            if next >= self.end {
                return None;
            }
            pos = next;
        }
    }
}

#[cold]
#[inline(never)]
unsafe fn grow_entries(
    entries: &mut Vec<TapeEntry>,
    out_len: usize,
    out_cap: &mut usize,
    out_ptr: &mut *mut TapeEntry,
) {
    entries.set_len(out_len);
    entries.reserve((out_len >> 1).max(4096));
    *out_cap = entries.capacity();
    *out_ptr = entries.as_mut_ptr();
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn parse_range_avx2_v3(
    padded: &[u8],
    start: usize,
    end: usize,
    entries: &mut Vec<TapeEntry>,
) -> Result<(), String> {
    let ptr = padded.as_ptr();
    debug_assert!(padded.len() >= end + 64);

    let mut win = Avx2MaskWindow::new(padded, end);
    let mut out_len = entries.len();
    let mut out_cap = entries.capacity();
    let mut out_ptr = entries.as_mut_ptr();

    macro_rules! push_e {
        ($e:expr) => {{
            if out_len == out_cap {
                grow_entries(entries, out_len, &mut out_cap, &mut out_ptr);
            }
            *out_ptr.add(out_len) = $e;
            out_len += 1;
        }};
    }

    let mut stack = FastStack::new();
    let root_idx = out_len as u32;
    push_e!(TapeEntry::new(Tag::MapOpen, start as u32, 0));
    stack.push(Frame {
        open_idx: root_idx,
        is_map: true,
    });

    let mut pos = start;

    // Helper: we have just seen `{` at `brace_off` (`pos` is already past `{`).
    // Decides empty list / list / map; if map, returns `Some((key_tag, key_off, key_len))`
    // positioned at `=` so the caller immediately enters the map value path!
    macro_rules! open_block {
        ($brace_off:expr) => {{
            pos = win.skip_ws(pos);
            if pos >= end {
                return Err("Unexpected EOF after '{'".to_string());
            }
            let nb = *ptr.add(pos);
            if nb == b'}' {
                pos += 1;
                let open_idx = out_len as u32;
                push_e!(TapeEntry::new(Tag::ListOpen, $brace_off, open_idx + 1));
                None
            } else if nb == b'{' {
                let open_idx = out_len as u32;
                push_e!(TapeEntry::new(Tag::ListOpen, $brace_off, 0));
                stack.push(Frame {
                    open_idx,
                    is_map: false,
                });
                None
            } else {
                let (is_quoted, t_start, t_end) = if nb == b'"' {
                    let s = pos + 1;
                    let e = win
                        .scan_quoted(s)
                        .ok_or_else(|| format!("Unterminated string at {s}"))?;
                    pos = e + 1;
                    (true, s, e)
                } else {
                    let s = pos;
                    let e = win.scan_unquoted(padded, s);
                    if e == s {
                        return Err(format!("Unexpected byte {:?} inside '{{' at {pos}", nb as char));
                    }
                    pos = e;
                    (false, s, e)
                };
                let after_tok = win.skip_ws(pos);
                if after_tok < end && *ptr.add(after_tok) == b'=' {
                    let open_idx = out_len as u32;
                    push_e!(TapeEntry::new(Tag::MapOpen, $brace_off, 0));
                    stack.push(Frame {
                        open_idx,
                        is_map: true,
                    });
                    pos = after_tok;
                    let kt = if is_quoted {
                        Tag::KeyQuoted
                    } else {
                        Tag::KeyUnquoted
                    };
                    Some((kt, t_start as u32, (t_end - t_start) as u32))
                } else {
                    let open_idx = out_len as u32;
                    push_e!(TapeEntry::new(Tag::ListOpen, $brace_off, 0));
                    stack.push(Frame {
                        open_idx,
                        is_map: false,
                    });
                    if is_quoted {
                        push_e!(TapeEntry::new(
                            Tag::ValQuoted,
                            t_start as u32,
                            (t_end - t_start) as u32,
                        ));
                        pos = after_tok;
                    } else if (t_end - t_start == 3)
                        && after_tok < end
                        && *ptr.add(after_tok) == b'{'
                        && (&padded[t_start..t_end] == b"rgb"
                            || &padded[t_start..t_end] == b"hsv")
                    {
                        if let Some(color_end) = try_match_color(padded, after_tok, end) {
                            push_e!(TapeEntry::new(
                                Tag::ValColor,
                                t_start as u32,
                                (color_end - t_start) as u32,
                            ));
                            pos = color_end;
                        } else {
                            push_e!(TapeEntry::new(
                                Tag::ValUnquoted,
                                t_start as u32,
                                (t_end - t_start) as u32,
                            ));
                            pos = after_tok;
                        }
                    } else {
                        push_e!(TapeEntry::new(
                            Tag::ValUnquoted,
                            t_start as u32,
                            (t_end - t_start) as u32,
                        ));
                        pos = after_tok;
                    }
                    None
                }
            }
        }};
    }

    let mut pending_key: Option<(Tag, u32, u32)> = None;

    let res: Result<(), String> = (|| {
        'outer: while stack.len() > 0 {
            if stack.top_is_map() {
                // ==========================================================
                // TIGHT MAP LOOP: stays inside without checking stack.top!
                // ==========================================================
                'map_loop: loop {
                    let (mut key_tag, mut key_off, mut key_len) =
                        if let Some(pk) = pending_key.take() {
                            pk
                        } else {
                            pos = win.skip_ws(pos);
                            if pos >= end {
                                if stack.len() == 1 {
                                    (*out_ptr.add(root_idx as usize)).set_end_idx(out_len as u32);
                                    stack.pop();
                                    break 'outer;
                                }
                                return Err("Unexpected EOF inside map".to_string());
                            }
                            let b = *ptr.add(pos);
                            if b == b'}' {
                                if stack.len() == 1 {
                                    return Err(format!("Unexpected '}}' at root offset {pos}"));
                                }
                                pos += 1;
                                let frame = stack.pop();
                                (*out_ptr.add(frame.open_idx as usize)).set_end_idx(out_len as u32);
                                // Fast path: if parent is also a map, stay in 'map_loop!
                                if stack.len() > 0 && stack.top_is_map() {
                                    continue 'map_loop;
                                }
                                break 'map_loop;
                            }
                            if b == b'"' {
                                let s = pos + 1;
                                let e = win
                                    .scan_quoted(s)
                                    .ok_or_else(|| format!("Unterminated quoted key at {s}"))?;
                                pos = e + 1;
                                (Tag::KeyQuoted, s as u32, (e - s) as u32)
                            } else {
                                let s = pos;
                                let e = win.scan_unquoted(padded, s);
                                if e == s {
                                    return Err(format!(
                                        "Unexpected byte {:?} expecting map key at {pos}",
                                        b as char
                                    ));
                                }
                                pos = e;
                                (Tag::KeyUnquoted, s as u32, (e - s) as u32)
                            }
                        };

                    // Inner chain handles valueless keys (`a= b=1`) without looping back to top!
                    'have_key: loop {
                        if pos >= end || *ptr.add(pos) != b'=' {
                            pos = win.skip_ws(pos);
                            if pos >= end || *ptr.add(pos) != b'=' {
                                return Err(format!("Expected '=' after key at offset {pos}"));
                            }
                        }
                        pos += 1; // consume '='
                        pos = win.skip_ws(pos);
                        if pos >= end {
                            continue 'map_loop;
                        }
                        let vb = *ptr.add(pos);
                        if vb == b'}' {
                            continue 'map_loop;
                        }
                        if vb == b'{' {
                            push_e!(TapeEntry::new(key_tag, key_off, key_len));
                            let brace_off = pos as u32;
                            pos += 1;
                            if let Some(pk) = open_block!(brace_off) {
                                key_tag = pk.0;
                                key_off = pk.1;
                                key_len = pk.2;
                                continue 'have_key;
                            }
                            if !stack.top_is_map() {
                                break 'map_loop;
                            }
                            continue 'map_loop;
                        }

                        // Scalar value (90% hot path!)
                        let (is_quoted, v_start, v_end) = if vb == b'"' {
                            let s = pos + 1;
                            let e = win
                                .scan_quoted(s)
                                .ok_or_else(|| format!("Unterminated quoted value at {s}"))?;
                            pos = e + 1;
                            (true, s, e)
                        } else {
                            let s = pos;
                            let e = win.scan_unquoted(padded, s);
                            if e == s {
                                return Err(format!(
                                    "Unexpected byte {:?} expecting value at {pos}",
                                    vb as char
                                ));
                            }
                            pos = e;
                            (false, s, e)
                        };

                        let after_val = win.skip_ws(pos);
                        if after_val < end && *ptr.add(after_val) == b'=' {
                            // Rare valueless key: previous key dropped, this scalar IS the next key!
                            key_tag = if is_quoted {
                                Tag::KeyQuoted
                            } else {
                                Tag::KeyUnquoted
                            };
                            key_off = v_start as u32;
                            key_len = (v_end - v_start) as u32;
                            pos = after_val;
                            continue 'have_key;
                        }

                        // Emit key + scalar value in one pair (single capacity check for both!)
                        if out_len + 2 > out_cap {
                            grow_entries(entries, out_len, &mut out_cap, &mut out_ptr);
                        }
                        *out_ptr.add(out_len) = TapeEntry::new(key_tag, key_off, key_len);
                        if is_quoted {
                            *out_ptr.add(out_len + 1) = TapeEntry::new(
                                Tag::ValQuoted,
                                v_start as u32,
                                (v_end - v_start) as u32,
                            );
                            out_len += 2;
                            pos = after_val;
                        } else if (v_end - v_start == 3)
                            && after_val < end
                            && *ptr.add(after_val) == b'{'
                            && (&padded[v_start..v_end] == b"rgb"
                                || &padded[v_start..v_end] == b"hsv")
                        {
                            if let Some(color_end) = try_match_color(padded, after_val, end) {
                                *out_ptr.add(out_len + 1) = TapeEntry::new(
                                    Tag::ValColor,
                                    v_start as u32,
                                    (color_end - v_start) as u32,
                                );
                                out_len += 2;
                                pos = color_end;
                            } else {
                                *out_ptr.add(out_len + 1) = TapeEntry::new(
                                    Tag::ValUnquoted,
                                    v_start as u32,
                                    (v_end - v_start) as u32,
                                );
                                out_len += 2;
                                pos = after_val;
                            }
                        } else {
                            *out_ptr.add(out_len + 1) = TapeEntry::new(
                                Tag::ValUnquoted,
                                v_start as u32,
                                (v_end - v_start) as u32,
                            );
                            out_len += 2;
                            pos = after_val;
                        }
                        continue 'map_loop;
                    }
                }
            } else {
                // ==========================================================
                // TIGHT LIST LOOP: zero `=` checks, zero key logic!
                // ==========================================================
                'list_loop: loop {
                    pos = win.skip_ws(pos);
                    if pos >= end {
                        return Err("Unexpected EOF inside list".to_string());
                    }
                    let b = *ptr.add(pos);
                    if b == b'}' {
                        pos += 1;
                        let frame = stack.pop();
                        (*out_ptr.add(frame.open_idx as usize)).set_end_idx(out_len as u32);
                        if stack.len() > 0 && !stack.top_is_map() {
                            continue 'list_loop;
                        }
                        break 'list_loop;
                    }
                    if b == b'{' {
                        let brace_off = pos as u32;
                        pos += 1;
                        if let Some(pk) = open_block!(brace_off) {
                            pending_key = Some(pk);
                            break 'list_loop;
                        }
                        continue 'list_loop;
                    }
                    if b == b'"' {
                        let s = pos + 1;
                        let e = win
                            .scan_quoted(s)
                            .ok_or_else(|| format!("Unterminated quoted list element at {s}"))?;
                        pos = e + 1;
                        push_e!(TapeEntry::new(Tag::ValQuoted, s as u32, (e - s) as u32));
                    } else {
                        let s = pos;
                        let e = win.scan_unquoted(padded, s);
                        if e == s {
                            return Err(format!("Unexpected byte {:?} in list at {pos}", b as char));
                        }
                        pos = e;
                        if e - s == 3 && (&padded[s..e] == b"rgb" || &padded[s..e] == b"hsv") {
                            let after = win.skip_ws(pos);
                            if after < end && *ptr.add(after) == b'{' {
                                if let Some(color_end) = try_match_color(padded, after, end) {
                                    push_e!(TapeEntry::new(
                                        Tag::ValColor,
                                        s as u32,
                                        (color_end - s) as u32,
                                    ));
                                    pos = color_end;
                                    continue 'list_loop;
                                }
                            }
                        }
                        push_e!(TapeEntry::new(Tag::ValUnquoted, s as u32, (e - s) as u32));
                    }
                }
            }
        }
        Ok(())
    })();

    entries.set_len(out_len);
    res?;
    if win.saw_bad_utf8 {
        return Err("Invalid UTF-8 in input".to_string());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Portable scalar fallback (non-AVX2 / ARM / etc.)
// ---------------------------------------------------------------------------

fn parse_range_scalar(
    padded: &[u8],
    start: usize,
    end: usize,
    entries: &mut Vec<TapeEntry>,
) -> Result<(), String> {
    let mut stack = FastStack::new();
    let root_idx = entries.len() as u32;
    entries.push(TapeEntry::new(Tag::MapOpen, start as u32, 0));
    stack.push(Frame {
        open_idx: root_idx,
        is_map: true,
    });

    let mut pos = start;
    let mut pending_key: Option<(Tag, u32, u32)> = None;

    while stack.len() > 0 {
        if stack.top_is_map() {
            let (key_tag, key_off, key_len) = if let Some(pk) = pending_key.take() {
                pk
            } else {
                pos = simd_scan::skip_ws(padded, pos, end);
                if pos >= end {
                    if stack.len() == 1 {
                        let close_idx = entries.len() as u32;
                        entries[root_idx as usize].set_end_idx(close_idx);
                        stack.pop();
                        break;
                    }
                    return Err("Unexpected EOF inside map".to_string());
                }
                let b = padded[pos];
                if b == b'}' {
                    if stack.len() == 1 {
                        return Err(format!("Unexpected '}}' at root offset {pos}"));
                    }
                    pos += 1;
                    let frame = stack.pop();
                    let close_idx = entries.len() as u32;
                    entries[frame.open_idx as usize].set_end_idx(close_idx);
                    continue;
                }
                if b == b'"' {
                    let s_start = pos + 1;
                    let s_end = simd_scan::scan_quoted_scalar(padded, s_start, end)
                        .ok_or_else(|| format!("Unterminated quoted key at {pos}"))?;
                    pos = s_end + 1;
                    (Tag::KeyQuoted, s_start as u32, (s_end - s_start) as u32)
                } else {
                    let s_start = pos;
                    let s_end = simd_scan::scan_unquoted_scalar(padded, s_start, end);
                    if s_end == s_start {
                        return Err(format!(
                            "Unexpected byte {:?} expecting map key at {pos}",
                            b as char
                        ));
                    }
                    pos = s_end;
                    (Tag::KeyUnquoted, s_start as u32, (s_end - s_start) as u32)
                }
            };

            pos = simd_scan::skip_ws(padded, pos, end);
            if pos >= end || padded[pos] != b'=' {
                return Err(format!("Expected '=' after key at offset {pos}"));
            }
            pos += 1;

            pos = simd_scan::skip_ws(padded, pos, end);
            if pos >= end || padded[pos] == b'}' {
                continue;
            }
            let vb = padded[pos];
            if vb == b'{' {
                entries.push(TapeEntry::new(key_tag, key_off, key_len));
                let brace_off = pos as u32;
                pos += 1;
                pos = simd_scan::skip_ws(padded, pos, end);
                if pos >= end {
                    return Err("Unexpected EOF after '{'".to_string());
                }
                let nb = padded[pos];
                if nb == b'}' {
                    pos += 1;
                    let open_idx = entries.len() as u32;
                    entries.push(TapeEntry::new(Tag::ListOpen, brace_off, open_idx + 1));
                    continue;
                }
                if nb == b'{' {
                    let open_idx = entries.len() as u32;
                    entries.push(TapeEntry::new(Tag::ListOpen, brace_off, 0));
                    stack.push(Frame {
                        open_idx,
                        is_map: false,
                    });
                    continue;
                }
                let (is_quoted, t_start, t_end) = if nb == b'"' {
                    let s = pos + 1;
                    let e = simd_scan::scan_quoted_scalar(padded, s, end)
                        .ok_or_else(|| format!("Unterminated string at {pos}"))?;
                    pos = e + 1;
                    (true, s, e)
                } else {
                    let s = pos;
                    let e = simd_scan::scan_unquoted_scalar(padded, s, end);
                    if e == s {
                        return Err(format!(
                            "Unexpected byte {:?} inside '{{' at {pos}",
                            nb as char
                        ));
                    }
                    pos = e;
                    (false, s, e)
                };
                let after_tok = simd_scan::skip_ws(padded, pos, end);
                if after_tok < end && padded[after_tok] == b'=' {
                    let open_idx = entries.len() as u32;
                    entries.push(TapeEntry::new(Tag::MapOpen, brace_off, 0));
                    stack.push(Frame {
                        open_idx,
                        is_map: true,
                    });
                    let kt = if is_quoted {
                        Tag::KeyQuoted
                    } else {
                        Tag::KeyUnquoted
                    };
                    pending_key = Some((kt, t_start as u32, (t_end - t_start) as u32));
                    pos = after_tok;
                } else {
                    let open_idx = entries.len() as u32;
                    entries.push(TapeEntry::new(Tag::ListOpen, brace_off, 0));
                    stack.push(Frame {
                        open_idx,
                        is_map: false,
                    });
                    if is_quoted {
                        entries.push(TapeEntry::new(
                            Tag::ValQuoted,
                            t_start as u32,
                            (t_end - t_start) as u32,
                        ));
                    } else if (t_end - t_start == 3)
                        && after_tok < end
                        && padded[after_tok] == b'{'
                        && (&padded[t_start..t_end] == b"rgb"
                            || &padded[t_start..t_end] == b"hsv")
                    {
                        if let Some(color_end) = try_match_color(padded, after_tok, end) {
                            entries.push(TapeEntry::new(
                                Tag::ValColor,
                                t_start as u32,
                                (color_end - t_start) as u32,
                            ));
                            pos = color_end;
                        } else {
                            entries.push(TapeEntry::new(
                                Tag::ValUnquoted,
                                t_start as u32,
                                (t_end - t_start) as u32,
                            ));
                        }
                    } else {
                        entries.push(TapeEntry::new(
                            Tag::ValUnquoted,
                            t_start as u32,
                            (t_end - t_start) as u32,
                        ));
                    }
                }
                continue;
            }

            let (is_quoted, v_start, v_end) = if vb == b'"' {
                let s = pos + 1;
                let e = simd_scan::scan_quoted_scalar(padded, s, end)
                    .ok_or_else(|| format!("Unterminated quoted value at {pos}"))?;
                pos = e + 1;
                (true, s, e)
            } else {
                let s = pos;
                let e = simd_scan::scan_unquoted_scalar(padded, s, end);
                if e == s {
                    return Err(format!(
                        "Unexpected byte {:?} expecting value at {pos}",
                        vb as char
                    ));
                }
                pos = e;
                (false, s, e)
            };

            let after_val = simd_scan::skip_ws(padded, pos, end);
            if after_val < end && padded[after_val] == b'=' {
                let kt = if is_quoted {
                    Tag::KeyQuoted
                } else {
                    Tag::KeyUnquoted
                };
                pending_key = Some((kt, v_start as u32, (v_end - v_start) as u32));
                pos = after_val;
                continue;
            }

            entries.push(TapeEntry::new(key_tag, key_off, key_len));
            if is_quoted {
                entries.push(TapeEntry::new(
                    Tag::ValQuoted,
                    v_start as u32,
                    (v_end - v_start) as u32,
                ));
                pos = after_val;
            } else if (v_end - v_start == 3)
                && after_val < end
                && padded[after_val] == b'{'
                && (&padded[v_start..v_end] == b"rgb" || &padded[v_start..v_end] == b"hsv")
            {
                if let Some(color_end) = try_match_color(padded, after_val, end) {
                    entries.push(TapeEntry::new(
                        Tag::ValColor,
                        v_start as u32,
                        (color_end - v_start) as u32,
                    ));
                    pos = color_end;
                } else {
                    entries.push(TapeEntry::new(
                        Tag::ValUnquoted,
                        v_start as u32,
                        (v_end - v_start) as u32,
                    ));
                    pos = after_val;
                }
            } else {
                entries.push(TapeEntry::new(
                    Tag::ValUnquoted,
                    v_start as u32,
                    (v_end - v_start) as u32,
                ));
                pos = after_val;
            }
        } else {
            pos = simd_scan::skip_ws(padded, pos, end);
            if pos >= end {
                return Err("Unexpected EOF inside list".to_string());
            }
            let b = padded[pos];
            if b == b'}' {
                pos += 1;
                let frame = stack.pop();
                let close_idx = entries.len() as u32;
                entries[frame.open_idx as usize].set_end_idx(close_idx);
                continue;
            }
            if b == b'{' {
                let brace_off = pos as u32;
                pos += 1;
                pos = simd_scan::skip_ws(padded, pos, end);
                if pos >= end {
                    return Err("Unexpected EOF after '{' in list".to_string());
                }
                let nb = padded[pos];
                if nb == b'}' {
                    pos += 1;
                    let open_idx = entries.len() as u32;
                    entries.push(TapeEntry::new(Tag::ListOpen, brace_off, open_idx + 1));
                    continue;
                }
                if nb == b'{' {
                    let open_idx = entries.len() as u32;
                    entries.push(TapeEntry::new(Tag::ListOpen, brace_off, 0));
                    stack.push(Frame {
                        open_idx,
                        is_map: false,
                    });
                    continue;
                }
                let (is_quoted, t_start, t_end) = if nb == b'"' {
                    let s = pos + 1;
                    let e = simd_scan::scan_quoted_scalar(padded, s, end)
                        .ok_or_else(|| format!("Unterminated string at {pos}"))?;
                    pos = e + 1;
                    (true, s, e)
                } else {
                    let s = pos;
                    let e = simd_scan::scan_unquoted_scalar(padded, s, end);
                    if e == s {
                        return Err(format!(
                            "Unexpected byte {:?} inside '{{' at {pos}",
                            nb as char
                        ));
                    }
                    pos = e;
                    (false, s, e)
                };
                let after_tok = simd_scan::skip_ws(padded, pos, end);
                if after_tok < end && padded[after_tok] == b'=' {
                    let open_idx = entries.len() as u32;
                    entries.push(TapeEntry::new(Tag::MapOpen, brace_off, 0));
                    stack.push(Frame {
                        open_idx,
                        is_map: true,
                    });
                    let kt = if is_quoted {
                        Tag::KeyQuoted
                    } else {
                        Tag::KeyUnquoted
                    };
                    pending_key = Some((kt, t_start as u32, (t_end - t_start) as u32));
                    pos = after_tok;
                } else {
                    let open_idx = entries.len() as u32;
                    entries.push(TapeEntry::new(Tag::ListOpen, brace_off, 0));
                    stack.push(Frame {
                        open_idx,
                        is_map: false,
                    });
                    if is_quoted {
                        entries.push(TapeEntry::new(
                            Tag::ValQuoted,
                            t_start as u32,
                            (t_end - t_start) as u32,
                        ));
                    } else if (t_end - t_start == 3)
                        && after_tok < end
                        && padded[after_tok] == b'{'
                        && (&padded[t_start..t_end] == b"rgb"
                            || &padded[t_start..t_end] == b"hsv")
                    {
                        if let Some(color_end) = try_match_color(padded, after_tok, end) {
                            entries.push(TapeEntry::new(
                                Tag::ValColor,
                                t_start as u32,
                                (color_end - t_start) as u32,
                            ));
                            pos = color_end;
                        } else {
                            entries.push(TapeEntry::new(
                                Tag::ValUnquoted,
                                t_start as u32,
                                (t_end - t_start) as u32,
                            ));
                        }
                    } else {
                        entries.push(TapeEntry::new(
                            Tag::ValUnquoted,
                            t_start as u32,
                            (t_end - t_start) as u32,
                        ));
                    }
                }
                continue;
            }

            if b == b'"' {
                let s = pos + 1;
                let e = simd_scan::scan_quoted_scalar(padded, s, end)
                    .ok_or_else(|| format!("Unterminated quoted list element at {pos}"))?;
                pos = e + 1;
                entries.push(TapeEntry::new(Tag::ValQuoted, s as u32, (e - s) as u32));
            } else {
                let s = pos;
                let e = simd_scan::scan_unquoted_scalar(padded, s, end);
                if e == s {
                    return Err(format!("Unexpected byte {:?} in list at {pos}", b as char));
                }
                pos = e;
                if e - s == 3 && (&padded[s..e] == b"rgb" || &padded[s..e] == b"hsv") {
                    let after = simd_scan::skip_ws(padded, pos, end);
                    if after < end && padded[after] == b'{' {
                        if let Some(color_end) = try_match_color(padded, after, end) {
                            entries.push(TapeEntry::new(
                                Tag::ValColor,
                                s as u32,
                                (color_end - s) as u32,
                            ));
                            pos = color_end;
                            continue;
                        }
                    }
                }
                entries.push(TapeEntry::new(Tag::ValUnquoted, s as u32, (e - s) as u32));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{diff_values, tape_to_nom_value};
    use crate::parser::parse_file;

    fn assert_nom_parity(input: &str) {
        let nom_val = parse_file(input).expect("nom parse failed");
        let tape = parse_tape_str(input).expect("tape parse failed");
        let tape_val = tape_to_nom_value(&tape);
        let diffs = diff_values(&nom_val, &tape_val, 10);
        assert!(
            diffs.is_empty(),
            "Parity diff for input {:?}:\n{:#?}",
            input,
            diffs
        );
    }

    #[test]
    fn test_tape_edge_cases_parity() {
        let cases = [
            "key1=value1 key2={ list of values } key3={ {} {1 2 3} }",
            r#"x=1 x=1 y=1 y=2 z=1 z="asdf""#,
            "x={1 1 1} x={2 2 2} x={3 3 3}",
            "k=v k={} k={ inner=1 } k={ {} {1 2 3} }",
            "k={} k=v k={ inner=1 } k={ {} {1 2 3} }",
            "key=subject_holdings_limit value=",
            "valueless_key= valued_key=value",
            "empty_map={ only_valueless= } empty_list={}",
            "expired=yes\nevent_id=\t\tscope={ type=none id=0 random={ 0 3991148998 } }",
            r#"prefix="GATE \\" msg="\"Escaped\"" uni="Unicode ßäöü😂""#,
            r#""quoted_key"="val" "123"=456"#,
            "1=nano_shipyard a=influence b=infinity c={ { influence 50 } { alloys 250 } }",
            "c1=rgb { 0.1 0.2 0.3 } c2=hsv { 1 2 3 } list={ rgb { 1 2 3 } 42 }",
            "not_color={ rgb { a=1 } }",
            "d1=2200.04.03 d2=1.1.1 n1=007 n2=-42 f1=-73.25",
            r#"intel={ { 77 { intel=10 stale_intel={ } } } }"#,
        ];
        for c in cases {
            assert_nom_parity(c);
            // Also verify scalar fallback produces the exact same tape entries as default/AVX2!
            let raw = PaddedBytes::from_slice(c.as_bytes());
            let mut scalar_entries = Vec::new();
            parse_range_scalar(raw.as_padded(), 0, raw.len(), &mut scalar_entries)
                .expect("scalar parse failed");
            let tape = parse_tape_str(c).expect("tape parse failed");
            assert_eq!(
                tape.entries.len(),
                scalar_entries.len(),
                "AVX2 vs scalar entry count mismatch for {c:?}"
            );
            for (i, (a, b)) in tape.entries.iter().zip(scalar_entries.iter()).enumerate() {
                assert_eq!(a.0, b.0, "AVX2 vs scalar entry[{i}] mismatch for {c:?}");
            }
        }
    }

    #[test]
    fn test_tape_deep_nesting_and_stack_overflow_spill() {
        // Test both inline FastStack (depth 250) and heap overflow spill (depth 600 > 512)
        for depth in [250, 600] {
            let input = format!(
                "outer={}{}{}",
                "{".repeat(depth),
                "key=value",
                "}".repeat(depth)
            );
            let tape = parse_tape_str(&input).expect("deep nesting should parse");
            if depth == 250 {
                assert_nom_parity(&input);
            } else {
                // Verify container end_idx matches total entries
                assert_eq!(tape.entries[0].end_idx(), tape.entries.len());
            }
        }
    }

    #[test]
    fn test_tape_64byte_window_boundaries() {
        // Exercise unquoted tokens, quoted strings, escapes (`\\` and `\"`), long whitespace runs,
        // and multi-byte UTF-8 chars straddling offsets 62..66 (64-byte AVX2 window boundary).
        for pad in 54..=67 {
            let prefix = format!("k={} ", "a".repeat(pad));
            let cases = [
                format!("{prefix}tok_crossing_boundary=12345"),
                format!("{prefix}q=\"hello \\\"world\\\" \\\\\""),
                format!("{prefix}u=\"ßäöü😂中文\""),
                format!("k={}\"v\"", " ".repeat(pad + 10)),
                format!("{prefix}end_at_eof"),
            ];
            for input in &cases {
                if input.contains("end_at_eof") {
                    // Valid as `key=value` with no trailing newline
                    let s = format!("a={} b=end_at_eof", "x".repeat(pad));
                    assert_nom_parity(&s);
                } else {
                    assert_nom_parity(input);
                }
            }
        }
    }

    #[test]
    fn test_tape_malformed_inputs_return_err() {
        let bad = [
            "a=\"unterminated",
            "a={ b=1",
            "a=1 }",
            "a 1",
            "a={ 1 2",
        ];
        for s in bad {
            assert!(parse_tape_str(s).is_err(), "expected error for {s:?}");
        }
        // Invalid UTF-8 bytes must be rejected on both AVX2 and scalar paths
        let invalid_utf8 = PaddedBytes::from_slice(b"a=\"bad\xFF\xFEutf8\"");
        assert!(parse_tape(invalid_utf8).is_err());

        // Regression test: invalid UTF-8 inside a long non-ASCII unquoted token spanning
        // multiple 64-byte AVX2 windows (middle window skipped by scalar fallback).
        let mut long_bad: Vec<u8> = b"k=".to_vec();
        long_bad.extend_from_slice("é".as_bytes());
        long_bad.extend(std::iter::repeat_n(b'a', 80));
        long_bad.push(0xFF);
        long_bad.extend(std::iter::repeat_n(b'a', 150));
        long_bad.extend_from_slice(b"\nx=1\n");
        assert!(
            parse_tape(PaddedBytes::from_slice(&long_bad)).is_err(),
            "expected invalid UTF-8 in skipped middle window to be rejected"
        );
    }

    #[test]
    fn test_signed_inf_nan_nom_parity() {
        assert_nom_parity(
            "a=-inf b=+inf c=-INF d=-nan e=+NaN f=inf g=INF h=nan i=NaN j=infinity k=-infinity",
        );
    }

    #[test]
    fn test_non_ascii_unquoted_tokens_linear_time_and_parity() {
        // Long valid non-ASCII unquoted token spanning >3 64-byte windows
        let long_ok = format!("k=é{}é{} x=1\n", "a".repeat(90), "b".repeat(120));
        assert_nom_parity(&long_ok);

        // Many non-ASCII unquoted tokens followed by a large ASCII tail:
        // must run in O(n), not O(n^2).
        let mut big = String::with_capacity(2_500_000);
        for i in 0..10_000 {
            use std::fmt::Write;
            let _ = writeln!(big, "k{i}=value_é");
        }
        for i in 0..10_000 {
            use std::fmt::Write;
            let _ = writeln!(big, "p{i}={}", "x".repeat(200));
        }
        let tape = parse_tape_str(&big).expect("valid non-ASCII unquoted input must parse");
        assert!(tape.entries.len() > 40_000);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_avx2_nibble_lut_exhaustive_256_bytes() {
        if !is_x86_feature_detected!("avx2") {
            return;
        }
        // Feed all 256 byte values (4 aligned 64-byte windows) into Avx2MaskWindow::reload
        // and assert exact equivalence with `is_ascii_ws` and `ASCII_UNQUOTED_OK` for every byte!
        let mut all_bytes = Vec::with_capacity(256 + 64);
        for b in 0u8..=255u8 {
            all_bytes.push(b);
        }
        all_bytes.resize(256 + 64, 0);

        let mut win = Avx2MaskWindow::new(&all_bytes, 256);
        for chunk_idx in 0..4usize {
            let base = chunk_idx * 64;
            unsafe { win.reload(base) };
            for bit in 0..64usize {
                let b = (base + bit) as u8;
                let mask_non_ws = ((win.m_non_ws >> bit) & 1) != 0;
                let mask_stop = ((win.m_stop >> bit) & 1) != 0;
                let mask_qt_bs = ((win.m_qt_bs >> bit) & 1) != 0;

                assert_eq!(
                    mask_non_ws,
                    !is_ascii_ws(b),
                    "m_non_ws mismatch for byte 0x{b:02X}"
                );
                let expected_stop = b >= 0x80 || !ASCII_UNQUOTED_OK[b as usize];
                assert_eq!(
                    mask_stop, expected_stop,
                    "m_stop mismatch for byte 0x{b:02X}"
                );
                assert_eq!(
                    mask_qt_bs,
                    b == b'"' || b == b'\\',
                    "m_qt_bs mismatch for byte 0x{b:02X}"
                );
            }
        }
        // Bytes 128..255 are invalid UTF-8, so local UTF-8 validation must flag saw_bad_utf8
        assert!(win.saw_bad_utf8);
    }
}
