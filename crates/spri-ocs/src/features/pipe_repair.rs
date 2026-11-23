//! Automatic repair of two drawing slips that cut the network.
//!
//! The topology joins pipe ends that lie within 1 mm of another pipe (its end
//! or its interior). Two everyday edits break that without anything visible on
//! screen:
//!
//! * **Stretching a main that is a hair off axis.** A main drawn from an
//!   imported plan can run a few millimetres askew over tens of metres. When
//!   its end is stretched further, the line pivots round its other end, and a
//!   riser that used to meet the old end now misses the main by about 2 mm. The
//!   whole part fed through that riser drops out (`SPRI-E-TOP-004`).
//! * **Grip-moving several pipe ends onto one point.** Two pieces of a branch
//!   line whose shared node and far end are both dragged onto the same point
//!   leave one piece with zero length (`SPRI-E-TOP-005`).
//!
//! [`auto_repair`] runs before every check and calculation (in that command's
//! undo group) and fixes both: zero-length pipes are deleted (they carry no
//! flow and connect nothing), and an open pipe end that misses another pipe by
//! at most [`NEAR_MISS_M`] is moved onto that pipe. Every repair prints one
//! info line, so the edit is visible and can be undone.

use ocs_plugin_api::host::{EntityType, Handle, HostApi};

use crate::draw::DrawError;
use crate::i18n::{t, tf};
use crate::persist::{self, EntityStamp};

/// The topology's joining tolerance (`TopologyOptions::default().tolerance_m`).
const JOIN_M: f64 = 0.001;

/// The largest gap an open pipe end may have to another pipe and still be
/// joined automatically. Pipes are drawn as centre lines and a DN 25 pipe has
/// a radius of about 17 mm, so an end this close to another pipe's centre line
/// physically lies inside it; it is never a deliberate separate pipe.
pub(crate) const NEAR_MISS_M: f64 = 0.005;

/// One automatic repair.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Repair {
    /// A zero-length pipe was deleted.
    ZeroLength {
        /// Deleted `LINE` handle.
        handle: u64,
        /// Its position in model metres.
        point: [f64; 3],
    },
    /// An open pipe end was moved onto a pipe it narrowly missed.
    Joined {
        /// Moved `LINE` handle.
        handle: u64,
        /// The pipe it now meets.
        target: u64,
        /// New end point in model metres.
        point: [f64; 3],
        /// The gap that was closed, in millimetres.
        gap_mm: f64,
    },
}

impl Repair {
    /// Info line for the command line / results.
    pub(crate) fn info_line(&self) -> String {
        let xyz = |point: &[f64; 3]| {
            [
                format!("{:.3}", point[0]),
                format!("{:.3}", point[1]),
                format!("{:.3}", point[2]),
            ]
        };
        match self {
            Repair::ZeroLength { handle, point } => {
                let [x, y, z] = xyz(point);
                tf(
                    "repair.zero_length",
                    &[("handle", handle), ("x", &x), ("y", &y), ("z", &z)],
                )
            }
            Repair::Joined {
                handle,
                target,
                point,
                gap_mm,
            } => {
                let [x, y, z] = xyz(point);
                tf(
                    "repair.joined",
                    &[
                        ("handle", handle),
                        ("target", target),
                        ("gap", &format!("{gap_mm:.1}")),
                        ("x", &x),
                        ("y", &y),
                        ("z", &z),
                    ],
                )
            }
        }
    }
}

/// A stamped pipe `LINE` in drawing units.
struct Piece {
    handle: Handle,
    ends: [[f64; 3]; 2],
}

/// Delete zero-length pipes and join near-miss pipe ends (whole drawing).
///
/// Returns the repairs in the order they were made; empty when nothing changed.
pub(crate) fn auto_repair(host: &mut dyn HostApi) -> Result<Vec<Repair>, DrawError> {
    let mpu = crate::drawing_units::metres_per_unit(host);
    let units_per_metre = 1.0 / mpu;
    let mut pieces = Vec::new();
    for item in persist::find_stamped_entities(host)? {
        if !matches!(item.stamp, EntityStamp::Pipe(_)) {
            continue;
        }
        if let Some(EntityType::Line(line)) = host.document().get_entity(item.handle) {
            pieces.push(Piece {
                handle: item.handle,
                ends: [
                    [line.start.x, line.start.y, line.start.z],
                    [line.end.x, line.end.y, line.end.z],
                ],
            });
        }
    }
    let plan = plan_repairs(
        &mut pieces,
        JOIN_M * units_per_metre,
        NEAR_MISS_M * units_per_metre,
    );
    if plan.is_empty() {
        return Ok(Vec::new());
    }

    let to_metres = |point: [f64; 3]| [point[0] * mpu, point[1] * mpu, point[2] * mpu];
    let mut repairs = Vec::new();
    crate::undo::begin(host, t("repair.undo"));
    for step in plan {
        match step {
            Step::Remove { index } => {
                let piece = &pieces[index];
                if host.remove_entity(piece.handle) {
                    repairs.push(Repair::ZeroLength {
                        handle: piece.handle.value(),
                        point: to_metres(piece.ends[0]),
                    });
                }
            }
            Step::Move {
                index,
                end,
                target,
                gap,
            } => {
                let piece = &pieces[index];
                let Some(EntityType::Line(mut line)) =
                    host.document().get_entity(piece.handle).cloned()
                else {
                    continue;
                };
                let [start, finish] = piece.ends;
                line.start.x = start[0];
                line.start.y = start[1];
                line.start.z = start[2];
                line.end.x = finish[0];
                line.end.y = finish[1];
                line.end.z = finish[2];
                if host.update_entity(EntityType::Line(line)) {
                    repairs.push(Repair::Joined {
                        handle: piece.handle.value(),
                        target: pieces[target].handle.value(),
                        point: to_metres(piece.ends[end]),
                        gap_mm: gap * mpu * 1000.0,
                    });
                }
            }
        }
    }
    crate::undo::end(host);
    Ok(repairs)
}

/// One planned edit; [`Piece::ends`] already hold the repaired geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Remove {
        index: usize,
    },
    Move {
        index: usize,
        end: usize,
        target: usize,
        gap: f64,
    },
}

/// Plan the repairs and apply them to `pieces` in memory (pure geometry).
fn plan_repairs(pieces: &mut [Piece], join: f64, near: f64) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut live = vec![true; pieces.len()];
    for (index, piece) in pieces.iter().enumerate() {
        if distance(piece.ends[0], piece.ends[1]) <= join {
            live[index] = false;
            steps.push(Step::Remove { index });
        }
    }
    for index in 0..pieces.len() {
        if !live[index] {
            continue;
        }
        for end in 0..2 {
            let point = pieces[index].ends[end];
            // Re-checked here, after earlier moves: two ends that missed each
            // other are joined once, by moving the first one.
            if gap_to_others(pieces, &live, index, point, join).is_some() {
                continue;
            }
            let Some((target, snapped, gap)) = nearest_other(pieces, &live, index, point, near)
            else {
                continue;
            };
            if gap <= join {
                continue;
            }
            let other = pieces[index].ends[1 - end];
            // Never shrink a pipe to (almost) nothing by snapping.
            if distance(snapped, other) <= near {
                continue;
            }
            pieces[index].ends[end] = snapped;
            steps.push(Step::Move {
                index,
                end,
                target,
                gap,
            });
        }
    }
    steps
}

/// `Some(_)` when another live pipe meets `point` within `join`.
fn gap_to_others(
    pieces: &[Piece],
    live: &[bool],
    own: usize,
    point: [f64; 3],
    join: f64,
) -> Option<usize> {
    nearest_other(pieces, live, own, point, join).map(|(index, _, _)| index)
}

/// The nearest other live pipe within `limit` of `point`: `(index, point on
/// it, gap)`. An end of that pipe within `limit` is preferred over its
/// interior, so two ends that missed each other meet end to end.
fn nearest_other(
    pieces: &[Piece],
    live: &[bool],
    own: usize,
    point: [f64; 3],
    limit: f64,
) -> Option<(usize, [f64; 3], f64)> {
    let mut best: Option<(usize, [f64; 3], f64, bool)> = None;
    for (index, piece) in pieces.iter().enumerate() {
        if index == own || !live[index] || !near_box(piece, point, limit) {
            continue;
        }
        let (candidate, at_end) = piece
            .ends
            .iter()
            .map(|end| (*end, distance(*end, point)))
            .filter(|(_, gap)| *gap <= limit)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(end, _)| (end, true))
            .unwrap_or_else(|| (closest_on_segment(piece.ends, point), false));
        let gap = distance(candidate, point);
        if gap > limit {
            continue;
        }
        let better = match best {
            None => true,
            // An end beats an interior point; otherwise the smaller gap wins.
            Some((_, _, best_gap, best_end)) => {
                (at_end && !best_end) || (at_end == best_end && gap < best_gap)
            }
        };
        if better {
            best = Some((index, candidate, gap, at_end));
        }
    }
    best.map(|(index, candidate, gap, _)| (index, candidate, gap))
}

fn near_box(piece: &Piece, point: [f64; 3], limit: f64) -> bool {
    (0..3).all(|axis| {
        let low = piece.ends[0][axis].min(piece.ends[1][axis]) - limit;
        let high = piece.ends[0][axis].max(piece.ends[1][axis]) + limit;
        point[axis] >= low && point[axis] <= high
    })
}

fn closest_on_segment(ends: [[f64; 3]; 2], point: [f64; 3]) -> [f64; 3] {
    let [a, b] = ends;
    let direction = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let length_sq = direction.iter().map(|value| value * value).sum::<f64>();
    if length_sq <= 0.0 {
        return a;
    }
    let along = ((point[0] - a[0]) * direction[0]
        + (point[1] - a[1]) * direction[1]
        + (point[2] - a[2]) * direction[2])
        / length_sq;
    let along = along.clamp(0.0, 1.0);
    [
        a[0] + along * direction[0],
        a[1] + along * direction[1],
        a[2] + along * direction[2],
    ]
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(handle: u64, a: [f64; 3], b: [f64; 3]) -> Piece {
        Piece {
            handle: Handle::new(handle),
            ends: [a, b],
        }
    }

    // Drawing units are millimetres in these tests.
    const JOIN: f64 = 1.0;
    const NEAR: f64 = 5.0;

    #[test]
    fn riser_that_misses_a_stretched_skew_main_is_moved_onto_it() {
        // The main pivoted: at x = 78022 it now runs 1.86 mm beside the riser top.
        let mut pieces = vec![
            piece(
                1,
                [14595.691, 38036.102, 500.0],
                [89721.950, 38024.162, 500.0],
            ),
            piece(
                2,
                [78022.003, 38024.162, 500.0],
                [78022.003, 38024.162, -750.0],
            ),
        ];
        let steps = plan_repairs(&mut pieces, JOIN, NEAR);
        assert_eq!(steps.len(), 1);
        let Step::Move {
            index,
            end,
            target,
            gap,
        } = steps[0]
        else {
            panic!("expected a move, got {steps:?}");
        };
        assert_eq!((index, end, target), (1, 0, 0));
        assert!((gap - 1.86).abs() < 0.01, "gap {gap}");
        let moved = pieces[1].ends[0];
        assert!(distance(closest_on_segment(pieces[0].ends, moved), moved) < 1e-6);
        // The riser foot did not move.
        assert_eq!(pieces[1].ends[1], [78022.003, 38024.162, -750.0]);
    }

    #[test]
    fn zero_length_pipe_is_removed_and_nothing_else_moves() {
        let mut pieces = vec![
            piece(1, [87494.054, 0.0, -4000.0], [89721.949, 0.0, -4000.0]),
            piece(2, [89721.949, 0.0, -4000.0], [89721.949, 0.0, -4000.0]),
            piece(3, [89721.949, 0.0, -4000.0], [89721.949, 0.0, -750.0]),
        ];
        let steps = plan_repairs(&mut pieces, JOIN, NEAR);
        assert_eq!(steps, vec![Step::Remove { index: 1 }]);
    }

    #[test]
    fn two_ends_that_missed_each_other_meet_once() {
        let mut pieces = vec![
            piece(1, [0.0, 0.0, 0.0], [1000.0, 0.0, 0.0]),
            piece(2, [1003.0, 0.0, 0.0], [2000.0, 0.0, 0.0]),
        ];
        let steps = plan_repairs(&mut pieces, JOIN, NEAR);
        assert_eq!(steps.len(), 1);
        assert_eq!(pieces[0].ends[1], pieces[1].ends[0]);
    }

    #[test]
    fn real_dead_ends_and_wider_gaps_stay_untouched() {
        let mut pieces = vec![
            piece(1, [0.0, 0.0, 0.0], [1000.0, 0.0, 0.0]),
            // 6 mm beside the main: not a near miss.
            piece(2, [500.0, 6.0, 0.0], [500.0, 800.0, 0.0]),
            // Properly teed.
            piece(3, [700.0, 0.0, 0.0], [700.0, -800.0, 0.0]),
        ];
        assert!(plan_repairs(&mut pieces, JOIN, NEAR).is_empty());
    }
}
