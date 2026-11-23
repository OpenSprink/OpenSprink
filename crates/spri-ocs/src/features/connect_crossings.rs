//! `SPRI_CONNECT_CROSSINGS` — tee/cross pipe pairs that cross at one height.
//!
//! [`crate::calc::gather`] reports a same-height crossing as
//! `SPRI-E-TOP-006`: the two `LINE`s pass each other without a fitting, so the
//! network is cut there. The command finds those crossings again from the
//! stamped pipe `LINE`s, splits each involved line at every crossing point and
//! leaves the pieces sharing one endpoint node. The next gather then builds a
//! tee/cross instead of a crossing-without-fitting.
//!
//! `SPRI_CHECK` and `SPRI_CALC` also run the same connection automatically: the
//! explicit command stays for a selected subset or for repeating it, while a
//! checked/calculated drawing is repaired in the command's undo group. Every
//! automatic connection prints one info line, so the change is visible.
//! Different heights remain untouched (the topology builder does not report
//! them as crossings).

use std::collections::BTreeMap;

use ocs_plugin_api::host::{EntityType, Handle, HostApi};
use spri_geom::{build_network, PipeSegment, TopoCode, TopologyOptions};
use spri_model::{GeometrySource, PipeId, PipeRole};

use super::{Feature, Group, Tool};
use crate::draw::DrawError;
use crate::i18n::{t, tf};
use crate::persist::{self, EntityStamp, PipeStamp};

/// Feature registration (ribbon **Calculate** group).
pub static FEATURE: Feature = Feature {
    name: "connect_crossings",
    commands: &["SPRI_CONNECT_CROSSINGS"],
    dispatch,
    tools: &[Tool {
        group: Group::Calculate,
        command: "SPRI_CONNECT_CROSSINGS",
        label: "ribbon.connect_crossings",
        icon: include_bytes!("../../icons/pipe_branch.svg"),
        large: false,
    }],
};

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    if cmd.split_whitespace().next() != Some("SPRI_CONNECT_CROSSINGS") {
        return false;
    }
    match connect(host) {
        Ok((found, connected, lines)) => {
            if found == 0 {
                host.push_info(t("cc.none"));
            } else if connected == 0 {
                host.push_info(t("cc.none_selected"));
            } else {
                host.push_info(&tf(
                    "cc.done",
                    &[("crossings", &connected), ("lines", &lines)],
                ));
            }
        }
        Err(error) => host.push_error(&error.to_string()),
    }
    true
}

/// One same-height crossing found by the topology builder.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Crossing {
    /// First source `LINE` handle.
    pub(crate) first: u64,
    /// Presentation number of the first pipe (empty when unnumbered).
    pub(crate) first_number: String,
    /// Second source `LINE` handle.
    pub(crate) second: u64,
    /// Presentation number of the second pipe (empty when unnumbered).
    pub(crate) second_number: String,
    /// Crossing point in model metres.
    pub(crate) point: [f64; 3],
}

impl Crossing {
    /// Info line for an automatic connection (one per crossing).
    pub(crate) fn info_line(&self) -> String {
        let name = |number: &str, handle: u64| {
            if number.trim().is_empty() {
                format!("? (handle {handle})")
            } else {
                format!("{number} (handle {handle})")
            }
        };
        tf(
            "cc.connected",
            &[
                ("first", &name(&self.first_number, self.first)),
                ("second", &name(&self.second_number, self.second)),
                ("x", &format!("{:.3}", self.point[0])),
                ("y", &format!("{:.3}", self.point[1])),
            ],
        )
    }
}

/// Connect every same-height crossing without asking (used by check/calc).
///
/// Returns the crossings that were connected, in draw order. The caller's undo
/// group owns the edit; this function opens a nested one so a direct call is
/// also one step.
pub(crate) fn auto_connect(host: &mut dyn HostApi) -> Result<Vec<Crossing>, DrawError> {
    let crossings = find_crossings(host)?;
    if crossings.is_empty() {
        return Ok(Vec::new());
    }
    let (_, lines) = apply_crossings(host, &crossings)?;
    if lines == 0 {
        return Ok(Vec::new());
    }
    Ok(crossings)
}

/// Connect every same-height crossing (whole drawing, or both pipes selected).
///
/// Returns `(found crossings, connected crossings, split lines)`.
fn connect(host: &mut dyn HostApi) -> Result<(usize, usize, usize), DrawError> {
    let crossings = find_crossings(host)?;
    if crossings.is_empty() {
        return Ok((0, 0, 0));
    }
    let selection: Vec<u64> = host
        .selection()
        .into_iter()
        .map(|handle| handle.value())
        .collect();
    let selected: Vec<Crossing> = if selection.is_empty() {
        crossings.clone()
    } else {
        crossings
            .iter()
            .filter(|crossing| {
                selection.contains(&crossing.first) || selection.contains(&crossing.second)
            })
            .cloned()
            .collect()
    };
    if selected.is_empty() {
        return Ok((crossings.len(), 0, 0));
    }
    let (connected, lines) = apply_crossings(host, &selected)?;
    Ok((crossings.len(), connected, lines))
}

/// Split and redraw the lines of `crossings`; returns `(crossings, split lines)`.
fn apply_crossings(
    host: &mut dyn HostApi,
    crossings: &[Crossing],
) -> Result<(usize, usize), DrawError> {
    let mpu = crate::drawing_units::metres_per_unit(host);
    let units_per_metre = 1.0 / mpu;
    // One source LINE can cross several partners (a main crossed by many
    // branch lines), so collect all split points per handle before splitting.
    let mut points: BTreeMap<u64, Vec<[f64; 3]>> = BTreeMap::new();
    for crossing in crossings {
        let point = [
            crossing.point[0] * units_per_metre,
            crossing.point[1] * units_per_metre,
            crossing.point[2] * units_per_metre,
        ];
        points.entry(crossing.first).or_default().push(point);
        points.entry(crossing.second).or_default().push(point);
    }
    let mut split_lines = 0usize;
    crate::undo::begin(host, t("ribbon.connect_crossings"));
    for (handle, mut list) in points {
        if split_line(host, Handle::new(handle), &mut list, units_per_metre)? {
            split_lines += 1;
        }
    }
    crate::undo::end(host);
    Ok((crossings.len(), split_lines))
}

/// Same-height crossings of the stamped pipe `LINE`s.
fn find_crossings(host: &mut dyn HostApi) -> Result<Vec<Crossing>, DrawError> {
    let mpu = crate::drawing_units::metres_per_unit(host);
    let mut segments = Vec::new();
    for item in persist::find_stamped_entities(host)? {
        let EntityStamp::Pipe(stamp) = &item.stamp else {
            continue;
        };
        let Some(EntityType::Line(line)) = host.document().get_entity(item.handle).cloned() else {
            continue;
        };
        let role = stamp.role.unwrap_or(PipeRole::Strangrohr);
        let dn = stamp.nominal_dn_mm.unwrap_or(0);
        let mut segment = PipeSegment::new(
            item.handle.value(),
            [line.start.x * mpu, line.start.y * mpu, line.start.z * mpu],
            [line.end.x * mpu, line.end.y * mpu, line.end.z * mpu],
            role,
            dn,
        )
        .with_id(stamp.id.as_uuid());
        if let Some(series) = &stamp.series {
            segment = segment.with_series(series.clone());
        }
        segments.push(segment);
    }
    let result = build_network(&segments, &[], &TopologyOptions::default())
        .map_err(|error| DrawError::MalformedCommand(error.to_string()))?;
    Ok(result
        .issues
        .iter()
        .filter(|issue| issue.code == TopoCode::CrossingWithoutFitting)
        .filter_map(|issue| {
            let [first, second] = issue.entities.as_slice() else {
                return None;
            };
            let point = issue.point?;
            Some(Crossing {
                first: *first,
                first_number: pipe_number(&result, *first),
                second: *second,
                second_number: pipe_number(&result, *second),
                point,
            })
        })
        .collect())
}

/// Presentation number of the first hydraulic pipe made from `handle`.
fn pipe_number(result: &spri_geom::TopologyResult, handle: u64) -> String {
    result
        .entity_map
        .pipes_of_entity
        .get(&handle)
        .and_then(|pipes| pipes.first())
        .and_then(|id| result.network.pipes.get(id))
        .map(|pipe| pipe.number.clone())
        .unwrap_or_default()
}

/// Split one stamped `LINE` at every point in `points` (drawing units).
///
/// Returns `true` when the line was split (at least one interior point).
fn split_line(
    host: &mut dyn HostApi,
    handle: Handle,
    points: &mut [[f64; 3]],
    units_per_metre: f64,
) -> Result<bool, DrawError> {
    let Some(EntityType::Line(line)) = host.document().get_entity(handle).cloned() else {
        return Ok(false);
    };
    let Some(EntityStamp::Pipe(stamp)) = persist::read_stamp(host, handle)? else {
        return Ok(false);
    };
    let start = [line.start.x, line.start.y, line.start.z];
    let end = [line.end.x, line.end.y, line.end.z];
    let direction = [end[0] - start[0], end[1] - start[1], end[2] - start[2]];
    let length_sq = direction[0] * direction[0] + direction[1] * direction[1];
    if length_sq <= 0.0 {
        return Ok(false);
    }
    let tolerance = 1.0e-3 * units_per_metre;
    // Sort along the line and drop duplicates (two crossing reports at one point).
    let mut cuts: Vec<([f64; 3], f64)> = points
        .iter()
        .filter_map(|point| {
            let t = ((point[0] - start[0]) * direction[0] + (point[1] - start[1]) * direction[1])
                / length_sq;
            if t <= 0.0 || t >= 1.0 {
                return None;
            }
            Some((*point, t))
        })
        .collect();
    cuts.sort_by(|a, b| a.1.total_cmp(&b.1));
    cuts.dedup_by(|a, b| (a.1 - b.1) * length_sq.sqrt() <= tolerance);
    if cuts.is_empty() {
        return Ok(false);
    }

    if !host.remove_entity(handle) {
        return Err(DrawError::HostRefused {
            operation: "remove_entity",
        });
    }
    let mut previous = start;
    for (point, _) in cuts {
        let next = [point[0], point[1], point[2]];
        add_piece(host, previous, next, &stamp)?;
        previous = next;
    }
    add_piece(host, previous, end, &stamp)?;
    Ok(true)
}

/// One split piece with a fresh pipe id and the source line's identity.
fn add_piece(
    host: &mut dyn HostApi,
    start: [f64; 3],
    end: [f64; 3],
    stamp: &PipeStamp,
) -> Result<Handle, DrawError> {
    let piece = PipeStamp {
        id: PipeId::new(),
        role: stamp.role,
        nominal_dn_mm: stamp.nominal_dn_mm,
        series: stamp.series.clone(),
        geometry: Some(GeometrySource::Stored),
        run: stamp.run,
        extra: stamp.extra.clone(),
    };
    crate::draw::pipes::add_stamped_pipe_line(host, start, end, piece)
}
