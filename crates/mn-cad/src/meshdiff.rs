//! Visual-diff support for meshes: numeric summary of two versions and the
//! "changed regions" (triangles that exist in only one of them).

use crate::mesh::{Mesh, Stats};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeshDiff {
    pub old: Stats,
    pub new: Stats,
    pub d_triangles: i64,
    /// New minus old (mm³ / mm² / mm).
    pub d_volume: f64,
    pub d_area: f64,
    pub d_size: [f32; 3],
    pub d_min: [f32; 3],
    pub d_max: [f32; 3],
    /// Triangles of the old mesh with no identical triangle in the new one.
    pub removed_triangles: usize,
    /// Triangles of the new mesh with no identical triangle in the old one.
    pub added_triangles: usize,
    /// Same triangle set within the matching tolerance.
    pub identical: bool,
    /// Matching tolerance used (mm).
    pub epsilon: f32,
}

type TriKey = [[i64; 3]; 3];

fn key(t: &[f32], inv: f64) -> TriKey {
    let q = |i: usize| [(t[i] as f64 * inv).round() as i64, (t[i + 1] as f64 * inv).round() as i64, (t[i + 2] as f64 * inv).round() as i64];
    let mut k = [q(0), q(3), q(6)];
    // Winding- and rotation-independent.
    k.sort();
    k
}

fn counts(m: &Mesh, inv: f64) -> HashMap<TriKey, usize> {
    let mut h = HashMap::new();
    for t in m.positions.as_chunks::<9>().0.iter() {
        *h.entry(key(t, inv)).or_insert(0) += 1;
    }
    h
}

/// Default tolerance: 1e-4 of the combined bounding-box diagonal (at least 1e-5 mm).
pub fn default_epsilon(old: &Mesh, new: &Mesh) -> f32 {
    let (a, b) = (old.stats(), new.stats());
    let mut d2 = 0.0f64;
    for k in 0..3 {
        let lo = a.min[k].min(b.min[k]) as f64;
        let hi = a.max[k].max(b.max[k]) as f64;
        d2 += (hi - lo) * (hi - lo);
    }
    ((d2.sqrt() * 1e-4) as f32).max(1e-5)
}

/// Triangles of `a` that do not occur (multiset-wise) in `b`.
fn only_in(a: &Mesh, b: &Mesh, eps: f32) -> Mesh {
    let inv = 1.0 / eps as f64;
    let mut rest = counts(b, inv);
    let mut positions = Vec::new();
    for t in a.positions.as_chunks::<9>().0.iter() {
        match rest.get_mut(&key(t, inv)) {
            Some(n) if *n > 0 => *n -= 1,
            _ => positions.extend_from_slice(t),
        }
    }
    Mesh { positions }
}

/// `(removed, added)`: triangles only in `old` and only in `new`.
pub fn changed_regions(old: &Mesh, new: &Mesh, eps: f32) -> (Mesh, Mesh) {
    (only_in(old, new, eps), only_in(new, old, eps))
}

pub fn diff(old: &Mesh, new: &Mesh) -> MeshDiff {
    let eps = default_epsilon(old, new);
    let (removed, added) = changed_regions(old, new, eps);
    let (o, n) = (old.stats(), new.stats());
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    MeshDiff {
        d_triangles: n.triangles as i64 - o.triangles as i64,
        d_volume: n.volume - o.volume,
        d_area: n.area - o.area,
        d_size: sub(n.size, o.size),
        d_min: sub(n.min, o.min),
        d_max: sub(n.max, o.max),
        removed_triangles: removed.triangles(),
        added_triangles: added.triangles(),
        identical: removed.triangles() == 0 && added.triangles() == 0,
        epsilon: eps,
        old: o,
        new: n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cuboid(x: f32, y: f32, z: f32) -> Mesh {
        let c = [[0., 0., 0.], [x, 0., 0.], [x, y, 0.], [0., y, 0.], [0., 0., z], [x, 0., z], [x, y, z], [0., y, z]];
        let f = [[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]];
        Mesh { positions: f.iter().flat_map(|t| t.iter().flat_map(|&i| c[i])).collect() }
    }

    #[test]
    fn identical_meshes() {
        let d = diff(&cuboid(2., 3., 4.), &cuboid(2., 3., 4.));
        assert!(d.identical);
        assert_eq!((d.added_triangles, d.removed_triangles, d.d_triangles), (0, 0, 0));
        assert_eq!(d.d_volume, 0.0);
    }

    #[test]
    fn taller_box_reports_deltas_and_changed_triangles() {
        let (a, b) = (cuboid(2., 3., 4.), cuboid(2., 3., 6.));
        let d = diff(&a, &b);
        assert!(!d.identical);
        assert!((d.d_volume - 12.0).abs() < 1e-9, "{}", d.d_volume);
        assert_eq!(d.d_size, [0.0, 0.0, 2.0]);
        assert_eq!(d.d_max, [0.0, 0.0, 2.0]);
        assert_eq!(d.d_min, [0.0; 3]);
        // The bottom (2 tris) is unchanged; the other 10 differ in both.
        assert_eq!((d.removed_triangles, d.added_triangles), (10, 10));
        let (rem, add) = changed_regions(&a, &b, d.epsilon);
        assert_eq!((rem.triangles(), add.triangles()), (10, 10));
    }

    #[test]
    fn tolerance_and_winding() {
        let a = cuboid(1., 1., 1.);
        let mut b = a.clone();
        for v in &mut b.positions {
            *v += 1e-7;
        }
        // Flip winding of every triangle.
        for t in b.positions.as_chunks_mut::<9>().0 {
            for k in 0..3 {
                t.swap(3 + k, 6 + k);
            }
        }
        assert!(diff(&a, &b).identical);
        assert_eq!(diff(&a, &Mesh::default()).removed_triangles, 12);
    }
}
