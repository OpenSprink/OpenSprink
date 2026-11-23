//! 3-D symbols for isometric drawings (`3-D-Symbole`).
//!
//! **Sprinkler heads** are drawn as a symbolic **cone**, not a realistic head
//! (a deliberate simplification). The cone's **base** sits on the insertion point
//! (the fitting on the pipe) and its tip points along the head's direction
//! (the base attaches to the pipe, not the tip), so the
//! orientation reads at a glance in an isometric view. The mesh is closed.
//!
//! Everything is in **metres at real size** with the insertion point at the
//! origin. "Up" is the direction the head points:
//!
//! | [`Orientation`] | Direction | Cone |
//! |-----------------|-----------|------|
//! | [`Orientation::Upright`] | `+z` | base at `z = 0`, tip at `z = +h` |
//! | [`Orientation::Pendent`] | `-z` | base at `z = 0`, tip at `z = -h` |
//! | [`Orientation::Sidewall`] | `+x` | base at `x = 0`, tip at `x = +h` |
//!
//! A sidewall head follows the plan symbols' pipe convention (`+x`).
//!
//! Valve, pump, hydrant and fitting bodies (below) are simple closed solids
//! (cylinders, cones, boxes) sized from a DN.

use std::f64::consts::TAU;

/// Height of the sprinkler cone (tip to base), metres.
pub const TOTAL_HEIGHT_M: f64 = 0.10;
/// Diameter of the sprinkler cone's base, metres.
pub const CONE_BASE_DIAMETER_M: f64 = 0.08;
/// Number of facets of every cylinder / cone / disc.
pub const SEGMENTS: usize = 16;

/// Nominal DN used when a symbol block is built without a DN (mm).
///
/// Valve, pump and hydrant blocks are static definitions created once by
/// `SPRI_SETUP`; the placement commands do not carry a DN into the block
/// definition, so their 3-D bodies use this nominal size. A future per-insert
/// body (dynamic block/attribute or a separate body entity) can pass the real
/// DN to [`valve_mesh`], [`pump_mesh`] and [`hydrant_mesh`] instead.
pub const NOMINAL_DN_MM: f64 = 100.0;

/// Smallest nominal diameter accepted by the body builders, in millimetres.
const MIN_DN_MM: f64 = 5.0;

/// Direction a head points, with the insertion point at the origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// Upright (stehend): body at the bottom, deflector on top, points `+z`.
    Upright,
    /// Pendent (hängend): body at the top, deflector below, points `-z`.
    Pendent,
    /// Sidewall (Seitenwand): points along `+x` (the plan symbols' pipe
    /// direction); the deflector disc is vertical.
    Sidewall,
}

/// A closed triangle mesh in metres.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    /// Vertex positions `[x, y, z]` in metres.
    pub vertices: Vec<[f64; 3]>,
    /// Triangles as three vertex indices; winding is counter-clockwise when
    /// seen from outside each solid.
    pub triangles: Vec<[usize; 3]>,
}

impl Mesh {
    /// Return a copy with every vertex multiplied by `factor`.
    ///
    /// Used to convert the real-size metres into a symbol block's local units
    /// (`factor = 1 / insert_scale`).
    pub fn scaled(&self, factor: f64) -> Mesh {
        Mesh {
            vertices: self
                .vertices
                .iter()
                .map(|vertex| [vertex[0] * factor, vertex[1] * factor, vertex[2] * factor])
                .collect(),
            triangles: self.triangles.clone(),
        }
    }

    /// Return a copy with `offset` added to every vertex, in the same units.
    pub fn translated(&self, offset: [f64; 3]) -> Mesh {
        Mesh {
            vertices: self
                .vertices
                .iter()
                .map(|vertex| {
                    [
                        vertex[0] + offset[0],
                        vertex[1] + offset[1],
                        vertex[2] + offset[2],
                    ]
                })
                .collect(),
            triangles: self.triangles.clone(),
        }
    }

    /// Axis-aligned bounding box `([min_x, min_y, min_z], [max_x, max_y, max_z])`
    /// in the mesh's units, or `None` for an empty mesh.
    pub fn bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        let first = *self.vertices.first()?;
        let mut min = first;
        let mut max = first;
        for vertex in &self.vertices {
            for axis in 0..3 {
                min[axis] = min[axis].min(vertex[axis]);
                max[axis] = max[axis].max(vertex[axis]);
            }
        }
        Some((min, max))
    }

    /// Append `other`'s vertices and triangles, re-basing the triangle
    /// indices. Used to assemble a body from several closed solids.
    pub fn merge(&mut self, other: Mesh) {
        let base = self.vertices.len();
        self.vertices.extend(other.vertices);
        self.triangles.extend(
            other
                .triangles
                .into_iter()
                .map(|[a, b, c]| [a + base, b + base, c + base]),
        );
    }

    /// Mirror across the `z = 0` plane and keep outward winding.
    fn mirrored_z(self) -> Mesh {
        let vertices = self
            .vertices
            .into_iter()
            .map(|[x, y, z]| [x, y, -z])
            .collect();
        let triangles = self
            .triangles
            .into_iter()
            .map(|[a, b, c]| [a, c, b])
            .collect();
        Mesh {
            vertices,
            triangles,
        }
    }

    /// Rotate `+x` onto `+z` about the `y` axis (`x' = -z`, `z' = x`); a
    /// proper rotation, so the winding stays outward.
    fn rotated_x_to_z(self) -> Mesh {
        Mesh {
            vertices: self
                .vertices
                .into_iter()
                .map(|[x, y, z]| [-z, y, x])
                .collect(),
            triangles: self.triangles,
        }
    }
}

/// Build the symbolic sprinkler cone in metres for `orientation`.
///
/// The base is at the origin (the insertion point); see the module docs for the
/// direction of each orientation.
pub fn head_mesh(orientation: Orientation) -> Mesh {
    let mut mesh = Mesh::default();
    add_cone_x(
        &mut mesh,
        0.0,
        TOTAL_HEIGHT_M,
        CONE_BASE_DIAMETER_M / 2.0,
        0.0,
    );
    match orientation {
        Orientation::Sidewall => mesh,
        Orientation::Upright => mesh.rotated_x_to_z(),
        Orientation::Pendent => mesh.rotated_x_to_z().mirrored_z(),
    }
}

/// Convert a nominal diameter in millimetres to metres, with a safe floor.
fn dn_m(dn_mm: f64) -> f64 {
    let value = if dn_mm.is_finite() && dn_mm > 0.0 {
        dn_mm
    } else {
        NOMINAL_DN_MM
    };
    value.max(MIN_DN_MM) / 1000.0
}

/// Generic valve body (`Ventilkörper`) for nominal diameter `dn_mm`:
/// two cones meeting at the centre plus a handwheel disc on top.
///
/// The valve axis is `+x` (the pipe direction of the plan symbols), the
/// handwheel disc is horizontal (`+z`). Units are metres at real size; the
/// insertion point is the valve centre.
pub fn valve_mesh(dn_mm: f64) -> Mesh {
    let dn = dn_m(dn_mm);
    let radius = dn / 2.0;
    let length = dn * 2.0;
    let mut mesh = Mesh::default();
    // Two cones tip-to-tip: the classic bow-tie valve body.
    add_cone_x(&mut mesh, -length / 2.0, 0.0, radius, 0.0);
    add_cone_x(&mut mesh, 0.0, length / 2.0, 0.0, radius);

    // Handwheel (`Handrad`) as a thin disc above the body.
    let wheel_radius = (dn * 1.5).max(0.05);
    let wheel_thickness = (dn * 0.1).max(0.006);
    let mut wheel = Mesh::default();
    add_z_cylinder(&mut wheel, 0.0, wheel_thickness, wheel_radius);
    mesh.merge(wheel.translated([0.0, 0.0, radius]));
    mesh
}

/// Generic pump body (`Pumpenkörper`) for nominal diameter `dn_mm`:
/// a horizontal casing cylinder plus a motor box at the discharge end.
///
/// The pump axis is `+x`; units are metres at real size.
pub fn pump_mesh(dn_mm: f64) -> Mesh {
    let dn = dn_m(dn_mm);
    let casing_radius = dn * 0.75;
    let casing_length = dn * 2.0;
    let motor_length = dn * 1.5;
    let motor_half = dn * 0.75;
    let mut mesh = Mesh::default();
    add_cylinder_x(
        &mut mesh,
        -casing_length / 2.0,
        casing_length / 2.0,
        casing_radius,
    );
    add_box(
        &mut mesh,
        [casing_length / 2.0, -motor_half, -motor_half],
        [casing_length / 2.0 + motor_length, motor_half, motor_half],
    );
    mesh
}

/// Generic hydrant body (`Hydrant`) for nominal diameter `dn_mm`:
/// a vertical cylinder with one horizontal outlet near the top.
///
/// The hydrant stands on `z = 0` and the outlet points along `+x`; units are
/// metres at real size.
pub fn hydrant_mesh(dn_mm: f64) -> Mesh {
    let dn = dn_m(dn_mm);
    let body_radius = dn * 0.5;
    let height = (dn * 5.0).max(0.5);
    let outlet_radius = dn * 0.25;
    let outlet_length = dn * 0.75;
    let mut mesh = Mesh::default();
    add_z_cylinder(&mut mesh, 0.0, height, body_radius);

    let mut outlet = Mesh::default();
    add_cylinder_x(&mut outlet, 0.0, outlet_length, outlet_radius);
    let outlet_z = height * 0.8;
    mesh.merge(outlet.translated([body_radius, 0.0, outlet_z]));
    mesh
}

/// Stub length of an automatic fitting body as a multiple of the inner
/// diameter.
pub const FITTING_STUB_LENGTH_FACTOR: f64 = 1.5;
/// Stub radius of an automatic fitting body as a multiple of the diameter.
pub const FITTING_STUB_RADIUS_FACTOR: f64 = 0.6;
/// Hub radius of an automatic fitting body as a multiple of the diameter.
pub const FITTING_HUB_RADIUS_FACTOR: f64 = 0.95;

/// Automatic fitting body (`Formstück`): one stub along every incident
/// pipe direction plus a larger hub at the node. `directions` are unit vectors
/// away from the node; `dn_mm` is the fitting diameter.
pub fn fitting_body_mesh(dn_mm: f64, directions: &[[f64; 3]]) -> Mesh {
    let dn = dn_m(dn_mm);
    let radius = dn * FITTING_STUB_RADIUS_FACTOR;
    let length = dn * FITTING_STUB_LENGTH_FACTOR;
    let mut mesh = Mesh::default();
    for direction in directions {
        let len = (direction[0] * direction[0]
            + direction[1] * direction[1]
            + direction[2] * direction[2])
            .sqrt();
        if len <= 1e-12 {
            continue;
        }
        let d = [direction[0] / len, direction[1] / len, direction[2] / len];
        add_cylinder_along(&mut mesh, d, length, radius);
    }
    add_sphere(&mut mesh, dn * FITTING_HUB_RADIUS_FACTOR);
    mesh
}

/// Append a closed cylinder from the origin along unit `direction`.
fn add_cylinder_along(mesh: &mut Mesh, direction: [f64; 3], length: f64, radius: f64) {
    let (u, v) = basis(direction);
    let base = mesh.vertices.len();
    for end in [0.0, length] {
        for index in 0..SEGMENTS {
            let angle = TAU * index as f64 / SEGMENTS as f64;
            let (c, s) = (angle.cos(), angle.sin());
            mesh.vertices.push([
                direction[0] * end + (u[0] * c + v[0] * s) * radius,
                direction[1] * end + (u[1] * c + v[1] * s) * radius,
                direction[2] * end + (u[2] * c + v[2] * s) * radius,
            ]);
        }
    }
    for index in 0..SEGMENTS {
        let next = (index + 1) % SEGMENTS;
        mesh.triangles
            .push([base + index, base + next, base + SEGMENTS + next]);
        mesh.triangles.push([
            base + index,
            base + SEGMENTS + next,
            base + SEGMENTS + index,
        ]);
    }
    // Start cap (origin) and end cap.
    for index in 1..SEGMENTS - 1 {
        mesh.triangles.push([base, base + index + 1, base + index]);
        mesh.triangles.push([
            base + SEGMENTS,
            base + SEGMENTS + index,
            base + SEGMENTS + index + 1,
        ]);
    }
}

/// Two unit vectors perpendicular to `direction`.
fn basis(direction: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let helper = if direction[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = cross(direction, helper);
    let ulen = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt().max(1e-12);
    let u = [u[0] / ulen, u[1] / ulen, u[2] / ulen];
    (u, cross(direction, u))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Append a closed UV sphere at the origin.
fn add_sphere(mesh: &mut Mesh, radius: f64) {
    const RINGS: usize = 8;
    let base = mesh.vertices.len();
    // North pole, interior latitude rings, south pole (single vertices, so
    // every edge is shared by exactly two triangles).
    mesh.vertices.push([0.0, 0.0, radius]);
    for ring in 1..RINGS {
        let phi = std::f64::consts::PI * ring as f64 / RINGS as f64;
        let (sp, cp) = (phi.sin(), phi.cos());
        for segment in 0..SEGMENTS {
            let theta = TAU * segment as f64 / SEGMENTS as f64;
            mesh.vertices.push([
                radius * sp * theta.cos(),
                radius * sp * theta.sin(),
                radius * cp,
            ]);
        }
    }
    mesh.vertices.push([0.0, 0.0, -radius]);
    let south = base + 1 + (RINGS - 1) * SEGMENTS;
    // North fan.
    for segment in 0..SEGMENTS {
        let next = (segment + 1) % SEGMENTS;
        mesh.triangles
            .push([base, base + 1 + next, base + 1 + segment]);
    }
    // Latitude bands.
    for ring in 0..RINGS - 2 {
        let first = base + 1 + ring * SEGMENTS;
        let second = first + SEGMENTS;
        for segment in 0..SEGMENTS {
            let next = (segment + 1) % SEGMENTS;
            mesh.triangles
                .push([first + segment, first + next, second + next]);
            mesh.triangles
                .push([first + segment, second + next, second + segment]);
        }
    }
    // South fan.
    let last = base + 1 + (RINGS - 2) * SEGMENTS;
    for segment in 0..SEGMENTS {
        let next = (segment + 1) % SEGMENTS;
        mesh.triangles.push([last + segment, last + next, south]);
    }
}

/// Generic fitting body (`Formstück`) for nominal diameter `dn_mm`: a short
/// straight cylinder along `+x`. Fittings are not placed as blocks yet; the
/// helper exists so a future fitting block uses the same real-size geometry.
pub fn fitting_mesh(dn_mm: f64) -> Mesh {
    let dn = dn_m(dn_mm);
    let mut mesh = Mesh::default();
    add_cylinder_x(&mut mesh, -dn * 0.75, dn * 0.75, dn / 2.0);
    mesh
}

/// Append a closed cylinder along the `x` axis between `x0` and `x1`.
fn add_cylinder_x(mesh: &mut Mesh, x0: f64, x1: f64, radius: f64) {
    add_cone_x(mesh, x0, x1, radius, radius);
}

/// Append a closed cone/frustum along the `x` axis.
///
/// A radius of zero produces a pointed tip; both radii zero adds nothing.
fn add_cone_x(mesh: &mut Mesh, x0: f64, x1: f64, r0: f64, r1: f64) {
    let eps = 1e-12;
    let has_start = r0 > eps;
    let has_end = r1 > eps;
    if !has_start && !has_end {
        return;
    }
    let base = mesh.vertices.len();
    // Ring at x0 (only when the start radius is non-zero).
    if has_start {
        for index in 0..SEGMENTS {
            let angle = TAU * index as f64 / SEGMENTS as f64;
            mesh.vertices.push([x0, r0 * angle.cos(), r0 * angle.sin()]);
        }
    }
    // Ring at x1 (only when the end radius is non-zero).
    if has_end {
        for index in 0..SEGMENTS {
            let angle = TAU * index as f64 / SEGMENTS as f64;
            mesh.vertices.push([x1, r1 * angle.cos(), r1 * angle.sin()]);
        }
    }

    match (has_start, has_end) {
        (true, true) => {
            let start_centre = mesh.vertices.len();
            mesh.vertices.push([x0, 0.0, 0.0]);
            let end_centre = mesh.vertices.len();
            mesh.vertices.push([x1, 0.0, 0.0]);
            for index in 0..SEGMENTS {
                let next = (index + 1) % SEGMENTS;
                let start = base + index;
                let start_next = base + next;
                let end = base + SEGMENTS + index;
                let end_next = base + SEGMENTS + next;
                // Side wall, outward winding.
                mesh.triangles.push([start, start_next, end_next]);
                mesh.triangles.push([start, end_next, end]);
                // Start cap faces -x, end cap faces +x.
                mesh.triangles.push([start_centre, start_next, start]);
                mesh.triangles.push([end_centre, end, end_next]);
            }
        }
        (true, false) => {
            let tip = mesh.vertices.len();
            mesh.vertices.push([x1, 0.0, 0.0]);
            let start_centre = mesh.vertices.len();
            mesh.vertices.push([x0, 0.0, 0.0]);
            for index in 0..SEGMENTS {
                let next = (index + 1) % SEGMENTS;
                let start = base + index;
                let start_next = base + next;
                mesh.triangles.push([start, start_next, tip]);
                mesh.triangles.push([start_centre, start_next, start]);
            }
        }
        (false, true) => {
            let tip = mesh.vertices.len();
            mesh.vertices.push([x0, 0.0, 0.0]);
            let end_centre = mesh.vertices.len();
            mesh.vertices.push([x1, 0.0, 0.0]);
            for index in 0..SEGMENTS {
                let next = (index + 1) % SEGMENTS;
                let end = base + index;
                let end_next = base + next;
                mesh.triangles.push([tip, end, end_next]);
                mesh.triangles.push([end_centre, end, end_next]);
            }
        }
        (false, false) => {}
    }
}

/// Append a closed cylinder along the `z` axis between `z0` and `z1`.
fn add_z_cylinder(mesh: &mut Mesh, z0: f64, z1: f64, radius: f64) {
    let base = mesh.vertices.len();
    for index in 0..SEGMENTS {
        let angle = TAU * index as f64 / SEGMENTS as f64;
        mesh.vertices
            .push([radius * angle.cos(), radius * angle.sin(), z0]);
    }
    for index in 0..SEGMENTS {
        let angle = TAU * index as f64 / SEGMENTS as f64;
        mesh.vertices
            .push([radius * angle.cos(), radius * angle.sin(), z1]);
    }
    let bottom_centre = mesh.vertices.len();
    mesh.vertices.push([0.0, 0.0, z0]);
    let top_centre = mesh.vertices.len();
    mesh.vertices.push([0.0, 0.0, z1]);

    for index in 0..SEGMENTS {
        let next = (index + 1) % SEGMENTS;
        let bottom = base + index;
        let bottom_next = base + next;
        let top = base + SEGMENTS + index;
        let top_next = base + SEGMENTS + next;
        // Side wall, outward winding.
        mesh.triangles.push([bottom, bottom_next, top_next]);
        mesh.triangles.push([bottom, top_next, top]);
        // Bottom cap faces down; top cap faces up.
        mesh.triangles.push([bottom_centre, bottom_next, bottom]);
        mesh.triangles.push([top_centre, top, top_next]);
    }
}

/// Append a closed axis-aligned box between `min` and `max`.
fn add_box(mesh: &mut Mesh, min: [f64; 3], max: [f64; 3]) {
    let base = mesh.vertices.len();
    mesh.vertices.extend([
        [min[0], min[1], min[2]],
        [max[0], min[1], min[2]],
        [max[0], max[1], min[2]],
        [min[0], max[1], min[2]],
        [min[0], min[1], max[2]],
        [max[0], min[1], max[2]],
        [max[0], max[1], max[2]],
        [min[0], max[1], max[2]],
    ]);
    let index = |offset: usize| base + offset;
    mesh.triangles.extend([
        // Bottom (−z).
        [index(0), index(3), index(2)],
        [index(0), index(2), index(1)],
        // Top (+z).
        [index(4), index(5), index(6)],
        [index(4), index(6), index(7)],
        // Front (−y).
        [index(0), index(1), index(5)],
        [index(0), index(5), index(4)],
        // Right (+x).
        [index(1), index(2), index(6)],
        [index(1), index(6), index(5)],
        // Back (+y).
        [index(2), index(3), index(7)],
        [index(2), index(7), index(6)],
        // Left (−x).
        [index(3), index(0), index(4)],
        [index(3), index(4), index(7)],
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Every undirected edge must be used by exactly two triangles.
    fn assert_closed(mesh: &Mesh) {
        let mut edges: HashMap<(usize, usize), usize> = HashMap::new();
        for triangle in &mesh.triangles {
            for corner in 0..3 {
                let a = triangle[corner];
                let b = triangle[(corner + 1) % 3];
                let key = if a < b { (a, b) } else { (b, a) };
                *edges.entry(key).or_insert(0) += 1;
            }
        }
        assert!(!edges.is_empty(), "empty mesh");
        for (edge, count) in &edges {
            assert_eq!(*count, 2, "edge {edge:?} is used by {count} triangles");
        }
    }

    fn bounds(orientation: Orientation) -> ([f64; 3], [f64; 3]) {
        head_mesh(orientation)
            .bounds()
            .expect("head mesh is not empty")
    }

    fn assert_near(actual: f64, expected: f64, what: &str) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{what}: expected {expected}, got {actual}"
        );
    }

    #[test]
    fn every_orientation_is_a_closed_mesh() {
        for orientation in [
            Orientation::Upright,
            Orientation::Pendent,
            Orientation::Sidewall,
        ] {
            let mesh = head_mesh(orientation);
            assert!(!mesh.vertices.is_empty(), "{orientation:?}");
            assert_eq!(mesh.triangles.len(), 2 * SEGMENTS, "{orientation:?}");
            assert_closed(&mesh);
        }
    }

    #[test]
    fn upright_stands_above_the_pipe() {
        let (min, max) = bounds(Orientation::Upright);
        assert_near(min[2], 0.0, "upright min z");
        assert_near(max[2], TOTAL_HEIGHT_M, "upright max z");
        assert_near(max[2] - min[2], 0.10, "upright height");
    }

    #[test]
    fn pendent_hangs_below_the_pipe() {
        let (min, max) = bounds(Orientation::Pendent);
        assert_near(min[2], -TOTAL_HEIGHT_M, "pendent min z");
        assert_near(max[2], 0.0, "pendent max z");
        assert_near(max[2] - min[2], 0.10, "pendent height");
    }

    #[test]
    fn sidewall_points_along_plus_x() {
        let (min, max) = bounds(Orientation::Sidewall);
        assert_near(min[0], 0.0, "sidewall min x");
        assert_near(max[0], TOTAL_HEIGHT_M, "sidewall max x");
        assert_near(max[0] - min[0], 0.10, "sidewall length");
        assert_near(
            max[2] - min[2],
            CONE_BASE_DIAMETER_M,
            "sidewall base height",
        );
    }

    #[test]
    fn upright_cone_has_its_base_on_the_pipe_and_points_upwards() {
        let mesh = head_mesh(Orientation::Upright);
        let (min, max) = mesh.bounds().expect("mesh");
        let radius = CONE_BASE_DIAMETER_M / 2.0;
        assert_near(min[0], -radius, "min x");
        assert_near(max[0], radius, "max x");
        assert_near(min[1], -radius, "min y");
        assert_near(max[1], radius, "max y");
        // The base ring is at z = 0; the only vertex at the top is the tip on the axis.
        assert!(mesh
            .vertices
            .iter()
            .any(|vertex| vertex[2].abs() < 1e-12
                && (vertex[0].hypot(vertex[1]) - radius).abs() < 1e-9));
        for vertex in mesh
            .vertices
            .iter()
            .filter(|vertex| (vertex[2] - TOTAL_HEIGHT_M).abs() < 1e-12)
        {
            assert!(
                vertex[0].hypot(vertex[1]) < 1e-12,
                "tip off axis: {vertex:?}"
            );
        }
    }

    #[test]
    fn scaling_and_translation_keep_the_mesh_closed() {
        let mesh = head_mesh(Orientation::Upright)
            .scaled(2.5)
            .translated([0.1, -0.2, 0.3]);
        assert_closed(&mesh);
        let (min, max) = mesh.bounds().expect("mesh");
        assert_near(min[2], 0.3, "translated min z");
        assert_near(max[2], 0.3 + 2.5 * TOTAL_HEIGHT_M, "translated max z");
    }

    #[test]
    fn valve_body_is_closed_and_scales_with_dn() {
        for dn in [50.0, 100.0] {
            let mesh = valve_mesh(dn);
            assert_closed(&mesh);
            let (min, max) = mesh.bounds().expect("valve bounds");
            let dn_m = dn / 1000.0;
            // The handwheel disc can be wider than the two-cone body.
            assert!(min[0] <= -dn_m, "valve min x");
            assert!(max[0] >= dn_m, "valve max x");
            // The handwheel is wider than the body.
            assert!(max[2] > dn_m / 2.0, "valve wheel top");
        }
        let small = valve_mesh(50.0).bounds().expect("small");
        let large = valve_mesh(100.0).bounds().expect("large");
        assert_near(
            large.1[0] - large.0[0],
            2.0 * (small.1[0] - small.0[0]),
            "valve length doubles with DN",
        );
    }

    #[test]
    fn pump_body_is_closed_and_has_a_motor_box() {
        let mesh = pump_mesh(NOMINAL_DN_MM);
        assert_closed(&mesh);
        let (min, max) = mesh.bounds().expect("pump bounds");
        // Casing on the left, motor box extends to the right.
        assert!(max[0] > 0.0 && min[0] < 0.0, "pump x range");
        assert!(max[0] - min[0] > 0.2, "pump length");
    }

    #[test]
    fn hydrant_body_stands_on_z_zero_and_has_an_outlet() {
        let mesh = hydrant_mesh(NOMINAL_DN_MM);
        assert_closed(&mesh);
        let (min, max) = mesh.bounds().expect("hydrant bounds");
        assert_near(min[2], 0.0, "hydrant base");
        assert!(max[2] >= 0.5, "hydrant height");
        assert!(max[0] > 0.05, "hydrant outlet reaches +x");
    }

    #[test]
    fn fitting_body_is_closed_and_uses_the_dn() {
        let mesh = fitting_mesh(80.0);
        assert_closed(&mesh);
        let (min, max) = mesh.bounds().expect("fitting bounds");
        assert_near(max[0] - min[0], 1.5 * 0.08, "fitting length");
    }

    #[test]
    fn automatic_fitting_body_has_a_stub_per_direction_and_a_hub() {
        let mesh = fitting_body_mesh(50.0, &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        assert_closed(&mesh);
        let (min, max) = mesh.bounds().expect("bounds");
        // Stub length 1.5·D = 75 mm along each axis, plus the 0.95·D hub.
        assert_near(max[0], 0.075, "x stub");
        assert_near(max[1], 0.075, "y stub");
        assert_near(max[2], 0.075, "z stub");
        assert!(min[0] < -0.04 && min[1] < -0.04 && min[2] < -0.04);
    }

    #[test]
    fn invalid_dn_falls_back_to_the_nominal_size() {
        let fallback = pump_mesh(f64::NAN).bounds().expect("fallback bounds");
        let nominal = pump_mesh(NOMINAL_DN_MM).bounds().expect("nominal bounds");
        assert_eq!(fallback, nominal);
        assert_near(NOMINAL_DN_MM, 100.0, "nominal DN");
    }
}
