//! Pure-Rust Voronoi territory polygons and border ridges via `delaunator`.
//!
//! Replaces `scipy.spatial.Voronoi` for both `/galaxy/<game>/map.json` and the timelapse exporter,
//! allowing `scipy` and eager `numpy` startup imports to be dropped.

use delaunator::{triangulate, Point, EMPTY};
use rustc_hash::FxHashMap;

pub const OUTSIDE: i32 = -1;

pub struct VoronoiResult {
    pub verts: Vec<f64>,
    pub terr: Vec<Vec<usize>>,
    pub ridges: Vec<i32>,
}

#[inline]
pub fn round1(v: f64) -> f64 {
    let r = (v * 10.0).round_ties_even() / 10.0;
    if r == 0.0 {
        0.0
    } else {
        r
    }
}

#[inline]
fn round1_key(x: f64, y: f64) -> (i64, i64) {
    (
        (x * 10.0).round_ties_even() as i64,
        (y * 10.0).round_ties_even() as i64,
    )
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
    let cx = a.x + ux;
    let cy = a.y + uy;
    if cx.is_finite() && cy.is_finite() {
        Some((cx, cy))
    } else {
        None
    }
}

#[inline]
fn next_halfedge(e: usize) -> usize {
    if e % 3 == 2 {
        e - 2
    } else {
        e + 1
    }
}

/// Compute Voronoi territory polygons and border ridges for galaxy coordinates.
///
/// Mirrors `GalaxyMapData._prepare_system_shapes` and `galaxy_payload.build_payload`, omitting
/// dead `(-1, -1)` outer-outer ridges and collapsed zero-length ridges.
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
    let mut points: Vec<Point> = Vec::with_capacity(n + 62);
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
    if max_r <= 0.0 || !max_r.is_finite() {
        max_r = 100.0;
    }
    if !min_r.is_finite() {
        min_r = 0.0;
    }

    // 31 unique outer and 31 unique inner boundary points (matching linspace(0, 2*pi, 32) without duplicate endpoint).
    let outer = 1.1 * max_r;
    let inner = 0.8 * min_r;
    for i in 0..31 {
        let angle = 2.0 * std::f64::consts::PI * (i as f64) / 31.0;
        let (s, c) = angle.sin_cos();
        points.push(Point {
            x: outer * s,
            y: outer * c,
        });
    }
    if inner > 1.0 {
        for i in 0..31 {
            let angle = 2.0 * std::f64::consts::PI * (i as f64) / 31.0;
            let (s, c) = angle.sin_cos();
            points.push(Point {
                x: inner * s,
                y: inner * c,
            });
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
    for (i, &(px, py)) in coords.iter().enumerate() {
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

    let mut ridges: Vec<i32> = Vec::new();
    for e in 0..tri.triangles.len() {
        let opp = tri.halfedges[e];
        if opp == EMPTY || e > opp {
            continue;
        }
        let p = tri.triangles[e];
        let q = tri.triangles[next_halfedge(e)];
        let side_a = if p < n { p as i32 } else { OUTSIDE };
        let side_b = if q < n { q as i32 } else { OUTSIDE };
        // Skip dead outer-outer ridges (owner(-1) == owner(-1) always).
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
        ridges.push(lo);
        ridges.push(hi);
        ridges.push(a1 as i32);
        ridges.push(a2 as i32);
    }

    VoronoiResult {
        verts,
        terr,
        ridges,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voronoi_produces_valid_polygons_and_no_dead_ridges() {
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
            assert!(!(a == OUTSIDE && b == OUTSIDE));
            assert!(a >= OUTSIDE && a < 14 && b >= OUTSIDE && b < 14);
            assert_ne!(v1, v2);
            assert!((v1 as usize) < n_verts && (v2 as usize) < n_verts);
        }
        assert!(v
            .ridges
            .chunks_exact(4)
            .any(|c| c[0] == OUTSIDE || c[1] == OUTSIDE));
    }

    #[test]
    fn voronoi_handles_empty_single_and_origin_points() {
        let empty = build_voronoi(&[]);
        assert!(empty.verts.is_empty() && empty.terr.is_empty() && empty.ridges.is_empty());

        let one = build_voronoi(&[(0.0, 0.0)]);
        assert_eq!(one.terr.len(), 1);
        assert!(one.terr[0].len() >= 3);

        let three = build_voronoi(&[(10.0, 0.0), (-10.0, 5.0), (0.0, -12.0)]);
        assert_eq!(three.terr.len(), 3);
        assert!(three.terr.iter().all(|p| p.len() >= 3));
    }
}
