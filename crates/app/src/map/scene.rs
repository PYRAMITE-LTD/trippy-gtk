//! What to show on the map: locations of hops, and the current route between them.

use super::camera::{unit, wrap};
use crate::session::Session;
use itertools::Itertools;
use std::f64::consts::PI;
use trippy_gtk_protocol::Hop;

/// A location, which may be shared by multiple hops.
#[derive(Debug, Clone, PartialEq)]
pub struct MapEntry {
    pub name: String,
    pub location: String,
    /// In degrees.
    pub longitude: f64,
    pub latitude: f64,
    /// The accuracy radius in kilometers.
    pub radius: u16,
    pub hops: Vec<u8>,
}

/// The increase in average round trip time from one hop to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Latency {
    Low,
    Medium,
    High,
    Unknown,
}

impl Latency {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Low, "< 10 ms"),
        (Self::Medium, "10–50 ms"),
        (Self::High, "> 50 ms"),
        (Self::Unknown, "no samples"),
    ];

    fn between(from: Option<f64>, to: Option<f64>) -> Self {
        match from.zip(to).map(|(a, b)| b - a) {
            Some(ms) if ms > 50.0 => Self::High,
            Some(ms) if ms >= 10.0 => Self::Medium,
            Some(ms) if ms < 10.0 => Self::Low,
            _ => Self::Unknown,
        }
    }

    pub const fn color(self) -> [f32; 3] {
        match self {
            Self::Low => [0.24, 0.92, 0.48],
            Self::Medium => [1.0, 0.78, 0.16],
            Self::High => [1.0, 0.27, 0.27],
            Self::Unknown => [0.25, 0.82, 1.0],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RouteHop {
    longitude: f64,
    latitude: f64,
    avg: Option<f64>,
}

/// A line between two consecutive locations of the route, in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leg {
    pub from: (f64, f64),
    pub to: (f64, f64),
    pub latency: Latency,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scene {
    pub entries: Vec<MapEntry>,
    pub legs: Vec<Leg>,
    pub selected: Option<u8>,
}

impl Scene {
    pub fn new(hops: &[Hop], selected: Option<u8>, session: &Session) -> Self {
        Self {
            entries: build_entries(hops, session),
            legs: route_legs(&build_route(hops, session)),
            selected,
        }
    }

    /// Longitude and latitude of all locations in radians.
    pub fn points(&self) -> Vec<(f64, f64)> {
        self.entries
            .iter()
            .map(|e| (e.longitude.to_radians(), e.latitude.to_radians()))
            .collect()
    }

    pub fn is_selected(&self, entry: &MapEntry) -> bool {
        self.selected.is_some_and(|ttl| entry.hops.contains(&ttl))
    }
}

/// Every location which was ever observed for a hop. Hops masked for privacy are left out.
fn build_entries(hops: &[Hop], session: &Session) -> Vec<MapEntry> {
    let (settings, geoip) = (session.settings(), session.geoip());
    let mut entries: Vec<MapEntry> = Vec::new();
    for hop in hops.iter().filter(|hop| !settings.is_hidden(hop.ttl)) {
        for (addr, _) in &hop.addrs {
            let Some(geo) = geoip.lookup(*addr).unwrap_or_default() else {
                continue;
            };
            let Some((latitude, longitude, radius)) = geo.coordinates() else {
                continue;
            };
            let name = geo.long_name();
            if let Some(entry) = entries.iter_mut().find(|entry| entry.name == name) {
                if !entry.hops.contains(&hop.ttl) {
                    entry.hops.push(hop.ttl);
                }
            } else {
                entries.push(MapEntry {
                    name,
                    location: format!("{latitude}, {longitude} ~{radius}km"),
                    longitude,
                    latitude,
                    radius,
                    hops: vec![hop.ttl],
                });
            }
        }
    }
    entries
}

/// The route as it is now: the most recently responding address of each hop in the latest round.
fn build_route(hops: &[Hop], session: &Session) -> Vec<RouteHop> {
    let (settings, geoip) = (session.settings(), session.geoip());
    hops.iter()
        .filter(|hop| !settings.is_hidden(hop.ttl) && hop.in_round)
        .filter_map(|hop| {
            let geo = geoip.lookup(hop.last_addr?).unwrap_or_default()?;
            let (latitude, longitude, _) = geo.coordinates()?;
            Some(RouteHop {
                longitude,
                latitude,
                avg: (hop.recv > 0).then_some(hop.avg),
            })
        })
        .collect()
}

/// Join consecutive located hops. Hops without a location are skipped.
fn route_legs(route: &[RouteHop]) -> Vec<Leg> {
    route
        .iter()
        .tuple_windows()
        .map(|(a, b)| Leg {
            from: (a.longitude, a.latitude),
            to: (b.longitude, b.latitude),
            latency: Latency::between(a.avg, b.avg),
        })
        .filter(|leg| leg.from != leg.to)
        .collect()
}

/// A point of an arc: longitude and latitude in radians, and the altitude in globe radii.
pub type ArcPoint = [f32; 3];

/// The great circle between the ends of a leg, rising in the middle.
///
/// The arc swerves slightly to one side, so that a route which returns along the same way shows
/// up as two separate lines.
pub fn arc(leg: &Leg, steps: u16) -> Vec<ArcPoint> {
    let (a, b) = (
        unit(leg.from.0.to_radians(), leg.from.1.to_radians()),
        unit(leg.to.0.to_radians(), leg.to.1.to_radians()),
    );
    let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0);
    let angle = dot.acos();
    let mut side = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let length = side.iter().map(|v| v * v).sum::<f64>().sqrt();
    if length < 1e-9 {
        // Identical or exactly opposite points, any direction will do.
        side = if a[2].abs() < 0.9 {
            [0.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0]
        };
    } else {
        side = side.map(|v| v / length);
    }
    // The direction of travel at the start, orthogonal to `a`.
    let forward = [
        side[1] * a[2] - side[2] * a[1],
        side[2] * a[0] - side[0] * a[2],
        side[0] * a[1] - side[1] * a[0],
    ];
    let height = (angle * 0.16).min(0.3);
    (0..=steps)
        .map(|i| {
            let t = f64::from(i) / f64::from(steps);
            let rise = (PI * t).sin();
            let (s, c) = (angle * t).sin_cos();
            let swerve = -0.06 * angle * rise;
            let p: [f64; 3] = std::array::from_fn(|k| a[k] * c + forward[k] * s + side[k] * swerve);
            let norm = p.iter().map(|v| v * v).sum::<f64>().sqrt();
            [
                wrap(p[1].atan2(p[0])) as f32,
                (p[2] / norm).clamp(-1.0, 1.0).asin() as f32,
                (height * rise) as f32,
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hop(longitude: f64, avg: Option<f64>) -> RouteHop {
        RouteHop {
            longitude,
            latitude: 0.0,
            avg,
        }
    }

    #[test]
    fn route_order_and_latency() {
        let legs = route_legs(&[
            hop(10.0, Some(5.0)),
            hop(20.0, Some(70.0)),
            hop(20.0, Some(71.0)),
            hop(10.0, Some(85.0)),
        ]);
        assert_eq!(legs.len(), 2);
        assert_eq!((legs[0].from.0, legs[0].latency), (10.0, Latency::High));
        assert_eq!((legs[1].from.0, legs[1].latency), (20.0, Latency::Medium));
    }

    #[test]
    fn latency_thresholds() {
        let between = |ms| Latency::between(Some(0.0), Some(ms));
        assert_eq!(between(-1.0), Latency::Low);
        assert_eq!(between(9.99), Latency::Low);
        assert_eq!(between(10.0), Latency::Medium);
        assert_eq!(between(50.0), Latency::Medium);
        assert_eq!(between(50.01), Latency::High);
        assert_eq!(Latency::between(None, Some(1.0)), Latency::Unknown);
    }

    #[test]
    fn arc_connects_both_ends() {
        let leg = Leg {
            from: (170.0, 10.0),
            to: (-160.0, 40.0),
            latency: Latency::Low,
        };
        let arc = arc(&leg, 32);
        let near = |p: ArcPoint, q: (f64, f64)| {
            assert!((f64::from(p[0]).to_degrees() - q.0).abs() < 0.01, "{p:?}");
            assert!((f64::from(p[1]).to_degrees() - q.1).abs() < 0.01, "{p:?}");
            assert!(p[2].abs() < 1e-6);
        };
        near(arc[0], leg.from);
        near(arc[32], leg.to);
        assert!(arc[16][2] > 0.05);
        // The short way across the date line.
        assert!(arc.iter().all(|p| p[0].to_degrees().abs() > 159.0));
    }
}
