use delaunator::{triangulate, Point, EMPTY};
use rustc_hash::FxHashMap;
use serde::Serialize;

pub const OUTSIDE: i32 = -1;

#[derive(Debug, Clone, Serialize)]
pub struct GalaxyPayload {
    pub names: Vec<String>,
    pub sysids: Vec<i64>,
    pub xy: Vec<f64>,
    pub verts: Vec<f64>,
    pub terr: Vec<Vec<usize>>,
    pub ridges: Vec<i64>,
    pub lanes: Vec<usize>,
    pub own: Vec<Vec<Option<i64>>>,
    pub cur: Vec<Option<i64>>,
    pub countries: FxHashMap<String, (String, [u8; 3], i64)>,
}

pub struct RawSystem {
    pub system_id: i64,
    pub system_id_in_game: i64,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub owner_country_id: Option<i64>,
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round1_key(x: f64, y: f64) -> (i64, i64) {
    ((x * 10.0).round() as i64, (y * 10.0).round() as i64)
}

fn circumcenter(a: &Point, b: &Point, c: &Point) -> Option<(f64, f64)> {
    let ax = b.x - a.x;
    let ay = b.y - a.y;
    let bx = c.x - a.x;
    let by = c.y - a.y;
    let d = 2.0 * (ax * by - ay * bx);
    if d.abs() < 1e-12 {
        return None;
    }
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let ux = (by * a2 - ay * b2) / d;
    let uy = (ax * b2 - bx * a2) / d;
    Some((a.x + ux, a.y + uy))
}

pub struct VoronoiResult {
    pub verts: Vec<f64>,
    pub terr: Vec<Vec<usize>>,
    pub ridges: Vec<i64>,
}

/// Pure-Rust Voronoi territory polygons and border ridges matching `GalaxyMapData._prepare_system_shapes`
/// and `galaxy_payload.build_payload`, with dead `(-1, -1)` ridges omitted.
pub fn build_voronoi(coords: &[(f64, f64)]) -> VoronoiResult {
    let n = coords.len();
    if n == 0 {
        return VoronoiResult {
            verts: Vec::new(),
            terr: Vec::new(),
            ridges: Vec::new(),
        };
    }

    let mut min_r = f64::INFINITY;
    let mut max_r = f64::NEG_INFINITY;
    let mut points: Vec<Point> = Vec::with_capacity(n + 64);
    for &(x, y) in coords {
        let r = (x * x + y * y).sqrt();
        if r < min_r {
            min_r = r;
        }
        if r > max_r {
            max_r = r;
        }
        points.push(Point { x, y });
    }
    if max_r == 0.0 {
        max_r = 100.0;
    }

    // Add 32 outer and 32 inner artificial boundary points (matching numpy.linspace(0, 2*pi, 32))
    let outer = 1.1 * max_r;
    let inner = 0.8 * min_r;
    for i in 0..31 {
        let angle = 2.0 * std::f64::consts::PI * (i as f64) / 31.0;
        let (s, c) = angle.sin_cos();
        points.push(Point { x: outer * s, y: outer * c });
    }
    if inner > 1.0 {
        for i in 0..31 {
            let angle = 2.0 * std::f64::consts::PI * (i as f64) / 31.0;
            let (s, c) = angle.sin_cos();
            points.push(Point { x: inner * s, y: inner * c });
        }
    }

    let tri = triangulate(&points);
    let num_tris = tri.triangles.len() / 3;
    let mut centers: Vec<Option<(f64, f64)>> = Vec::with_capacity(num_tris);
    for t in 0..num_tris {
        let a = &points[tri.triangles[3 * t]];
        let b = &points[tri.triangles[3 * t + 1]];
        let c = &points[tri.triangles[3 * t + 2]];
        centers.push(circumcenter(a, b, c));
    }

    // Map each point index to one incoming halfedge pointing TO it (so triangle corners around point)
    let mut incident: Vec<Vec<usize>> = vec![Vec::new(); n];
    for t in 0..num_tris {
        for corner in 0..3 {
            let p = tri.triangles[3 * t + corner];
            if p < n {
                incident[p].push(t);
            }
        }
    }

    let mut vert_ids: FxHashMap<(i64, i64), usize> = FxHashMap::default();
    let mut verts: Vec<f64> = Vec::new();
    let mut get_vert = |x: f64, y: f64| -> usize {
        let key = round1_key(x, y);
        if let Some(&id) = vert_ids.get(&key) {
            return id;
        }
        let id = verts.len() / 2;
        verts.push(round1(x));
        verts.push(round1(y));
        vert_ids.insert(key, id);
        id
    };

    let lo_r = 0.5 * min_r;
    let hi_r = 1.5 * max_r;
    let mut terr: Vec<Vec<usize>> = Vec::with_capacity(n);
    for i in 0..n {
        let (px, py) = coords[i];
        let mut poly_pts: Vec<(f64, f64, f64)> = Vec::new();
        for &t in &incident[i] {
            if let Some((cx, cy)) = centers[t] {
                let r = (cx * cx + cy * cy).sqrt();
                if r >= lo_r && r <= hi_r {
                    let ang = (cy - py).atan2(cx - px);
                    poly_pts.push((ang, cx, cy));
                }
            }
        }
        poly_pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut poly = Vec::with_capacity(poly_pts.len());
        for (_, cx, cy) in poly_pts {
            let vid = get_vert(cx, cy);
            if poly.last() != Some(&vid) {
                poly.push(vid);
            }
        }
        if poly.len() > 1 && poly.first() == poly.last() {
            poly.pop();
        }
        terr.push(poly);
    }

    // Build dual Voronoi border ridges from shared interior Delaunay edges.
    let mut ridges: Vec<i64> = Vec::new();
    for e in 0..tri.triangles.len() {
        let opp = tri.halfedges[e];
        if opp == EMPTY || e > opp {
            continue;
        }
        let p = tri.triangles[e];
        let q = tri.triangles[next_halfedge(e)];
        let side_a = if p < n { p as i32 } else { OUTSIDE };
        let side_b = if q < n { q as i32 } else { OUTSIDE };
        // Skip dead outer-outer ridges (owner(-1) === owner(-1) always)
        if side_a == OUTSIDE && side_b == OUTSIDE {
            continue;
        }
        let t1 = e / 3;
        let t2 = opp / 3;
        let (Some((x1, y1)), Some((x2, y2))) = (centers[t1], centers[t2]) else {
            continue;
        };
        let a1 = get_vert(x1, y1);
        let a2 = get_vert(x2, y2);
        if a1 == a2 {
            continue;
        }
        let (lo, hi) = if side_a <= side_b {
            (side_a, side_b)
        } else {
            (side_b, side_a)
        };
        ridges.push(lo as i64);
        ridges.push(hi as i64);
        ridges.push(a1 as i64);
        ridges.push(a2 as i64);
    }

    VoronoiResult { verts, terr, ridges }
}

#[inline]
fn next_halfedge(e: usize) -> usize {
    if e % 3 == 2 {
        e - 2
    } else {
        e + 1
    }
}

/// Pure-Rust port of `galaxy_payload.resolve_owner` (matching `System.get_owner_country_at`).
#[cfg(test)]
pub fn resolve_owner(own: &[Option<i64>], current: Option<i64>, t: i64) -> Option<i64> {
    if own.is_empty() && current.is_none() {
        return None;
    }
    let mut j = 0;
    while j + 2 < own.len() {
        let raw_start = own[j];
        let raw_end = own[j + 1];
        let key = own[j + 2];
        let start = raw_start.filter(|&v| v != 0).unwrap_or(i64::MIN);
        let end = raw_end.filter(|&v| v != 0).unwrap_or(i64::MAX);
        if start <= t && t <= end {
            return key;
        }
        if let Some(rs) = raw_start {
            if rs > t {
                return None;
            }
        }
        j += 3;
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voronoi_produces_valid_polygons_and_ridges_without_dead_outer_edges() {
        let mut coords = Vec::new();
        for i in 0..14 {
            let angle = 2.0 * std::f64::consts::PI * (i as f64) / 14.0;
            let r = 100.0 + 30.0 * ((i % 3) as f64);
            coords.push((-r * angle.cos(), -r * angle.sin()));
        }
        let v = build_voronoi(&coords);
        let n_verts = v.verts.len() / 2;
        assert_eq!(v.terr.len(), 14);
        assert!(v.terr.iter().all(|p| p.len() >= 3));
        assert!(v.terr.iter().flatten().all(|&vid| vid < n_verts));
        assert!(!v.ridges.is_empty());
        assert_eq!(v.ridges.len() % 4, 0);
        for chunk in v.ridges.chunks_exact(4) {
            let (a, b, v1, v2) = (chunk[0], chunk[1], chunk[2], chunk[3]);
            assert!(!(a == -1 && b == -1), "must skip dead outer-outer ridges");
            assert!(a >= -1 && a < 14 && b >= -1 && b < 14);
            assert!(v1 != v2);
            assert!((v1 as usize) < n_verts && (v2 as usize) < n_verts);
        }
        assert!(v.ridges.chunks_exact(4).any(|c| c[0] == -1 || c[1] == -1));
    }

    #[test]
    fn resolve_owner_matches_quirks() {
        // open start 0..150 -> 7, gap 151..299 -> None, 300..350 -> 8, fallback -> 9
        let own = vec![
            Some(0), Some(150), Some(7),
            Some(300), Some(350), Some(8),
        ];
        assert_eq!(resolve_owner(&own, Some(9), 0), Some(7));
        assert_eq!(resolve_owner(&own, Some(9), 150), Some(7));
        assert_eq!(resolve_owner(&own, Some(9), 200), None);
        assert_eq!(resolve_owner(&own, Some(9), 310), Some(8));
        assert_eq!(resolve_owner(&own, Some(9), 400), Some(9));
        // open end 0
        let open_end = vec![Some(100), Some(0), Some(7)];
        assert_eq!(resolve_owner(&open_end, Some(9), 50), None);
        assert_eq!(resolve_owner(&open_end, Some(9), 999), Some(7));
        // empty history uses current
        assert_eq!(resolve_owner(&[], Some(7), 10), Some(7));
        assert_eq!(resolve_owner(&[], None, 10), None);
    }

    #[test]
    fn empty_galaxy_returns_empty_voronoi() {
        let v = build_voronoi(&[]);
        assert!(v.verts.is_empty());
        assert!(v.terr.is_empty());
        assert!(v.ridges.is_empty());
    }
}
