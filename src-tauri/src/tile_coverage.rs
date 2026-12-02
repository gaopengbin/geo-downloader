use crate::commands::PolygonCoord;
use crate::tile::{self, Bounds, TileCoord};

#[derive(Clone, Copy)]
struct Edge {
    group: usize,
    low: (f64, f64),
    high: (f64, f64),
}

impl Edge {
    fn x_at(&self, y: f64) -> f64 {
        let t = ((y - self.low.1) / (self.high.1 - self.low.1)).clamp(0.0, 1.0);
        self.low.0 + (self.high.0 - self.low.0) * t
    }
}

/// A polygon's boundary plus the filled intervals at the middle of each tile row
/// cover every intersecting tile, including narrow slivers and tile-sized holes.
/// Only the active edges and the intervals of one row are needed at a time.
pub(crate) struct TileCoverage {
    bounds: Bounds,
    zoom: u8,
    edges: Vec<Edge>,
}

// The GeoTIFF and PNG mask writers round projected vertices to integer pixels.
// Include that one-pixel fringe so a missing input can never cut a visible edge.
const FRINGE: f64 = 1.0 / 256.0;

impl TileCoverage {
    pub fn new(bounds: Bounds, zoom: u8, rings: Option<&[Vec<PolygonCoord>]>, union: bool) -> Self {
        let mut result = Self {
            bounds,
            zoom,
            edges: Vec::new(),
        };
        // A rectangle equal to the request bounds already covers the whole tile grid.
        // Keep high-zoom world/region estimates constant-time for this common input.
        if let Some([ring]) = rings {
            let mut vertices = ring.as_slice();
            if vertices.len() == 5
                && vertices[0].lat == vertices[4].lat
                && vertices[0].lng == vertices[4].lng
            {
                vertices = &vertices[..4];
            }
            if vertices.len() == 4 && bounds.north > bounds.south && bounds.east > bounds.west {
                let corners = [
                    (bounds.north, bounds.west),
                    (bounds.north, bounds.east),
                    (bounds.south, bounds.east),
                    (bounds.south, bounds.west),
                ];
                if (0..4).any(|start| {
                    [1, 3].iter().any(|step| {
                        vertices
                            .iter()
                            .enumerate()
                            .all(|(i, p)| (p.lat, p.lng) == corners[(start + i * step) % 4])
                    })
                }) {
                    return result;
                }
            }
        }
        for (index, ring) in rings
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, ring)| ring.len() >= 3)
        {
            if ring.iter().any(|p| {
                !p.lat.is_finite()
                    || !p.lng.is_finite()
                    || p.lat.abs() > 85.05112878
                    || p.lng.abs() > 180.0
            }) {
                result.edges.clear();
                return result;
            }
            let last = ring.last().unwrap();
            let mut previous = tile::latlng_to_tile_float(last.lat, last.lng, zoom);
            for point in ring {
                let next = tile::latlng_to_tile_float(point.lat, point.lng, zoom);
                if previous != next {
                    let (low, high) = if previous.1 <= next.1 {
                        (previous, next)
                    } else {
                        (next, previous)
                    };
                    result.edges.push(Edge {
                        group: if union { index } else { 0 },
                        low,
                        high,
                    });
                }
                previous = next;
            }
        }
        result
            .edges
            .sort_unstable_by(|a, b| a.low.1.total_cmp(&b.low.1));
        result
    }

    fn spans(&self) -> impl Iterator<Item = (u32, u32, u32)> + '_ {
        let (xmin, ymin, xmax, ymax, _, _) = tile::get_tile_matrix_size(&self.bounds, self.zoom);
        let mut pending = self.edges.iter().peekable();
        let mut active: Vec<&Edge> = Vec::new();
        (ymin..=ymax).flat_map(move |y| {
            let top = f64::from(y) - FRINGE;
            let bottom = f64::from(y) + 1.0 + FRINGE;
            let middle = f64::from(y) + 0.5;
            active.retain(|e| e.high.1 >= top);
            while pending.peek().is_some_and(|e| e.low.1 <= bottom) {
                let edge = pending.next().unwrap();
                if edge.high.1 >= top {
                    active.push(edge);
                }
            }
            let mut intervals = Vec::new();
            let mut crossings = Vec::new();
            let mut include = |a: f64, b: f64| {
                let left = (a.min(b) - FRINGE).floor().max(f64::from(xmin));
                let right = (a.max(b) + FRINGE).floor().min(f64::from(xmax));
                if left <= right {
                    intervals.push((left as u32, right as u32));
                }
            };
            for edge in &active {
                if edge.low.1 == edge.high.1 {
                    include(edge.low.0, edge.high.0);
                } else {
                    include(edge.x_at(top), edge.x_at(bottom));
                    if edge.low.1 <= middle && middle < edge.high.1 {
                        crossings.push((edge.group, edge.x_at(middle)));
                    }
                }
            }
            crossings.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
            for pair in crossings.chunks_exact(2) {
                include(pair[0].1, pair[1].1);
            }
            intervals.sort_unstable();
            let mut merged: Vec<(u32, u32, u32)> = Vec::new();
            for (left, right) in intervals {
                if let Some(last) = merged.last_mut() {
                    if left <= last.2 + 1 {
                        last.2 = last.2.max(right);
                        continue;
                    }
                }
                merged.push((y, left, right));
            }
            merged
        })
    }

    pub fn retain_cached<T>(&self, files: &mut std::collections::HashMap<(u32, u32), T>) {
        if self.edges.is_empty() {
            return;
        }
        let mut keys: Vec<_> = files.keys().map(|&(x, y)| (y, x)).collect();
        keys.sort_unstable();
        let mut spans = self.spans().peekable();
        for (y, x) in keys {
            while spans
                .peek()
                .is_some_and(|&(row, _, end)| (row, end) < (y, x))
            {
                spans.next();
            }
            if !spans
                .peek()
                .is_some_and(|&(row, start, _)| row == y && start <= x)
            {
                files.remove(&(x, y));
            }
        }
    }

    pub fn count(&self) -> u32 {
        if self.edges.is_empty() {
            return tile::estimate_tile_count(&self.bounds, self.zoom);
        }
        self.spans().fold(0u32, |count, (_, left, right)| {
            count.saturating_add(right - left + 1)
        })
    }

    pub fn tiles(&self) -> Box<dyn Iterator<Item = TileCoord> + Send + '_> {
        if self.edges.is_empty() {
            return Box::new(tile::tiles_in_bounds(&self.bounds, self.zoom));
        }
        Box::new(self.spans().flat_map(move |(y, left, right)| {
            (left..=right).map(move |x| TileCoord { x, y, z: self.zoom })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    const Z: u8 = 6;

    fn point(x: f64, y: f64) -> PolygonCoord {
        let n = 2.0_f64.powi(i32::from(Z));
        PolygonCoord {
            lng: x / n * 360.0 - 180.0,
            lat: (std::f64::consts::PI * (1.0 - 2.0 * y / n))
                .sinh()
                .atan()
                .to_degrees(),
        }
    }
    fn rectangle(x1: f64, y1: f64, x2: f64, y2: f64) -> Vec<PolygonCoord> {
        vec![point(x1, y1), point(x2, y1), point(x2, y2), point(x1, y2)]
    }
    fn bounds() -> Bounds {
        let a = point(10.01, 10.01);
        let b = point(19.99, 19.99);
        Bounds {
            north: a.lat,
            south: b.lat,
            west: a.lng,
            east: b.lng,
        }
    }
    #[test]
    fn rectangle_uses_full_grid_without_scanning_rows_but_crossed_corners_do_not() {
        let b = bounds();
        let mut ring = vec![
            PolygonCoord {
                lat: b.north,
                lng: b.west,
            },
            PolygonCoord {
                lat: b.south,
                lng: b.west,
            },
            PolygonCoord {
                lat: b.south,
                lng: b.east,
            },
            PolygonCoord {
                lat: b.north,
                lng: b.east,
            },
        ];
        ring.push(ring[0].clone());
        assert!(TileCoverage::new(b, 22, Some(&[ring.clone()]), false)
            .edges
            .is_empty());
        ring.swap(1, 2);
        assert!(!TileCoverage::new(b, Z, Some(&[ring]), false)
            .edges
            .is_empty());
    }

    #[test]
    fn sparse_islands_match_count_iteration_and_legacy_cache() {
        let rings = vec![
            rectangle(10.2, 10.2, 11.2, 11.2),
            rectangle(19.1, 19.1, 19.2, 19.2),
        ];
        let coverage = TileCoverage::new(bounds(), Z, Some(&rings), false);
        let coords: HashSet<_> = coverage.tiles().map(|t| (t.x, t.y)).collect();
        assert_eq!(
            coords,
            HashSet::from([(10, 10), (10, 11), (11, 10), (11, 11), (19, 19)])
        );
        assert_eq!(coverage.count() as usize, coords.len());
        let mut cache: HashMap<_, _> = tile::tiles_in_bounds(&bounds(), Z)
            .map(|t| ((t.x, t.y), ()))
            .collect();
        coverage.retain_cached(&mut cache);
        assert_eq!(cache.into_keys().collect::<HashSet<_>>(), coords);
    }
    #[test]
    fn holes_use_raster_fill_rule_and_tiles_keep_union() {
        let rings = vec![
            rectangle(10.1, 10.1, 19.9, 19.9),
            rectangle(12.1, 12.1, 17.9, 17.9),
        ];
        let masked = TileCoverage::new(bounds(), Z, Some(&rings), false);
        assert_eq!(masked.count(), 84);
        assert!(!masked.tiles().any(|t| t.x == 14 && t.y == 14));
        assert_eq!(
            TileCoverage::new(bounds(), Z, Some(&rings), true).count(),
            100
        );
        assert_eq!(TileCoverage::new(bounds(), Z, None, false).count(), 100);
    }
    #[test]
    fn diagonal_slivers_and_subpixel_boundary_pixels_are_kept() {
        let rings = vec![vec![
            point(10.99, 10.1),
            point(19.99, 19.1),
            point(19.98, 19.1),
        ]];
        let coords: HashSet<_> = TileCoverage::new(bounds(), Z, Some(&rings), false)
            .tiles()
            .map(|t| (t.x, t.y))
            .collect();
        for i in 11..19 {
            assert!(coords.contains(&(i, i)) && coords.contains(&(i, i - 1)));
        }
        assert!(!coords.contains(&(10, 19)));
        let near = vec![rectangle(11.001, 11.2, 11.1, 11.9)];
        assert_eq!(
            TileCoverage::new(bounds(), Z, Some(&near), false).count(),
            2
        );
    }
}
