//! Unified read-only navigation trait (`Doc`) implemented over both the reference `nom` tree
//! and our zero-copy `Tape` (and later `ParallelTape`), allowing extraction workloads to run
//! identically across representations.

use rustc_hash::FxHashMap;

use crate::parser::Value;
use crate::scalar::parse_i64_ascii;
use crate::tape::{Tag, TapeView};

/// Lightweight handle-based document interface.
pub trait Doc<'a>: Copy {
    type Node: Copy;

    fn root(self) -> Self::Node;

    fn is_map(self, node: Self::Node) -> bool;
    fn is_list(self, node: Self::Node) -> bool;

    fn get(self, map: Self::Node, key: &str) -> Option<Self::Node>;

    fn as_i64(self, node: Self::Node) -> Option<i64>;
    fn as_f64(self, node: Self::Node) -> Option<f64>;
    fn as_str(self, node: Self::Node) -> Option<&'a str>;

    fn for_each_entry<F>(self, map: Self::Node, f: F)
    where
        F: FnMut(&'a str, Self::Node);

    fn for_each_item<F>(self, list: Self::Node, f: F)
    where
        F: FnMut(Self::Node);

    /// Iterate all values associated with `key` in `map`, transparently handling both
    /// `key = { v1 v2 }` lists and repeated keys `key = v1 key = v2` or single `key = v1`.
    fn for_each_value<F>(self, map: Self::Node, key: &str, f: F)
    where
        F: FnMut(Self::Node);
}

// ---------------------------------------------------------------------------
// Implementation for `nom` (`parser::Value`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct NomDoc<'a> {
    root: &'a Value<'a>,
}

impl<'a> NomDoc<'a> {
    pub fn new(root: &'a Value<'a>) -> Self {
        Self { root }
    }
}

impl<'a> Doc<'a> for NomDoc<'a> {
    type Node = &'a Value<'a>;

    #[inline]
    fn root(self) -> Self::Node {
        self.root
    }

    #[inline]
    fn is_map(self, node: Self::Node) -> bool {
        matches!(node, Value::Map(_))
    }

    #[inline]
    fn is_list(self, node: Self::Node) -> bool {
        matches!(node, Value::List(_))
    }

    #[inline]
    fn get(self, map: Self::Node, key: &str) -> Option<Self::Node> {
        match map {
            Value::Map(hm) => hm.get(key),
            _ => None,
        }
    }

    #[inline]
    fn as_i64(self, node: Self::Node) -> Option<i64> {
        match node {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    #[inline]
    fn as_f64(self, node: Self::Node) -> Option<f64> {
        match node {
            Value::Float(f) => Some(*f),
            Value::Int(i) => Some(*i as f64),
            _ => None,
        }
    }

    #[inline]
    fn as_str(self, node: Self::Node) -> Option<&'a str> {
        match node {
            Value::Str(s) => Some(*s),
            _ => None,
        }
    }

    #[inline]
    fn for_each_entry<F>(self, map: Self::Node, mut f: F)
    where
        F: FnMut(&'a str, Self::Node),
    {
        if let Value::Map(hm) = map {
            for (k, v) in hm {
                f(*k, v);
            }
        }
    }

    #[inline]
    fn for_each_item<F>(self, list: Self::Node, mut f: F)
    where
        F: FnMut(Self::Node),
    {
        if let Value::List(vec) = list {
            for item in vec {
                f(item);
            }
        }
    }

    #[inline]
    fn for_each_value<F>(self, map: Self::Node, key: &str, mut f: F)
    where
        F: FnMut(Self::Node),
    {
        if let Value::Map(hm) = map {
            if let Some(v) = hm.get(key) {
                match v {
                    Value::List(vec) => {
                        for item in vec {
                            f(item);
                        }
                    }
                    other => f(other),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Implementation for `TapeView`
// ---------------------------------------------------------------------------

impl<'a> Doc<'a> for TapeView<'a> {
    type Node = usize;

    #[inline(always)]
    fn root(self) -> Self::Node {
        0
    }

    #[inline(always)]
    fn is_map(self, node: Self::Node) -> bool {
        self.entry(node).tag() == Tag::MapOpen
    }

    #[inline(always)]
    fn is_list(self, node: Self::Node) -> bool {
        self.entry(node).tag() == Tag::ListOpen
    }

    #[inline]
    fn get(self, map: Self::Node, key: &str) -> Option<Self::Node> {
        self.map_get(map, key.as_bytes())
    }

    #[inline]
    fn as_i64(self, node: Self::Node) -> Option<i64> {
        TapeView::as_i64(&self, node)
    }

    #[inline]
    fn as_f64(self, node: Self::Node) -> Option<f64> {
        TapeView::as_f64(&self, node)
    }

    #[inline]
    fn as_str(self, node: Self::Node) -> Option<&'a str> {
        TapeView::as_str(&self, node)
    }

    #[inline]
    fn for_each_entry<F>(self, map: Self::Node, mut f: F)
    where
        F: FnMut(&'a str, Self::Node),
    {
        let open = self.entry(map);
        if open.tag() != Tag::MapOpen {
            return;
        }
        let end = open.end_idx();
        let mut cur = map + 1;
        while cur < end {
            let ke = self.entry(cur);
            let val_idx = cur + 1;
            cur = self.next_after(val_idx);
            f(self.str_of(ke), val_idx);
        }
    }

    #[inline]
    fn for_each_item<F>(self, list: Self::Node, mut f: F)
    where
        F: FnMut(Self::Node),
    {
        for item in self.list_iter(list) {
            f(item);
        }
    }

    #[inline]
    fn for_each_value<F>(self, map: Self::Node, key: &str, f: F)
    where
        F: FnMut(Self::Node),
    {
        self.for_each_key_value(map, key.as_bytes(), f);
    }
}

/// Build an on-demand `FxHashMap<i64, N>` index for a large integer-keyed table (such as
/// `ships`, `fleet`, `starbase_mgr.starbases`, `ship_design`, `colony`, `districts`, `zones`,
/// `buildings`), turning O(N) tape scans into O(1) joins.
pub fn build_id_index<'a, D: Doc<'a>>(doc: D, map: D::Node) -> FxHashMap<i64, D::Node> {
    let mut index = FxHashMap::default();
    doc.for_each_entry(map, |k, v| {
        if let Some(id) = parse_i64_ascii(k.as_bytes()) {
            index.insert(id, v);
        }
    });
    index
}
