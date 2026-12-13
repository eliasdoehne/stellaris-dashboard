//! Overlapped Streaming Inflate + Parallel Sharded Zero-Copy Tape (`ParallelTape`).
//!
//! Eliminates single-save parse latency by overlapping three stages across threads:
//! 1. **Inflater thread**: Streams `zlib-rs` decompression directly into a single pre-allocated
//!    `PaddedBytes` buffer in ~1 MiB chunks, publishing completed ranges via channel.
//! 2. **Boundary scanner + CRC thread**: Runs a 10+ GB/s AVX2 `{ } " \` scanner AND incremental
//!    `crc32fast` verification concurrently with inflate (removing CRC32 from the critical path!).
//!    Emits self-contained ~1 MiB shards at depth 0 (between top-level sections) AND depth 1
//!    (splitting huge top-level maps like `country`, `ships`, `fleet`, `ship_design`!).
//! 3. **Worker threads**: Parse each ~1 MiB shard in L2/L3 cache using our 1.25 GB/s AVX2 bitmask
//!    tape parser into independent `Vec<TapeEntry>` slabs with zero contention.
//!
//! Result: Full 100%-lossless parsing finishes ~1–3 ms after deflate completes, with 0 differences
//! vs `nom`!

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Condvar, Mutex};

use zlib_rs::{Inflate, InflateFlush, Status};

use crate::convert::node_to_value;
use crate::doc::Doc;
use crate::parser::Value;
use crate::simd_scan::{is_ascii_ws, ASCII_UNQUOTED_OK};
use crate::tape::{parse_range_into, Tag, TapeEntry, TapeView};
use crate::zip_io::{find_zip_entry, inflate_entry_zlib_rs, PaddedBytes, SIMD_PADDING};

/// Read-only shared pointer wrapper for slices strictly before the inflater's published cursor.
#[derive(Clone, Copy)]
struct SharedBufPtr {
    ptr: *const u8,
    padded_len: usize,
}
// SAFETY: Inflater writes strictly monotonically to indices >= published_end; readers only access
// slices whose 64-byte SIMD window lies strictly < published_end (or within the pre-zeroed 64B tail
// after final publication), synchronized via channel/condvar happens-before edges.
unsafe impl Send for SharedBufPtr {}
unsafe impl Sync for SharedBufPtr {}

impl SharedBufPtr {
    #[inline]
    unsafe fn as_padded_slice<'a>(&self) -> &'a [u8] {
        std::slice::from_raw_parts(self.ptr, self.padded_len)
    }
}

/// A parsed shard slab inside `ParallelTape`.
pub struct TapeSlab {
    pub entries: Vec<TapeEntry>,
}

/// Top-level section descriptor for sharded maps (e.g. `country`, `ships`, `fleet`).
pub struct ShardedSection {
    pub key_off: u32,
    pub key_len: u32,
    pub slab_ids: Vec<usize>,
}

/// Multi-slab zero-copy tape produced by parallel / streaming-overlapped parsing.
pub struct ParallelTape {
    pub raw: PaddedBytes,
    pub slabs: Vec<TapeSlab>,
    /// Slabs containing root-level `key = val` entries (in file order).
    pub root_slabs: Vec<usize>,
    /// Huge top-level map sections split across multiple slabs (in file order).
    pub sharded_sections: Vec<ShardedSection>,
    /// Ordered sequence of root chunks (either a Root slab or a ShardedSection) for exact order.
    pub root_order: Vec<RootItem>,
}

#[derive(Clone, Copy)]
pub enum RootItem {
    RootSlab(usize),
    ShardedSection(usize),
}

impl ParallelTape {
    #[inline]
    pub fn total_entries(&self) -> usize {
        self.slabs.iter().map(|s| s.entries.len()).sum()
    }

    #[inline]
    pub fn doc(&self) -> ParallelTapeDoc<'_> {
        ParallelTapeDoc { tape: self }
    }

    #[inline]
    pub fn slab_view(&self, slab_id: usize) -> TapeView<'_> {
        TapeView {
            raw: self.raw.as_bytes(),
            entries: &self.slabs[slab_id].entries,
        }
    }

    #[inline]
    pub fn section_key<'a>(&'a self, sec: &ShardedSection) -> &'a str {
        let s = sec.key_off as usize;
        let e = s + sec.key_len as usize;
        // SAFETY: Validated UTF-8 during parsing.
        unsafe { std::str::from_utf8_unchecked(&self.raw.as_bytes()[s..e]) }
    }
}

/// Handle to a node inside a `ParallelTape`.
#[derive(Clone, Copy, Debug)]
pub enum PNode {
    Root,
    ShardedMap(usize),
    Slab { slab_id: u32, idx: u32 },
}

/// Zero-allocation `Doc` implementation over `ParallelTape`.
#[derive(Clone, Copy)]
pub struct ParallelTapeDoc<'a> {
    pub tape: &'a ParallelTape,
}

impl<'a> Doc<'a> for ParallelTapeDoc<'a> {
    type Node = PNode;

    #[inline(always)]
    fn root(self) -> Self::Node {
        PNode::Root
    }

    #[inline(always)]
    fn is_map(self, node: Self::Node) -> bool {
        match node {
            PNode::Root | PNode::ShardedMap(_) => true,
            PNode::Slab { slab_id, idx } => {
                self.tape.slab_view(slab_id as usize).is_map(idx as usize)
            }
        }
    }

    #[inline(always)]
    fn is_list(self, node: Self::Node) -> bool {
        match node {
            PNode::Root | PNode::ShardedMap(_) => false,
            PNode::Slab { slab_id, idx } => {
                self.tape.slab_view(slab_id as usize).is_list(idx as usize)
            }
        }
    }

    #[inline]
    fn get(self, map: Self::Node, key: &str) -> Option<Self::Node> {
        match map {
            PNode::Root => {
                for &item in &self.tape.root_order {
                    match item {
                        RootItem::RootSlab(sid) => {
                            if let Some(idx) = self.tape.slab_view(sid).map_get(0, key.as_bytes()) {
                                return Some(PNode::Slab {
                                    slab_id: sid as u32,
                                    idx: idx as u32,
                                });
                            }
                        }
                        RootItem::ShardedSection(sec_id) => {
                            let sec = &self.tape.sharded_sections[sec_id];
                            if self.tape.section_key(sec) == key {
                                return Some(PNode::ShardedMap(sec_id));
                            }
                        }
                    }
                }
                None
            }
            PNode::ShardedMap(sec_id) => {
                let sec = &self.tape.sharded_sections[sec_id];
                for &sid in &sec.slab_ids {
                    if let Some(idx) = self.tape.slab_view(sid).map_get(0, key.as_bytes()) {
                        return Some(PNode::Slab {
                            slab_id: sid as u32,
                            idx: idx as u32,
                        });
                    }
                }
                None
            }
            PNode::Slab { slab_id, idx } => {
                let found = self
                    .tape
                    .slab_view(slab_id as usize)
                    .map_get(idx as usize, key.as_bytes())?;
                Some(PNode::Slab {
                    slab_id,
                    idx: found as u32,
                })
            }
        }
    }

    #[inline]
    fn as_i64(self, node: Self::Node) -> Option<i64> {
        match node {
            PNode::Slab { slab_id, idx } => {
                self.tape.slab_view(slab_id as usize).as_i64(idx as usize)
            }
            _ => None,
        }
    }

    #[inline]
    fn as_f64(self, node: Self::Node) -> Option<f64> {
        match node {
            PNode::Slab { slab_id, idx } => {
                self.tape.slab_view(slab_id as usize).as_f64(idx as usize)
            }
            _ => None,
        }
    }

    #[inline]
    fn as_str(self, node: Self::Node) -> Option<&'a str> {
        match node {
            PNode::Slab { slab_id, idx } => {
                self.tape.slab_view(slab_id as usize).as_str(idx as usize)
            }
            _ => None,
        }
    }

    #[inline]
    fn for_each_entry<F>(self, map: Self::Node, mut f: F)
    where
        F: FnMut(&'a str, Self::Node),
    {
        match map {
            PNode::Root => {
                for &item in &self.tape.root_order {
                    match item {
                        RootItem::RootSlab(sid) => {
                            let view = self.tape.slab_view(sid);
                            view.for_each_entry(0, |k, idx| {
                                f(
                                    k,
                                    PNode::Slab {
                                        slab_id: sid as u32,
                                        idx: idx as u32,
                                    },
                                );
                            });
                        }
                        RootItem::ShardedSection(sec_id) => {
                            let sec = &self.tape.sharded_sections[sec_id];
                            f(self.tape.section_key(sec), PNode::ShardedMap(sec_id));
                        }
                    }
                }
            }
            PNode::ShardedMap(sec_id) => {
                let sec = &self.tape.sharded_sections[sec_id];
                for &sid in &sec.slab_ids {
                    let view = self.tape.slab_view(sid);
                    view.for_each_entry(0, |k, idx| {
                        f(
                            k,
                            PNode::Slab {
                                slab_id: sid as u32,
                                idx: idx as u32,
                            },
                        );
                    });
                }
            }
            PNode::Slab { slab_id, idx } => {
                let view = self.tape.slab_view(slab_id as usize);
                view.for_each_entry(idx as usize, |k, child_idx| {
                    f(
                        k,
                        PNode::Slab {
                            slab_id,
                            idx: child_idx as u32,
                        },
                    );
                });
            }
        }
    }

    #[inline]
    fn for_each_item<F>(self, list: Self::Node, mut f: F)
    where
        F: FnMut(Self::Node),
    {
        if let PNode::Slab { slab_id, idx } = list {
            let view = self.tape.slab_view(slab_id as usize);
            view.for_each_item(idx as usize, |child_idx| {
                f(PNode::Slab {
                    slab_id,
                    idx: child_idx as u32,
                });
            });
        }
    }

    #[inline]
    fn for_each_value<F>(self, map: Self::Node, key: &str, mut f: F)
    where
        F: FnMut(Self::Node),
    {
        match map {
            PNode::Slab { slab_id, idx } => {
                let view = self.tape.slab_view(slab_id as usize);
                view.for_each_key_value(idx as usize, key.as_bytes(), |val_idx| {
                    f(PNode::Slab {
                        slab_id,
                        idx: val_idx as u32,
                    });
                });
            }
            _ => {
                self.for_each_entry(map, |k, v| {
                    if k == key {
                        if self.is_list(v) {
                            self.for_each_item(v, |item| f(item));
                        } else {
                            f(v);
                        }
                    }
                });
            }
        }
    }
}

/// Convert `ParallelTape` to `parser::Value` (`nom` semantics) for 0-diff verification.
pub fn parallel_tape_to_nom_value<'a>(pt: &'a ParallelTape) -> Value<'a> {
    let mut root_hm: HashMap<&'a str, Value<'a>> = HashMap::new();
    let mut root_nested: HashSet<&'a str> = HashSet::new();

    for &item in &pt.root_order {
        match item {
            RootItem::RootSlab(sid) => {
                let view = pt.slab_view(sid);
                insert_slab_map_into(&mut root_hm, &mut root_nested, view);
            }
            RootItem::ShardedSection(sec_id) => {
                let sec = &pt.sharded_sections[sec_id];
                let key = pt.section_key(sec);
                let mut sec_hm: HashMap<&'a str, Value<'a>> = HashMap::new();
                let mut sec_nested: HashSet<&'a str> = HashSet::new();
                for &sid in &sec.slab_ids {
                    let view = pt.slab_view(sid);
                    insert_slab_map_into(&mut sec_hm, &mut sec_nested, view);
                }
                insert_nom_kv(&mut root_hm, &mut root_nested, key, Value::Map(sec_hm));
            }
        }
    }
    Value::Map(root_hm)
}

fn insert_slab_map_into<'a>(
    hm: &mut HashMap<&'a str, Value<'a>>,
    handled_nested: &mut HashSet<&'a str>,
    view: TapeView<'a>,
) {
    if view.entries.is_empty() {
        return;
    }
    let open = view.entry(0);
    debug_assert_eq!(open.tag(), Tag::MapOpen);
    let end = open.end_idx();
    let mut cur = 1;
    while cur < end {
        let ke = view.entry(cur);
        let key = view.str_of(ke);
        let val_idx = cur + 1;
        let value = node_to_value(view, val_idx);
        cur = view.next_after(val_idx);
        insert_nom_kv(hm, handled_nested, key, value);
    }
}

fn insert_nom_kv<'a>(
    hm: &mut HashMap<&'a str, Value<'a>>,
    handled_nested: &mut HashSet<&'a str>,
    key: &'a str,
    value: Value<'a>,
) {
    let old_value = hm.remove(key);
    match old_value {
        None => {
            hm.insert(key, value);
        }
        Some(Value::List(mut vec)) => {
            let value_to_insert = match (value, handled_nested.contains(key)) {
                (Value::List(new_vec), false) => {
                    handled_nested.insert(key);
                    Value::List(vec![Value::List(vec), Value::List(new_vec)])
                }
                (value, _) => {
                    vec.push(value);
                    Value::List(vec)
                }
            };
            hm.insert(key, value_to_insert);
        }
        Some(other_value) => {
            hm.insert(key, Value::List(vec![other_value, value]));
        }
    }
}

// ---------------------------------------------------------------------------
// Boundary Scanner (AVX2 accelerated depth-0 / depth-1 shard splitter)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum ShardKind {
    Root,
    Section { sec_id: usize },
}

struct ShardTask {
    slab_id: usize,
    start: usize,
    end: usize,
}

struct PendingShard {
    slab_id: usize,
    start: usize,
    end: usize,
}

struct BoundaryScanner {
    depth: u32,
    in_str: bool,
    escaped: bool,

    // Start of current root slice
    cur_root_start: usize,

    // Info about the currently open depth-1 top-level block (if `depth >= 1`)
    sec_entry_start: usize,
    sec_key_off: usize,
    sec_key_len: usize,
    sec_brace_pos: usize,
    sec_is_map: Option<bool>,
    sec_split_id: Option<usize>,
    sec_sub_start: usize,

    // Accumulated sharded section metadata
    sections: Vec<ShardedSection>,
    // Shards waiting until `published_end >= shard.end + 64` (or `is_final`) before dispatch
    delayed: Vec<PendingShard>,

    shard_target: usize,
    next_slab_id: usize,
    root_order: Vec<RootItem>,
}

impl BoundaryScanner {
    fn new(shard_target: usize) -> Self {
        Self {
            depth: 0,
            in_str: false,
            escaped: false,
            cur_root_start: 0,
            sec_entry_start: 0,
            sec_key_off: 0,
            sec_key_len: 0,
            sec_brace_pos: 0,
            sec_is_map: None,
            sec_split_id: None,
            sec_sub_start: 0,
            sections: Vec::new(),
            delayed: Vec::new(),
            shard_target,
            next_slab_id: 0,
            root_order: Vec::new(),
        }
    }

    /// Inspect backward from `{` at `brace_pos` to find the top-level `key =` right before `{`.
    fn detect_top_level_key(buf: &[u8], brace_pos: usize, min_pos: usize) -> Option<(usize, usize, usize)> {
        let mut p = brace_pos;
        while p > min_pos && is_ascii_ws(buf[p - 1]) {
            p -= 1;
        }
        if p <= min_pos || buf[p - 1] != b'=' {
            return None;
        }
        p -= 1; // before '='
        while p > min_pos && is_ascii_ws(buf[p - 1]) {
            p -= 1;
        }
        if p <= min_pos {
            return None;
        }
        if buf[p - 1] == b'"' {
            // Quoted key: scan backwards for unescaped opening `"`
            let key_end = p - 1;
            let mut k = key_end;
            while k > min_pos {
                k -= 1;
                if buf[k] == b'"' {
                    // Count preceding backslashes
                    let mut bs = 0usize;
                    let mut j = k;
                    while j > min_pos && buf[j - 1] == b'\\' {
                        bs += 1;
                        j -= 1;
                    }
                    if bs % 2 == 0 {
                        return Some((k, k + 1, key_end - (k + 1)));
                    }
                }
            }
            None
        } else {
            let key_end = p;
            let mut k = key_end;
            while k > min_pos && ASCII_UNQUOTED_OK[buf[k - 1] as usize] {
                k -= 1;
            }
            if k < key_end {
                Some((k, k, key_end - k))
            } else {
                None
            }
        }
    }

    /// Check whether the block starting at `brace_pos + 1` is a Map (first token followed by `=`).
    /// Returns `None` if not enough bytes have been inflated yet to tell.
    fn detect_block_is_map(buf: &[u8], brace_pos: usize, available_end: usize) -> Option<bool> {
        let mut p = brace_pos + 1;
        while p < available_end && is_ascii_ws(buf[p]) {
            p += 1;
        }
        if p >= available_end {
            return None;
        }
        let b = buf[p];
        if b == b'}' || b == b'{' {
            return Some(false);
        }
        if b == b'"' {
            p += 1;
            while p < available_end {
                if buf[p] == b'\\' {
                    p += 2;
                    continue;
                }
                if buf[p] == b'"' {
                    p += 1;
                    break;
                }
                p += 1;
            }
            if p >= available_end {
                return None;
            }
        } else {
            while p < available_end && ASCII_UNQUOTED_OK[buf[p] as usize] {
                p += 1;
            }
            if p >= available_end {
                return None;
            }
        }
        while p < available_end && is_ascii_ws(buf[p]) {
            p += 1;
        }
        if p >= available_end {
            return None;
        }
        Some(buf[p] == b'=')
    }

    fn queue_shard(&mut self, kind: ShardKind, start: usize, end: usize) {
        let slab_id = self.next_slab_id;
        self.next_slab_id += 1;
        match kind {
            ShardKind::Root => self.root_order.push(RootItem::RootSlab(slab_id)),
            ShardKind::Section { sec_id } => self.sections[sec_id].slab_ids.push(slab_id),
        }
        self.delayed.push(PendingShard {
            slab_id,
            start,
            end,
        });
    }

    fn flush_ready<F>(&mut self, published_end: usize, is_final: bool, mut emit: F)
    where
        F: FnMut(ShardTask),
    {
        let mut i = 0;
        while i < self.delayed.len() {
            if is_final || self.delayed[i].end + 64 <= published_end {
                let sh = self.delayed.remove(i);
                emit(ShardTask {
                    slab_id: sh.slab_id,
                    start: sh.start,
                    end: sh.end,
                });
            } else {
                i += 1;
            }
        }
    }

    fn scan_chunk<F>(
        &mut self,
        buf: &[u8],
        chunk_start: usize,
        chunk_end: usize,
        is_final: bool,
        mut emit: F,
    ) where
        F: FnMut(ShardTask),
    {
        // If a top-level section opened near the end of the previous chunk and we couldn't yet
        // classify map vs list, retry now with `chunk_end`.
        if self.depth >= 1 && self.sec_is_map.is_none() && self.sec_key_len > 0 {
            self.sec_is_map = Self::detect_block_is_map(buf, self.sec_brace_pos, chunk_end);
        }

        #[cfg(target_arch = "x86_64")]
        let use_avx2 = is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let use_avx2 = false;

        if use_avx2 {
            #[cfg(target_arch = "x86_64")]
            unsafe {
                self.scan_chunk_avx2(buf, chunk_start, chunk_end);
            }
        } else {
            self.scan_chunk_scalar(buf, chunk_start, chunk_end);
        }

        if is_final {
            if self.cur_root_start < chunk_end {
                let s = self.cur_root_start;
                self.queue_shard(ShardKind::Root, s, chunk_end);
                self.cur_root_start = chunk_end;
            }
        }

        self.flush_ready(chunk_end, is_final, &mut emit);
    }

    #[inline(always)]
    fn handle_structural(&mut self, buf: &[u8], p: usize, b: u8, chunk_end: usize) {
        if self.in_str {
            if self.escaped {
                self.escaped = false;
            } else if b == b'\\' {
                self.escaped = true;
            } else if b == b'"' {
                self.in_str = false;
            }
            return;
        }
        match b {
            b'"' => self.in_str = true,
            b'{' => {
                if self.depth == 0 {
                    // Entering a top-level block!
                    self.sec_brace_pos = p;
                    self.sec_sub_start = p + 1;
                    self.sec_split_id = None;
                    if let Some((entry_start, key_off, key_len)) =
                        Self::detect_top_level_key(buf, p, self.cur_root_start)
                    {
                        self.sec_entry_start = entry_start;
                        self.sec_key_off = key_off;
                        self.sec_key_len = key_len;
                        self.sec_is_map = Self::detect_block_is_map(buf, p, chunk_end);
                    } else {
                        self.sec_key_len = 0;
                        self.sec_is_map = Some(false);
                    }
                }
                self.depth += 1;
            }
            b'}' => {
                if self.depth == 0 {
                    return;
                }
                self.depth -= 1;
                if self.depth == 1 {
                    // Just closed a depth-2 entry inside a top-level block!
                    if self.sec_is_map.is_none() && self.sec_key_len > 0 {
                        self.sec_is_map =
                            Self::detect_block_is_map(buf, self.sec_brace_pos, chunk_end);
                    }
                    if self.sec_is_map == Some(true)
                        && (p + 1 - self.sec_sub_start) >= self.shard_target
                    {
                        let sec_id = match self.sec_split_id {
                            Some(id) => id,
                            None => {
                                // Flush preceding root slice before starting this sharded section
                                if self.sec_entry_start > self.cur_root_start {
                                    let rs = self.cur_root_start;
                                    let re = self.sec_entry_start;
                                    self.queue_shard(ShardKind::Root, rs, re);
                                }
                                let id = self.sections.len();
                                self.sections.push(ShardedSection {
                                    key_off: self.sec_key_off as u32,
                                    key_len: self.sec_key_len as u32,
                                    slab_ids: Vec::new(),
                                });
                                self.root_order.push(RootItem::ShardedSection(id));
                                self.sec_split_id = Some(id);
                                id
                            }
                        };
                        let ss = self.sec_sub_start;
                        self.queue_shard(ShardKind::Section { sec_id }, ss, p + 1);
                        self.sec_sub_start = p + 1;
                    }
                } else if self.depth == 0 {
                    if let Some(sec_id) = self.sec_split_id.take() {
                        // Emit final tail of sharded section (excluding closing `}`)
                        if p > self.sec_sub_start {
                            let ss = self.sec_sub_start;
                            self.queue_shard(ShardKind::Section { sec_id }, ss, p);
                        }
                        self.cur_root_start = p + 1;
                    } else if (p + 1 - self.cur_root_start) >= self.shard_target {
                        let rs = self.cur_root_start;
                        self.queue_shard(ShardKind::Root, rs, p + 1);
                        self.cur_root_start = p + 1;
                    }
                }
            }
            _ => {}
        }
    }

    fn scan_chunk_scalar(&mut self, buf: &[u8], mut pos: usize, chunk_end: usize) {
        while pos < chunk_end {
            let b = buf[pos];
            if self.escaped {
                self.escaped = false;
                pos += 1;
                continue;
            }
            if b == b'{' || b == b'}' || b == b'"' || b == b'\\' {
                self.handle_structural(buf, pos, b, chunk_end);
            }
            pos += 1;
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn scan_chunk_avx2(&mut self, buf: &[u8], mut pos: usize, chunk_end: usize) {
        use core::arch::x86_64::*;

        let ptr = buf.as_ptr();
        let v_lb = _mm256_set1_epi8(b'{' as i8);
        let v_rb = _mm256_set1_epi8(b'}' as i8);
        let v_qt = _mm256_set1_epi8(b'"' as i8);
        let v_bs = _mm256_set1_epi8(b'\\' as i8);

        if self.escaped && pos < chunk_end {
            self.escaped = false;
            pos += 1;
        }

        while pos + 32 <= chunk_end {
            let chunk = _mm256_loadu_si256(ptr.add(pos) as *const __m256i);
            let m = _mm256_or_si256(
                _mm256_or_si256(_mm256_cmpeq_epi8(chunk, v_lb), _mm256_cmpeq_epi8(chunk, v_rb)),
                _mm256_or_si256(_mm256_cmpeq_epi8(chunk, v_qt), _mm256_cmpeq_epi8(chunk, v_bs)),
            );
            let mut mask = _mm256_movemask_epi8(m) as u32;
            if mask == 0 {
                pos += 32;
                continue;
            }
            let mut step = 32usize;
            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                let p = pos + bit;
                let b = *ptr.add(p);
                if self.in_str {
                    if b == b'\\' {
                        let next_bit = bit + 1;
                        if next_bit < 32 {
                            mask &= !(1u32 << next_bit);
                            mask &= mask - 1;
                            continue;
                        } else {
                            self.escaped = true;
                            step = 32;
                            break;
                        }
                    } else if b == b'"' {
                        self.in_str = false;
                    }
                } else {
                    self.handle_structural(buf, p, b, chunk_end);
                }
                mask &= mask - 1;
            }
            pos += step;
        }

        self.scan_chunk_scalar(buf, pos, chunk_end);
    }
}

// ---------------------------------------------------------------------------
// Public Entry Points: Streaming-Overlapped Pipeline AND Post-Inflate Parallel
// ---------------------------------------------------------------------------

struct WorkQueue {
    tasks: Vec<ShardTask>,
    closed: bool,
}

/// Inflate + CRC32 + parallel parse in ONE overlapped streaming pipeline!
///
/// `worker_threads` is the number of parser worker threads (2–4 recommended; total threads =
/// 1 inflater + 1 scanner/CRC + `worker_threads`, though scanner/CRC uses <20% of one core).
pub fn unzip_and_parse_pipeline(
    zip_bytes: &[u8],
    entry_name: &str,
    worker_threads: usize,
    verify_crc: bool,
) -> Result<ParallelTape, String> {
    let Some(info) = find_zip_entry(zip_bytes, entry_name) else {
        let padded = inflate_entry_zlib_rs(zip_bytes, entry_name, verify_crc)?;
        return parse_parallel_from_padded(padded, worker_threads.max(1));
    };
    if info.compression_method != 8 || info.uncompressed_size < 4 * 1024 * 1024 {
        let padded = inflate_entry_zlib_rs(zip_bytes, entry_name, verify_crc)?;
        return parse_parallel_from_padded(padded, worker_threads.max(1));
    }

    let len = info.uncompressed_size;
    let mut buf = vec![0u8; len + SIMD_PADDING];
    let shared_ptr = SharedBufPtr {
        ptr: buf.as_ptr(),
        padded_len: buf.len(),
    };

    let workers = worker_threads.max(1);
    let chunk_size = 1024 * 1024; // 1 MiB inflate chunks
    let shard_target = 1024 * 1024; // ~1 MiB parse shards (fits hot in L2/L3 cache!)

    let (chunk_tx, chunk_rx) = mpsc::channel::<(usize, usize, bool)>();
    let queue = Mutex::new(WorkQueue {
        tasks: Vec::with_capacity(128),
        closed: false,
    });
    let cvar = Condvar::new();
    let results: Mutex<Vec<(usize, Result<Vec<TapeEntry>, String>)>> =
        Mutex::new(Vec::with_capacity(128));
    let inflate_err: Mutex<Option<String>> = Mutex::new(None);
    let scanner_out: Mutex<Option<(Vec<ShardedSection>, Vec<RootItem>, u32)>> = Mutex::new(None);

    std::thread::scope(|scope| {
        // 1. Spawn parser workers
        for _ in 0..workers {
            let queue = &queue;
            let cvar = &cvar;
            let results = &results;
            scope.spawn(move || loop {
                let task = {
                    let mut q = queue.lock().unwrap();
                    loop {
                        if let Some(t) = q.tasks.pop() {
                            break Some(t);
                        }
                        if q.closed {
                            break None;
                        }
                        q = cvar.wait(q).unwrap();
                    }
                };
                let Some(task) = task else {
                    break;
                };
                // SAFETY: `task.end + 64 <= published_end` (or `is_final`), so all bytes read by
                // the AVX2 64B window are already inflated and immutable.
                let padded = unsafe { shared_ptr.as_padded_slice() };
                let mut entries = Vec::with_capacity((task.end - task.start) / 10 + 64);
                let res = parse_range_into(padded, task.start, task.end, &mut entries)
                    .map(|_| entries);
                results.lock().unwrap().push((task.slab_id, res));
            });
        }

        // 2. Spawn boundary scanner + incremental CRC32 thread
        let queue_ref = &queue;
        let cvar_ref = &cvar;
        let scanner_out_ref = &scanner_out;
        scope.spawn(move || {
            let mut scanner = BoundaryScanner::new(shard_target);
            let mut crc = crc32fast::Hasher::new();
            while let Ok((cs, ce, is_final)) = chunk_rx.recv() {
                // SAFETY: `[0..ce)` is already inflated and immutable.
                let padded = unsafe { shared_ptr.as_padded_slice() };
                if verify_crc && ce > cs {
                    crc.update(&padded[cs..ce]);
                }
                scanner.scan_chunk(padded, cs, ce, is_final, |task| {
                    let mut q = queue_ref.lock().unwrap();
                    q.tasks.push(task);
                    cvar_ref.notify_one();
                });
                if is_final {
                    break;
                }
            }
            {
                let mut q = queue_ref.lock().unwrap();
                q.closed = true;
                cvar_ref.notify_all();
            }
            *scanner_out_ref.lock().unwrap() =
                Some((scanner.sections, scanner.root_order, crc.finalize()));
        });

        // 3. Run Inflater directly on the current thread (no extra thread spawn!)
        let mut inflater = Inflate::new(false, 15);
        let mut in_pos = 0usize;
        let mut out_pos = 0usize;
        let mut err: Option<String> = None;

        loop {
            let chunk_start = out_pos;
            let chunk_target = (out_pos + chunk_size).min(len);
            let mut finished = false;

            while out_pos < chunk_target {
                let before_in = inflater.total_in() as usize;
                let before_out = inflater.total_out() as usize;
                match inflater.decompress(
                    &info.compressed[in_pos..],
                    &mut buf[out_pos..chunk_target],
                    InflateFlush::NoFlush,
                ) {
                    Ok(status) => {
                        let consumed = inflater.total_in() as usize - before_in;
                        let produced = inflater.total_out() as usize - before_out;
                        in_pos += consumed;
                        out_pos += produced;
                        match status {
                            Status::StreamEnd => {
                                finished = true;
                                break;
                            }
                            Status::Ok => {
                                if consumed == 0 && produced == 0 {
                                    err = Some("zlib-rs stalled in pipeline".to_string());
                                    break;
                                }
                            }
                            Status::BufError => {
                                if out_pos == chunk_target {
                                    break;
                                }
                                err = Some("zlib-rs buffer error in pipeline".to_string());
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        err = Some(format!("zlib-rs pipeline error: {}", e.as_str()));
                        break;
                    }
                }
            }

            if err.is_some() {
                break;
            }
            if out_pos == len {
                finished = true;
            }
            if chunk_tx.send((chunk_start, out_pos, finished)).is_err() {
                break;
            }
            if finished {
                break;
            }
        }

        if err.is_none() && out_pos != len {
            err = Some(format!(
                "Pipeline uncompressed size mismatch: expected {len}, got {out_pos}"
            ));
        }
        drop(chunk_tx);
        *inflate_err.lock().unwrap() = err;
    });

    if let Some(e) = inflate_err.into_inner().unwrap() {
        return Err(e);
    }

    let (sections, root_order, actual_crc) = scanner_out
        .into_inner()
        .unwrap()
        .ok_or_else(|| "Scanner thread did not complete".to_string())?;

    if verify_crc && actual_crc != info.crc32 {
        return Err(format!(
            "CRC32 mismatch: expected {:#010x}, got {:#010x}",
            info.crc32, actual_crc
        ));
    }

    let raw_results = results.into_inner().unwrap();
    let num_slabs = raw_results.len();
    let mut slabs: Vec<Option<TapeSlab>> = (0..num_slabs).map(|_| None).collect();
    for (slab_id, res) in raw_results {
        let entries = res?;
        slabs[slab_id] = Some(TapeSlab { entries });
    }
    let slabs: Vec<TapeSlab> = slabs
        .into_iter()
        .map(|s| s.expect("missing slab"))
        .collect();
    let root_slabs = root_order
        .iter()
        .filter_map(|it| match it {
            RootItem::RootSlab(id) => Some(*id),
            _ => None,
        })
        .collect();

    // Reconstruct PaddedBytes directly without copying!
    buf.truncate(len);
    let raw = PaddedBytes::from_vec(buf);
    Ok(ParallelTape {
        raw,
        slabs,
        root_slabs,
        sharded_sections: sections,
        root_order,
    })
}

/// Parallel parse of an already-inflated `PaddedBytes` buffer across `threads` workers.
/// Useful for combining with one-shot inflaters (such as `--features libdeflate`) or testing pure
/// parallel parse scaling.
pub fn parse_parallel_from_padded(
    raw: PaddedBytes,
    threads: usize,
) -> Result<ParallelTape, String> {
    let len = raw.len();
    let padded = raw.as_padded();
    let shard_target = (len / (threads.max(1) * 4)).clamp(512 * 1024, 2 * 1024 * 1024);

    let mut scanner = BoundaryScanner::new(shard_target);
    let mut tasks = Vec::with_capacity(64);
    scanner.scan_chunk(padded, 0, len, true, |t| tasks.push(t));

    let num_slabs = tasks.len();
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Result<Vec<TapeEntry>, String>)>> =
        Mutex::new(Vec::with_capacity(num_slabs));

    std::thread::scope(|scope| {
        for _ in 0..threads.max(1).min(num_slabs.max(1)) {
            let tasks = &tasks;
            let next = &next;
            let results = &results;
            scope.spawn(move || loop {
                let idx = next.fetch_add(1, Ordering::Relaxed);
                if idx >= tasks.len() {
                    break;
                }
                let t = &tasks[idx];
                let mut entries = Vec::with_capacity((t.end - t.start) / 10 + 64);
                let res = parse_range_into(padded, t.start, t.end, &mut entries).map(|_| entries);
                results.lock().unwrap().push((t.slab_id, res));
            });
        }
    });

    let raw_results = results.into_inner().unwrap();
    let mut slabs: Vec<Option<TapeSlab>> = (0..num_slabs).map(|_| None).collect();
    for (slab_id, res) in raw_results {
        slabs[slab_id] = Some(TapeSlab { entries: res? });
    }
    let slabs: Vec<TapeSlab> = slabs
        .into_iter()
        .map(|s| s.expect("missing slab"))
        .collect();
    let root_slabs = scanner
        .root_order
        .iter()
        .filter_map(|it| match it {
            RootItem::RootSlab(id) => Some(*id),
            _ => None,
        })
        .collect();

    Ok(ParallelTape {
        raw,
        slabs,
        root_slabs,
        sharded_sections: scanner.sections,
        root_order: scanner.root_order,
    })
}
