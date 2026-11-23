//! Uniform spatial hash grids used by the topology builder.
//!
//! Two grids share the same idea:
//! * [`PointGrid`] — 3-D cell lookup for endpoint clustering (cell = tolerance).
//! * [`SegmentGrid`] — 2-D cell lookup for candidate point/segment and
//!   segment/segment queries (cell = 1 m or 100 × tolerance).
//!
//! Cells are addressed by `floor(coordinate / cell)`; no external R-tree is
//! needed. Iteration over the `HashMap` is avoided where order matters.

use std::collections::HashMap;

/// Cell index in the XY plane.
pub(crate) type Cell2 = (i64, i64);

/// Cell index in 3-D.
pub(crate) type Cell3 = (i64, i64, i64);

/// 3-D point grid for union-find clustering.
pub(crate) struct PointGrid {
    cell: f64,
    buckets: HashMap<Cell3, Vec<usize>>,
}

impl PointGrid {
    /// New grid with the given cell size (metres, must be positive).
    pub(crate) fn new(cell: f64) -> Self {
        Self {
            cell,
            buckets: HashMap::new(),
        }
    }

    /// Cell of a point.
    pub(crate) fn cell_of(&self, p: [f64; 3]) -> Cell3 {
        (
            (p[0] / self.cell).floor() as i64,
            (p[1] / self.cell).floor() as i64,
            (p[2] / self.cell).floor() as i64,
        )
    }

    /// Insert a point under its cell.
    pub(crate) fn insert(&mut self, p: [f64; 3], index: usize) {
        let cell = self.cell_of(p);
        self.buckets.entry(cell).or_default().push(index);
    }

    /// All points in the 3 × 3 × 3 neighbourhood of `p`'s cell.
    ///
    /// With `cell = tolerance`, every point within Euclidean distance
    /// `tolerance` is guaranteed to be in this neighbourhood.
    pub(crate) fn neighbours(&self, p: [f64; 3]) -> Vec<usize> {
        let (cx, cy, cz) = self.cell_of(p);
        let mut out = Vec::new();
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(bucket) = self.buckets.get(&(cx + dx, cy + dy, cz + dz)) {
                        out.extend_from_slice(bucket);
                    }
                }
            }
        }
        out
    }
}

/// 2-D grid of indexed items (pipe segments), keyed by XY cells.
pub(crate) struct SegmentGrid {
    cell: f64,
    buckets: HashMap<Cell2, Vec<usize>>,
}

impl SegmentGrid {
    /// New grid with the given cell size (metres, must be positive).
    pub(crate) fn new(cell: f64) -> Self {
        Self {
            cell,
            buckets: HashMap::new(),
        }
    }

    /// Cell of an XY point.
    pub(crate) fn cell_of(&self, x: f64, y: f64) -> Cell2 {
        (
            (x / self.cell).floor() as i64,
            (y / self.cell).floor() as i64,
        )
    }

    /// Insert item `index` into every cell overlapping its XY bounding box
    /// expanded by `pad` (metres) in each direction.
    pub(crate) fn insert_bbox(
        &mut self,
        index: usize,
        min_x: f64,
        min_y: f64,
        max_x: f64,
        max_y: f64,
        pad: f64,
    ) {
        let (x0, y0) = self.cell_of(min_x - pad, min_y - pad);
        let (x1, y1) = self.cell_of(max_x + pad, max_y + pad);
        for cx in x0..=x1 {
            for cy in y0..=y1 {
                self.buckets.entry((cx, cy)).or_default().push(index);
            }
        }
    }

    /// Items registered in the cell of `(x, y)`.
    pub(crate) fn at_point(&self, x: f64, y: f64) -> &[usize] {
        self.buckets
            .get(&self.cell_of(x, y))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// All occupied cells and their item indices (order not meaningful).
    pub(crate) fn cells(&self) -> impl Iterator<Item = (&Cell2, &Vec<usize>)> {
        self.buckets.iter()
    }
}
