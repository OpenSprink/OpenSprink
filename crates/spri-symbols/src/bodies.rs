//! Real-size 3-D bodies of valves, pumps, supplies and fittings, built from the DN tables in
//! [`crate::dims`] (EN 10255 pipe OD, EN 1092-1 PN 16 flanges, EN 558 face-to-face, grooved
//! fitting centre-to-end).
//!
//! Every body is a set of closed solids in metres. In-line bodies (valves, pump, supply) have
//! their pipe axis on `+x` with the insertion point (the hydraulic node) at the origin and the
//! operator (handwheel, gearbox, trim) on `+z`; [`vertical`] turns one for a vertical pipe.
//! Fittings are built directly in world directions around their node.

use std::f64::consts::{PI, TAU};

use crate::body3d::{Mesh, SEGMENTS};
use crate::dims;

/// The kinds of in-line body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlineKind {
    /// Gate valve (Schieber), flanged, rising handwheel.
    Gate,
    /// Wafer butterfly valve (Absperrklappe) with gearbox and handwheel.
    Butterfly,
    /// Swing check valve (Rückschlagklappe) with a flow arrow on the cover.
    Check,
    /// Wet alarm valve (Nassalarmventil) with retard chamber and gauges.
    WetAlarm,
    /// Dry alarm valve (Trockenalarmventil) with the large top cover and accelerator.
    DryAlarm,
    /// Deluge valve (Sprühflutventil) with diaphragm chamber and solenoid.
    Deluge,
    /// Fire pump: split casing on the pipe, motor beside it on a base frame.
    Pump,
    /// Supply connection: a flanged inlet with an arrow into the pipe.
    Supply,
}

/// The in-line body of `kind` for nominal size `dn` (mm).
pub fn inline_body(kind: InlineKind, dn: f64) -> Mesh {
    let d = dims::flange_d_m(dn);
    let b = dims::flange_b_m(dn);
    let od = dims::pipe_od_m(dn);
    let mut mesh = Mesh::default();
    let flanges = |mesh: &mut Mesh, length: f64| {
        tube(
            mesh,
            [-length / 2.0, 0.0, 0.0],
            [-length / 2.0 + b, 0.0, 0.0],
            d / 2.0,
        );
        tube(
            mesh,
            [length / 2.0 - b, 0.0, 0.0],
            [length / 2.0, 0.0, 0.0],
            d / 2.0,
        );
    };
    match kind {
        InlineKind::Gate => {
            let length = dims::gate_ftf_m(dn);
            flanges(&mut mesh, length);
            let body_r = (d * 0.36).max(od * 0.62);
            tube(
                &mut mesh,
                [-length / 2.0 + b, 0.0, 0.0],
                [length / 2.0 - b, 0.0, 0.0],
                body_r,
            );
            // Bonnet, stem and handwheel.
            let bonnet = d * 0.95;
            tube(&mut mesh, [0.0, 0.0, 0.0], [0.0, 0.0, bonnet], d * 0.26);
            tube(
                &mut mesh,
                [0.0, 0.0, bonnet],
                [0.0, 0.0, bonnet + d * 0.35],
                od * 0.12,
            );
            let wheel = bonnet + d * 0.35;
            tube(
                &mut mesh,
                [0.0, 0.0, wheel],
                [0.0, 0.0, wheel + d * 0.05],
                d * 0.42,
            );
        }
        InlineKind::Butterfly => {
            let length = dims::butterfly_ftf_m(dn);
            tube(
                &mut mesh,
                [-length / 2.0, 0.0, 0.0],
                [length / 2.0, 0.0, 0.0],
                d * 0.46,
            );
            // Neck, gearbox and side handwheel.
            tube(
                &mut mesh,
                [0.0, 0.0, d * 0.4],
                [0.0, 0.0, d * 0.72],
                od * 0.16,
            );
            boxed(
                &mut mesh,
                [-d * 0.16, -d * 0.14, d * 0.72],
                [d * 0.16, d * 0.14, d * 0.92],
            );
            tube(
                &mut mesh,
                [0.0, d * 0.14, d * 0.82],
                [0.0, d * 0.3, d * 0.82],
                od * 0.07,
            );
            tube(
                &mut mesh,
                [0.0, d * 0.3, d * 0.82],
                [0.0, d * 0.34, d * 0.82],
                d * 0.22,
            );
        }
        InlineKind::Check | InlineKind::WetAlarm | InlineKind::DryAlarm | InlineKind::Deluge => {
            alarm_family(&mut mesh, kind, dn)
        }
        InlineKind::Pump => {
            // Split casing between the suction and discharge flanges on the pipe axis; the
            // motor sits beside it on +y, all on one base frame.
            let length = (d * 3.0).max(0.45);
            flanges(&mut mesh, length);
            tube(
                &mut mesh,
                [-length / 2.0 + b, 0.0, 0.0],
                [-length * 0.25, 0.0, 0.0],
                od * 0.55,
            );
            tube(
                &mut mesh,
                [length * 0.25, 0.0, 0.0],
                [length / 2.0 - b, 0.0, 0.0],
                od * 0.55,
            );
            let volute = d * 0.85;
            tube(
                &mut mesh,
                [0.0, -d * 0.45, 0.0],
                [0.0, d * 0.45, 0.0],
                volute,
            );
            let motor_start = d * 0.45 + d * 0.5;
            tube(
                &mut mesh,
                [0.0, d * 0.45, 0.0],
                [0.0, motor_start, 0.0],
                od * 0.2,
            );
            tube(
                &mut mesh,
                [0.0, motor_start, 0.0],
                [0.0, motor_start + d * 2.2, 0.0],
                d * 0.65,
            );
            boxed(
                &mut mesh,
                [-length * 0.4, -d * 0.9, -volute - d * 0.25],
                [length * 0.4, motor_start + d * 2.3, -volute - d * 0.1],
            );
        }
        InlineKind::Supply => {
            // Inlet flange at the node, a short spool and an arrow into the pipe (+x).
            tube(&mut mesh, [-b, 0.0, 0.0], [0.0, 0.0, 0.0], d / 2.0);
            tube(&mut mesh, [-d * 0.9, 0.0, 0.0], [-b, 0.0, 0.0], od / 2.0);
            cone(
                &mut mesh,
                [-d * 1.6, 0.0, d * 0.7],
                [-d * 0.3, 0.0, d * 0.7],
                d * 0.22,
                0.0,
            );
            tube(
                &mut mesh,
                [-d * 2.4, 0.0, d * 0.7],
                [-d * 1.6, 0.0, d * 0.7],
                d * 0.08,
            );
        }
    }
    mesh
}

/// Face-to-face of the compact check/alarm valve body: about the flange diameter, as the
/// grooved/flanged alarm check valves are built (squat body between two large flanges).
fn compact_ftf_m(dn: f64) -> f64 {
    (dims::flange_d_m(dn) * 1.2).max(dims::gate_ftf_m(dn))
}

/// Check valve and the alarm valves, which are check valves with their trim: a compact boxy
/// body between the flanges, a cover on top, the hand-hole cover on the front (`-y`).
/// - check: cover with the flow arrow (`+x`);
/// - wet alarm: two pressure gauges on short stubs to the side (`+y`), the alarm port on `-z`;
/// - dry alarm: as the wet one, with a raised `D` on the front cover;
/// - deluge: as the wet one, with the diaphragm chamber on top and the release solenoid.
fn alarm_family(mesh: &mut Mesh, kind: InlineKind, dn: f64) {
    let d = dims::flange_d_m(dn);
    let b = dims::flange_b_m(dn);
    let od = dims::pipe_od_m(dn);
    let length = compact_ftf_m(dn);
    // Flanges.
    tube(
        mesh,
        [-length / 2.0, 0.0, 0.0],
        [-length / 2.0 + b, 0.0, 0.0],
        d / 2.0,
    );
    tube(
        mesh,
        [length / 2.0 - b, 0.0, 0.0],
        [length / 2.0, 0.0, 0.0],
        d / 2.0,
    );
    // Necks into the body and the boxy body.
    let neck = b + d * 0.06;
    tube(
        mesh,
        [-length / 2.0 + b, 0.0, 0.0],
        [-length / 2.0 + neck, 0.0, 0.0],
        od * 0.62,
    );
    tube(
        mesh,
        [length / 2.0 - neck, 0.0, 0.0],
        [length / 2.0 - b, 0.0, 0.0],
        od * 0.62,
    );
    let half_x = length / 2.0 - neck;
    let half_y = d * 0.42;
    let half_z = d * 0.44;
    boxed(mesh, [-half_x, -half_y, -half_z], [half_x, half_y, half_z]);
    // Hand-hole cover on the front.
    boxed(
        mesh,
        [-half_x * 0.7, -half_y - d * 0.04, -half_z * 0.7],
        [half_x * 0.7, -half_y, half_z * 0.6],
    );
    if kind == InlineKind::Check {
        boxed(
            mesh,
            [-half_x * 0.8, -half_y * 0.8, half_z],
            [half_x * 0.8, half_y * 0.8, half_z + d * 0.06],
        );
        cone(
            mesh,
            [-half_x * 0.6, 0.0, half_z + d * 0.1],
            [half_x * 0.7, 0.0, half_z + d * 0.1],
            d * 0.07,
            0.0,
        );
        return;
    }
    // Two gauges: a stub out of the side, an elbow up, the gauge facing the side.
    for x in [-half_x * 0.55, half_x * 0.55] {
        let out = half_y + d * 0.42;
        let z = -half_z * 0.35;
        tube(mesh, [x, half_y, z], [x, out, z], od * 0.07);
        tube(mesh, [x, out, z], [x, out, z + d * 0.18], od * 0.07);
        tube(
            mesh,
            [x, out - d * 0.03, z + d * 0.3],
            [x, out + d * 0.03, z + d * 0.3],
            d * 0.13,
        );
    }
    // Alarm port and trim valve on the other side, kept short.
    tube(
        mesh,
        [0.0, -half_y * 0.5, -half_z],
        [0.0, -half_y * 0.5, -half_z - d * 0.2],
        od * 0.1,
    );
    boxed(
        mesh,
        [-d * 0.06, -half_y * 0.5 - d * 0.05, -half_z - d * 0.3],
        [d * 0.06, -half_y * 0.5 + d * 0.05, -half_z - d * 0.2],
    );
    match kind {
        InlineKind::DryAlarm => raised_d(mesh, -half_y - d * 0.04, half_z * 1.0),
        InlineKind::Deluge => {
            tube(
                mesh,
                [0.0, 0.0, half_z],
                [0.0, 0.0, half_z + d * 0.1],
                d * 0.4,
            );
            tube(
                mesh,
                [0.0, -half_y * 0.5, half_z + d * 0.1],
                [0.0, -half_y * 0.5, half_z + d * 0.3],
                d * 0.07,
            );
        }
        _ => {}
    }
}

/// A raised letter `D` on the plane `y = face` (facing `-y`), `height` tall, centred at x = 0.
fn raised_d(mesh: &mut Mesh, face: f64, height: f64) {
    let h = height / 2.0;
    let stroke = height * 0.06;
    let y = face - stroke;
    let left = -h * 0.55;
    // Upright of the D.
    tube(mesh, [left, y, -h], [left, y, h], stroke);
    // The bow: from the top of the upright round to its foot.
    let steps = 10;
    let mut previous = [left, y, h];
    for step in 1..=steps {
        let angle = PI / 2.0 - PI * step as f64 / steps as f64;
        let point = [left + h * 0.1 + h * 0.85 * angle.cos(), y, h * angle.sin()];
        tube(mesh, previous, point, stroke);
        previous = point;
    }
    tube(mesh, previous, [left, y, -h], stroke);
}

/// `mesh` turned for a vertical pipe: the body's pipe axis (`+x`) becomes `+z`, its operator
/// (`+z`) points along `-x`.
pub fn vertical(mesh: Mesh) -> Mesh {
    Mesh {
        vertices: mesh
            .vertices
            .into_iter()
            .map(|[x, y, z]| [-z, y, x])
            .collect(),
        triangles: mesh.triangles,
    }
}

/// One arm of a fitting: unit direction away from the node and the arm's DN.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arm {
    /// Unit direction from the node along the pipe.
    pub direction: [f64; 3],
    /// Nominal size of the pipe on this arm, mm.
    pub dn: f64,
}

/// A grooved fitting body around its node at the origin: a bent elbow for two arms at an
/// angle, a run with branches for a tee/cross, a cone for a reducer; each end carries its
/// coupling. Real size from the arms' DN.
pub fn fitting_body(arms: &[Arm]) -> Mesh {
    let mut mesh = Mesh::default();
    let arms: Vec<Arm> = arms
        .iter()
        .filter_map(|arm| {
            let d = normalize(arm.direction)?;
            Some(Arm {
                direction: d,
                dn: arm.dn,
            })
        })
        .collect();
    match arms.len() {
        0 => {}
        1 => end_with_coupling(&mut mesh, arms[0], 0.0),
        2 => {
            let (a, b) = (arms[0], arms[1]);
            let cos = dot(a.direction, b.direction);
            if cos < -0.999 {
                // Straight: a reducer (or a coupling for equal DN).
                let (ra, rb) = (dims::pipe_od_m(a.dn) / 2.0, dims::pipe_od_m(b.dn) / 2.0);
                let half = dims::grooved_cte_m(a.dn.max(b.dn)) * 0.6;
                cone(
                    &mut mesh,
                    scale(a.direction, half),
                    scale(b.direction, half),
                    ra * 1.06,
                    rb * 1.06,
                );
                coupling(&mut mesh, a, half);
                coupling(&mut mesh, b, half);
            } else {
                elbow(&mut mesh, a, b);
            }
        }
        _ => {
            // Tee / cross: the run is the most opposite pair; every arm gets its end.
            let mut run = (0, 1);
            let mut best = f64::INFINITY;
            for i in 0..arms.len() {
                for j in i + 1..arms.len() {
                    let c = dot(arms[i].direction, arms[j].direction);
                    if c < best {
                        best = c;
                        run = (i, j);
                    }
                }
            }
            let run_dn = arms[run.0].dn.max(arms[run.1].dn);
            let body_r = dims::pipe_od_m(run_dn) / 2.0 * 1.1;
            for arm in &arms {
                let cte = dims::grooved_cte_m(run_dn.max(arm.dn));
                let r = (dims::pipe_od_m(arm.dn) / 2.0 * 1.1).min(body_r);
                tube(&mut mesh, [0.0, 0.0, 0.0], scale(arm.direction, cte), r);
                coupling(&mut mesh, *arm, cte);
            }
            sphere(&mut mesh, body_r);
        }
    }
    mesh
}

/// A single open end (dead end / cap): stub and coupling.
fn end_with_coupling(mesh: &mut Mesh, arm: Arm, start: f64) {
    let cte = dims::grooved_cte_m(arm.dn);
    tube(
        mesh,
        scale(arm.direction, start),
        scale(arm.direction, cte),
        dims::pipe_od_m(arm.dn) / 2.0 * 1.1,
    );
    coupling(mesh, arm, cte);
}

/// The grooved coupling at distance `at` along an arm: a collar over the joint.
fn coupling(mesh: &mut Mesh, arm: Arm, at: f64) {
    let od = dims::pipe_od_m(arm.dn);
    let width = (od * 0.45).max(0.025);
    tube(
        mesh,
        scale(arm.direction, at - width / 2.0),
        scale(arm.direction, at + width / 2.0),
        od / 2.0 * 1.32,
    );
}

/// A bent elbow between two arms: straight tangents, a circular bend through the corner
/// region, couplings at both ends (centre-to-end from the larger DN).
fn elbow(mesh: &mut Mesh, a: Arm, b: Arm) {
    let dn = a.dn.max(b.dn);
    let cte = dims::grooved_cte_m(dn);
    let r = dims::pipe_od_m(dn) / 2.0 * 1.08;
    // Tangent points at half the centre-to-end; the bend joins them around the corner.
    let t = cte * 0.5;
    let pa = scale(a.direction, t);
    let pb = scale(b.direction, t);
    bend(mesh, pa, [0.0, 0.0, 0.0], pb, r);
    tube(mesh, pa, scale(a.direction, cte), r);
    tube(mesh, pb, scale(b.direction, cte), r);
    coupling(mesh, a, cte);
    coupling(mesh, b, cte);
}

// ----------------------------------------------------------------------------------------------
// Solids
// ----------------------------------------------------------------------------------------------

/// Closed cylinder from `a` to `b`.
pub(crate) fn tube(mesh: &mut Mesh, a: [f64; 3], b: [f64; 3], radius: f64) {
    cone(mesh, a, b, radius, radius);
}

/// Closed frustum from `a` (radius `ra`) to `b` (radius `rb`); a zero radius is a point.
pub(crate) fn cone(mesh: &mut Mesh, a: [f64; 3], b: [f64; 3], ra: f64, rb: f64) {
    let axis = sub(b, a);
    let Some(direction) = normalize(axis) else {
        return;
    };
    let (u, v) = perpendicular(direction);
    let ring = |center: [f64; 3], r: f64| -> Vec<[f64; 3]> {
        (0..SEGMENTS)
            .map(|i| {
                let angle = TAU * i as f64 / SEGMENTS as f64;
                let (c, s) = (angle.cos(), angle.sin());
                [
                    center[0] + (u[0] * c + v[0] * s) * r,
                    center[1] + (u[1] * c + v[1] * s) * r,
                    center[2] + (u[2] * c + v[2] * s) * r,
                ]
            })
            .collect()
    };
    let eps = 1e-12;
    let base = mesh.vertices.len();
    let has_a = ra > eps;
    let has_b = rb > eps;
    if !has_a && !has_b {
        return;
    }
    // Vertices: ring a (or apex a), ring b (or apex b), cap centres.
    let ring_a = if has_a {
        mesh.vertices.extend(ring(a, ra));
        Some(base)
    } else {
        None
    };
    let ring_b = if has_b {
        let start = mesh.vertices.len();
        mesh.vertices.extend(ring(b, rb));
        Some(start)
    } else {
        None
    };
    let apex_or_centre_a = mesh.vertices.len();
    mesh.vertices.push(a);
    let apex_or_centre_b = mesh.vertices.len();
    mesh.vertices.push(b);
    for i in 0..SEGMENTS {
        let n = (i + 1) % SEGMENTS;
        match (ring_a, ring_b) {
            (Some(ra_), Some(rb_)) => {
                mesh.triangles.push([ra_ + i, ra_ + n, rb_ + n]);
                mesh.triangles.push([ra_ + i, rb_ + n, rb_ + i]);
                mesh.triangles.push([apex_or_centre_a, ra_ + n, ra_ + i]);
                mesh.triangles.push([apex_or_centre_b, rb_ + i, rb_ + n]);
            }
            (Some(ra_), None) => {
                mesh.triangles.push([ra_ + i, ra_ + n, apex_or_centre_b]);
                mesh.triangles.push([apex_or_centre_a, ra_ + n, ra_ + i]);
            }
            (None, Some(rb_)) => {
                mesh.triangles.push([apex_or_centre_a, rb_ + n, rb_ + i]);
                mesh.triangles.push([apex_or_centre_b, rb_ + i, rb_ + n]);
            }
            (None, None) => {}
        }
    }
    // A cone with one apex still has the unused cap vertex of that end; it is the apex itself,
    // so every vertex is referenced.
}

/// Closed axis-aligned box.
pub(crate) fn boxed(mesh: &mut Mesh, min: [f64; 3], max: [f64; 3]) {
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
    let i = |offset: usize| base + offset;
    mesh.triangles.extend([
        [i(0), i(3), i(2)],
        [i(0), i(2), i(1)],
        [i(4), i(5), i(6)],
        [i(4), i(6), i(7)],
        [i(0), i(1), i(5)],
        [i(0), i(5), i(4)],
        [i(1), i(2), i(6)],
        [i(1), i(6), i(5)],
        [i(2), i(3), i(7)],
        [i(2), i(7), i(6)],
        [i(3), i(0), i(4)],
        [i(3), i(4), i(7)],
    ]);
}

/// Closed UV sphere at the origin.
fn sphere(mesh: &mut Mesh, radius: f64) {
    const RINGS: usize = 8;
    let base = mesh.vertices.len();
    mesh.vertices.push([0.0, 0.0, radius]);
    for ring in 1..RINGS {
        let phi = PI * ring as f64 / RINGS as f64;
        for segment in 0..SEGMENTS {
            let theta = TAU * segment as f64 / SEGMENTS as f64;
            mesh.vertices.push([
                radius * phi.sin() * theta.cos(),
                radius * phi.sin() * theta.sin(),
                radius * phi.cos(),
            ]);
        }
    }
    mesh.vertices.push([0.0, 0.0, -radius]);
    let south = base + 1 + (RINGS - 1) * SEGMENTS;
    for s in 0..SEGMENTS {
        let n = (s + 1) % SEGMENTS;
        mesh.triangles.push([base, base + 1 + n, base + 1 + s]);
    }
    for ring in 0..RINGS - 2 {
        let first = base + 1 + ring * SEGMENTS;
        let second = first + SEGMENTS;
        for s in 0..SEGMENTS {
            let n = (s + 1) % SEGMENTS;
            mesh.triangles.push([first + s, first + n, second + n]);
            mesh.triangles.push([first + s, second + n, second + s]);
        }
    }
    let last = base + 1 + (RINGS - 2) * SEGMENTS;
    for s in 0..SEGMENTS {
        let n = (s + 1) % SEGMENTS;
        mesh.triangles.push([last + s, last + n, south]);
    }
}

/// Closed tube swept along the quadratic curve `p0 → p2` with control point `c` (the corner).
fn bend(mesh: &mut Mesh, p0: [f64; 3], c: [f64; 3], p2: [f64; 3], radius: f64) {
    const STEPS: usize = 10;
    let point = |t: f64| -> [f64; 3] {
        let a = (1.0 - t) * (1.0 - t);
        let b = 2.0 * (1.0 - t) * t;
        let d = t * t;
        [
            a * p0[0] + b * c[0] + d * p2[0],
            a * p0[1] + b * c[1] + d * p2[1],
            a * p0[2] + b * c[2] + d * p2[2],
        ]
    };
    let tangent = |t: f64| -> [f64; 3] {
        let d0 = sub(c, p0);
        let d1 = sub(p2, c);
        let v = [
            2.0 * ((1.0 - t) * d0[0] + t * d1[0]),
            2.0 * ((1.0 - t) * d0[1] + t * d1[1]),
            2.0 * ((1.0 - t) * d0[2] + t * d1[2]),
        ];
        normalize(v).unwrap_or([1.0, 0.0, 0.0])
    };
    // A fixed frame normal to the bend plane keeps the rings from twisting.
    let plane_normal = normalize(cross(sub(c, p0), sub(p2, c))).unwrap_or([0.0, 0.0, 1.0]);
    let base = mesh.vertices.len();
    for step in 0..=STEPS {
        let t = step as f64 / STEPS as f64;
        let center = point(t);
        let w = tangent(t);
        let u = plane_normal;
        let v = cross(w, u);
        for i in 0..SEGMENTS {
            let angle = TAU * i as f64 / SEGMENTS as f64;
            let (co, si) = (angle.cos(), angle.sin());
            mesh.vertices.push([
                center[0] + (u[0] * co + v[0] * si) * radius,
                center[1] + (u[1] * co + v[1] * si) * radius,
                center[2] + (u[2] * co + v[2] * si) * radius,
            ]);
        }
    }
    let start_centre = mesh.vertices.len();
    mesh.vertices.push(point(0.0));
    let end_centre = mesh.vertices.len();
    mesh.vertices.push(point(1.0));
    for step in 0..STEPS {
        let r0 = base + step * SEGMENTS;
        let r1 = r0 + SEGMENTS;
        for i in 0..SEGMENTS {
            let n = (i + 1) % SEGMENTS;
            mesh.triangles.push([r0 + i, r0 + n, r1 + n]);
            mesh.triangles.push([r0 + i, r1 + n, r1 + i]);
        }
    }
    let last = base + STEPS * SEGMENTS;
    for i in 0..SEGMENTS {
        let n = (i + 1) % SEGMENTS;
        mesh.triangles.push([start_centre, base + n, base + i]);
        mesh.triangles.push([end_centre, last + i, last + n]);
    }
}

// ----------------------------------------------------------------------------------------------
// Vector helpers
// ----------------------------------------------------------------------------------------------

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f64; 3], f: f64) -> [f64; 3] {
    [a[0] * f, a[1] * f, a[2] * f]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(a: [f64; 3]) -> Option<[f64; 3]> {
    let len = dot(a, a).sqrt();
    (len > 1e-12 && len.is_finite()).then(|| scale(a, 1.0 / len))
}

/// Two unit vectors perpendicular to unit `d` (right-handed with `d`).
fn perpendicular(d: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let helper = if d[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = normalize(cross(helper, d)).unwrap_or([0.0, 1.0, 0.0]);
    (u, cross(d, u))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Every undirected edge is shared by exactly two triangles.
    fn assert_closed(mesh: &Mesh, what: &str) {
        let mut edges: HashMap<(usize, usize), usize> = HashMap::new();
        for t in &mesh.triangles {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *edges.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        assert!(
            edges.values().all(|count| *count == 2),
            "{what}: open or non-manifold edges"
        );
    }

    fn extent_x(mesh: &Mesh) -> (f64, f64) {
        let (min, max) = mesh.bounds().expect("vertices");
        (min[0], max[0])
    }

    #[test]
    fn every_inline_body_is_closed_and_spans_its_face_to_face() {
        for kind in [
            InlineKind::Gate,
            InlineKind::Butterfly,
            InlineKind::Check,
            InlineKind::WetAlarm,
            InlineKind::DryAlarm,
            InlineKind::Deluge,
            InlineKind::Pump,
            InlineKind::Supply,
        ] {
            for dn in [25.0, 100.0, 200.0] {
                assert_closed(&inline_body(kind, dn), &format!("{kind:?} DN{dn}"));
            }
        }
        let (min, max) = extent_x(&inline_body(InlineKind::Gate, 100.0));
        assert!(((max - min) - 0.190).abs() < 1e-9, "EN 558 series 14 DN100");
        let (min, max) = extent_x(&inline_body(InlineKind::Butterfly, 100.0));
        // The wafer is 52 mm; the gearbox above it is wider.
        assert!(
            (max - min) >= 0.052 - 1e-9 && (max - min) < 0.1,
            "wafer DN100"
        );
    }

    #[test]
    fn the_alarm_valves_and_the_check_valve_are_different_bodies() {
        let shapes: Vec<usize> = [
            InlineKind::Check,
            InlineKind::WetAlarm,
            InlineKind::DryAlarm,
            InlineKind::Deluge,
        ]
        .iter()
        .map(|kind| inline_body(*kind, 100.0).triangles.len())
        .collect();
        let mut unique = shapes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), shapes.len(), "{shapes:?}");
    }

    #[test]
    fn bodies_scale_with_dn() {
        let small = inline_body(InlineKind::Gate, 50.0).bounds().unwrap();
        let large = inline_body(InlineKind::Gate, 200.0).bounds().unwrap();
        assert!(large.1[2] > small.1[2] * 1.5);
    }

    #[test]
    fn vertical_turns_the_pipe_axis_onto_z() {
        let mesh = vertical(inline_body(InlineKind::Gate, 100.0));
        let (min, max) = mesh.bounds().unwrap();
        assert!(((max[2] - min[2]) - 0.190).abs() < 1e-9);
        assert_closed(&mesh, "vertical gate");
    }

    #[test]
    fn fittings_are_closed_and_sized_by_their_arms() {
        let x = Arm {
            direction: [1.0, 0.0, 0.0],
            dn: 50.0,
        };
        let y = Arm {
            direction: [0.0, 1.0, 0.0],
            dn: 50.0,
        };
        let nx = Arm {
            direction: [-1.0, 0.0, 0.0],
            dn: 50.0,
        };
        let down = Arm {
            direction: [0.0, 0.0, -1.0],
            dn: 25.0,
        };
        for (arms, what) in [
            (vec![x, y], "elbow"),
            (vec![x, nx, down], "tee"),
            (vec![x, Arm { dn: 32.0, ..nx }], "reducer"),
            (vec![x], "cap"),
        ] {
            let mesh = fitting_body(&arms);
            assert!(!mesh.triangles.is_empty(), "{what}");
            assert_closed(&mesh, what);
        }
        let elbow = fitting_body(&[x, y]);
        let (_, max) = elbow.bounds().unwrap();
        // Reaches the centre-to-end plus half a coupling, not more.
        let cte = dims::grooved_cte_m(50.0);
        assert!(max[0] > cte && max[0] < cte + 0.05, "{}", max[0]);
        let big = fitting_body(&[Arm { dn: 150.0, ..x }, Arm { dn: 150.0, ..y }]);
        assert!(
            big.bounds().unwrap().1[0] > max[0] * 1.5,
            "DN150 elbow is larger"
        );
    }
}
