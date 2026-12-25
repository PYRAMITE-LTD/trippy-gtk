//! The projection of the map, shared in spirit with `COMMON` in `gl.rs`.
//!
//! The map is drawn as an orthographic globe, as a flat Miller projection, or as a blend of the
//! two while switching between them. All angles are in radians.

use std::f64::consts::{FRAC_PI_4, PI, TAU};

/// The projected latitude of the poles.
pub const MILLER_MAX: f64 = 2.303_412_543_376_39;
/// How far arcs rise above the flat map, relative to their altitude above the globe.
pub const FLAT_LIFT: f64 = 0.45;
const MAX_SCALE: f64 = 16_000.0;
const MAX_LAT: f64 = 1.5;

pub fn wrap(angle: f64) -> f64 {
    angle - TAU * ((angle + PI) / TAU).floor()
}

pub fn miller(lat: f64) -> f64 {
    1.25 * (FRAC_PI_4 + 0.4 * lat).tan().ln()
}

fn inverse_miller(y: f64) -> f64 {
    2.5 * ((0.8 * y).exp().atan() - FRAC_PI_4)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub lon: f64,
    pub lat: f64,
    /// Pixels per radian at the center.
    pub scale: f64,
    /// 0 for the flat map, 1 for the globe.
    pub morph: f64,
}

impl Camera {
    /// The position relative to the center of the view, in pixels with y pointing down, or `None`
    /// if the point is on the far side of the globe.
    pub fn project(&self, lon: f64, lat: f64, alt: f64) -> Option<(f64, f64)> {
        let rel = wrap(lon - self.lon);
        let flat_x = rel;
        let flat_y = miller(lat) - miller(self.lat) + alt * FLAT_LIFT;
        let r = 1.0 + alt;
        let (px, py, pz) = (
            r * lat.cos() * rel.sin(),
            r * lat.sin(),
            r * lat.cos() * rel.cos(),
        );
        let (s, c) = self.lat.sin_cos();
        let (y, z) = (py * c - pz * s, py * s + pz * c);
        if self.morph > 0.5 && z < 0.0 && px.hypot(y) < 1.0 {
            return None;
        }
        let mix = |flat: f64, globe: f64| flat + (globe - flat) * self.morph;
        Some((mix(flat_x, px) * self.scale, -mix(flat_y, y) * self.scale))
    }

    /// The longitude and latitude at a position relative to the center of the view.
    pub fn unproject(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let (x, y) = (x / self.scale, -y / self.scale);
        if self.morph < 0.5 {
            let y = y + miller(self.lat);
            return (y.abs() <= MILLER_MAX).then(|| (wrap(self.lon + x), inverse_miller(y)));
        }
        let z2 = 1.0 - x * x - y * y;
        if z2 < 0.0 {
            return None;
        }
        let z = z2.sqrt();
        let (s, c) = self.lat.sin_cos();
        let (py, pz) = (y * c + z * s, z * c - y * s);
        Some((wrap(self.lon + x.atan2(pz)), py.clamp(-1.0, 1.0).asin()))
    }

    /// Keep the center and scale within sensible limits for a view of the given size.
    pub fn clamp(&mut self, width: f64, height: f64) {
        let (width, height) = (width.max(1.0), height.max(1.0));
        let min = if self.morph > 0.5 {
            width.min(height) * 0.3
        } else {
            height / (2.0 * MILLER_MAX)
        };
        self.scale = self.scale.clamp(min, MAX_SCALE);
        self.lon = wrap(self.lon);
        self.lat = self.lat.clamp(-MAX_LAT, MAX_LAT);
        if self.morph <= 0.5 {
            let room = (MILLER_MAX - height / 2.0 / self.scale).max(0.0);
            self.lat = inverse_miller(miller(self.lat).clamp(-room, room));
        }
    }

    /// Move so that a pixel offset follows the pointer.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        if self.morph > 0.5 {
            self.lon -= dx / self.scale / self.lat.cos().max(0.2);
            self.lat += dy / self.scale;
        } else {
            self.lon -= dx / self.scale;
            self.lat =
                inverse_miller((miller(self.lat) + dy / self.scale).clamp(-MILLER_MAX, MILLER_MAX));
        }
    }

    /// Zoom while keeping the location below the pointer in place.
    pub fn zoom_at(&mut self, factor: f64, x: f64, y: f64, width: f64, height: f64) {
        let before = self.unproject(x, y);
        self.scale *= factor;
        self.clamp(width, height);
        if let (Some(before), Some(after)) = (before, self.unproject(x, y)) {
            self.lon += wrap(before.0 - after.0);
            self.lat += before.1 - after.1;
            self.clamp(width, height);
        }
    }

    /// The camera which shows all given points, with some margin.
    pub fn fit(points: &[(f64, f64)], globe: bool, width: f64, height: f64) -> Self {
        let mut camera = Self {
            lon: 0.0,
            lat: 0.35,
            scale: 0.0,
            morph: f64::from(u8::from(globe)),
        };
        let full = if globe {
            width.min(height) * 0.42
        } else {
            width / TAU
        };
        camera.scale = full;
        if points.is_empty() {
            camera.clamp(width, height);
            return camera;
        }
        let sum = points.iter().fold([0.0; 3], |acc, &(lon, lat)| {
            let v = unit(lon, lat);
            [acc[0] + v[0], acc[1] + v[1], acc[2] + v[2]]
        });
        let lon = sum[1].atan2(sum[0]);
        // Center on the middle of the extent instead of the mean, which favours clusters.
        let rels: Vec<_> = points.iter().map(|p| wrap(p.0 - lon)).collect();
        let (min, max) = extent(rels.iter().copied());
        camera.lon = wrap(lon + f64::midpoint(min, max));
        let (south, north) = extent(points.iter().map(|p| miller(p.1)));
        camera.lat = inverse_miller(f64::midpoint(south, north));
        if globe {
            let center = unit(camera.lon, camera.lat);
            let reach = points
                .iter()
                .map(|&(lon, lat)| {
                    let v = unit(lon, lat);
                    (center[0] * v[0] + center[1] * v[1] + center[2] * v[2])
                        .clamp(-1.0, 1.0)
                        .acos()
                })
                .fold(0.0, f64::max);
            if reach > 1.35 {
                // No view shows everything, so face the middle of the locations.
                camera.lon = lon;
                camera.lat = sum[2].atan2(sum[0].hypot(sum[1])).clamp(-0.6, 0.6);
            }
            if reach < 1.2 {
                let zoomed = width.min(height) * 0.36 / reach.sin().max(0.08);
                camera.scale = zoomed.max(full);
            }
        } else {
            let zoom_x = width * 0.8 / (max - min).max(0.15);
            let zoom_y = height * 0.62 / (north - south).max(0.1);
            camera.scale = zoom_x.min(zoom_y);
        }
        camera.clamp(width, height);
        camera
    }

    /// Move towards a target. Returns false once it has been reached.
    pub fn approach(&mut self, target: &Self, amount: f64) -> bool {
        let step = |from: f64, to: f64| from + (to - from) * amount;
        let lon = wrap(target.lon - self.lon);
        self.lon = wrap(self.lon + lon * amount);
        self.lat = step(self.lat, target.lat);
        self.scale = step(self.scale.ln(), target.scale.ln()).exp();
        self.morph = step(self.morph, target.morph);
        let near = (lon.abs() + (self.lat - target.lat).abs()) * self.scale < 0.3
            && (self.scale / target.scale - 1.0).abs() < 0.001
            && (self.morph - target.morph).abs() < 0.002;
        if near {
            *self = *target;
        }
        !near
    }
}

fn extent(values: impl Iterator<Item = f64>) -> (f64, f64) {
    values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    })
}

pub fn unit(lon: f64, lat: f64) -> [f64; 3] {
    [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) {
        assert!(
            (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6,
            "{a:?} != {b:?}"
        );
    }

    #[test]
    fn unproject_inverts_project() {
        for morph in [0.0, 1.0] {
            let camera = Camera {
                lon: 3.0,
                lat: 0.6,
                scale: 400.0,
                morph,
            };
            for (lon, lat) in [(3.0, 0.6), (-3.1, 0.2), (2.4, 1.0)] {
                let (x, y) = camera.project(lon, lat, 0.0).unwrap();
                close(camera.unproject(x, y).unwrap(), (lon, lat));
            }
        }
    }

    #[test]
    fn far_side_of_the_globe_is_hidden() {
        let mut camera = Camera {
            lon: 0.0,
            lat: 0.0,
            scale: 100.0,
            morph: 1.0,
        };
        assert_eq!(camera.project(PI, 0.0, 0.0), None);
        camera.morph = 0.0;
        assert!(camera.project(3.0, 0.0, 0.0).is_some());
    }

    #[test]
    fn zoom_keeps_the_pointer_location() {
        for morph in [0.0, 1.0] {
            let mut camera = Camera {
                lon: 0.5,
                lat: 0.3,
                scale: 500.0,
                morph,
            };
            let before = camera.unproject(60.0, -40.0).unwrap();
            camera.zoom_at(1.2, 60.0, -40.0, 800.0, 600.0);
            let after = camera.unproject(60.0, -40.0).unwrap();
            assert!((before.0 - after.0).hypot(before.1 - after.1) < 0.005);
        }
    }

    #[test]
    fn fit_shows_all_points_across_the_date_line() {
        let points = [(3.0, 0.5), (-3.0, 0.6), (-2.5, 0.2)];
        for globe in [false, true] {
            let camera = Camera::fit(&points, globe, 900.0, 500.0);
            for (lon, lat) in points {
                let (x, y) = camera.project(lon, lat, 0.0).unwrap();
                assert!(x.abs() < 450.0 && y.abs() < 250.0, "{globe} {x} {y}");
            }
        }
    }
}
