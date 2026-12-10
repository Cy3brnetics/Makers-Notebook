//! Single-turn circular interpolation in right-handed plane coordinates.
use std::f64::consts::{FRAC_PI_2, PI, TAU};

pub(super) struct Arc {
    axes: [usize; 3],
    center: [f64; 2],
    radius: f64,
    angle: f64,
    sweep: f64,
}

impl Arc {
    pub(super) fn new(
        start: [f64; 3],
        end: [f64; 3],
        axes: [usize; 3],
        cw: bool,
        offsets: [Option<f64>; 3],
        radius_word: Option<f64>,
        absolute_center: bool,
    ) -> Option<Self> {
        let [u, v, w] = axes;
        let (dx, dy) = (end[u] - start[u], end[v] - start[v]);
        let chord = dx.hypot(dy);
        let direction = if cw { -1.0 } else { 1.0 };
        if offsets[w].is_some() {
            return None;
        }
        let center = if let Some(r) = radius_word {
            if offsets.iter().any(Option::is_some) || chord == 0.0 || chord > 2.0 * r.abs() {
                return None;
            }
            let half = chord / 2.0;
            let height = ((r.abs() - half) * (r.abs() + half)).sqrt() * direction * r.signum();
            [
                start[u] + dx / 2.0 - dy / chord * height,
                start[v] + dy / 2.0 + dx / chord * height,
            ]
        } else {
            if offsets[u].is_none() && offsets[v].is_none() {
                return None;
            }
            let coordinate = |a: usize| {
                if absolute_center {
                    offsets[a]
                } else {
                    Some(start[a] + offsets[a].unwrap_or(0.0))
                }
            };
            [coordinate(u)?, coordinate(v)?]
        };
        let radius = (start[u] - center[0]).hypot(start[v] - center[1]);
        let end_radius = (end[u] - center[0]).hypot(end[v] - center[1]);
        if !radius.is_finite() || radius == 0.0 || (radius - end_radius).abs() > 0.01 {
            return None;
        }
        let angle = (start[v] - center[1]).atan2(start[u] - center[0]);
        let finish = (end[v] - center[1]).atan2(end[u] - center[0]);
        let sweep = direction
            * if chord == 0.0 {
                TAU
            } else {
                ((finish - angle) * direction).rem_euclid(TAU)
            };
        Some(Self {
            axes,
            center,
            radius,
            angle,
            sweep,
        })
    }

    pub(super) fn length(&self, start: [f64; 3], end: [f64; 3]) -> f64 {
        (self.sweep * self.radius).hypot(end[self.axes[2]] - start[self.axes[2]])
    }

    pub(super) fn vertices(&self, start: [f64; 3], end: [f64; 3], mut emit: impl FnMut([f64; 3])) {
        let [u, v, w] = self.axes;
        // Split at quadrant boundaries so even a short arc captures its exact extrema.
        let mut cuts = vec![self.sweep.abs()];
        for i in 0..4 {
            let delta = ((i as f64 * FRAC_PI_2 - self.angle) * self.sweep.signum()).rem_euclid(TAU);
            if delta > 0.0 && delta < self.sweep.abs() {
                cuts.push(delta);
            }
        }
        cuts.sort_by(f64::total_cmp);
        let mut previous = 0.0;
        for cut in cuts {
            let steps = ((cut - previous) / (PI / 36.0)).ceil().max(1.0) as usize;
            for i in 1..=steps {
                if i == steps && cut == self.sweep.abs() {
                    emit(end);
                    continue;
                }
                let delta = previous + (cut - previous) * i as f64 / steps as f64;
                let (sin, cos) = (self.angle + delta * self.sweep.signum()).sin_cos();
                let mut p = start;
                p[u] = self.center[0] + self.radius * cos;
                p[v] = self.center[1] + self.radius * sin;
                p[w] += (end[w] - start[w]) * delta / self.sweep.abs();
                emit(p);
            }
            previous = cut;
        }
    }
}
