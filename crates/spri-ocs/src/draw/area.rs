//! A design area from a set of picked entities in one step (`SPRI_DESIGNAREA_APPLY`, used by the
//! automatic area search). The interactive design-area workflow (current area, pick loop, colour)
//! is `features::design_area`.
//!
//! The command writes a [`DesignArea`] with the picked sprinklers into the NOD project record
//! through [`crate::persist`]. A picked closed `LWPOLYLINE` becomes the visible boundary and is
//! stamped `kind=area`.

use crate::i18n::{t, tf};
use ocs_plugin_api::host::{EntityType, Handle, HostApi};
use spri_model::{DesignArea, DesignAreaId, Project, ProtectionColumn};

use super::DrawError;
use crate::persist::{load_project, read_stamp, save_project, write_stamp, AreaStamp, EntityStamp};
use crate::setup::current_state;

/// Apply `SPRI_DESIGNAREA`: build the design area, save the project record,
/// stamp the member emitters and (optionally) the boundary polyline.
pub fn apply_design_area(
    host: &mut dyn HostApi,
    number: &str,
    handles: &[Handle],
) -> Result<DesignAreaId, DrawError> {
    apply_design_area_with(host, number, handles, None)
}

/// Apply a design area with a precomputed area in m² (used by the automatic
/// area search, which knows the candidate coverage before it stamps members).
///
/// `area_override_m2 = None` computes the area from the members' coverage
/// areas, else the boundary polyline, else keeps the project-header default.
pub(crate) fn apply_design_area_with(
    host: &mut dyn HostApi,
    number: &str,
    handles: &[Handle],
    area_override_m2: Option<f64>,
) -> Result<DesignAreaId, DrawError> {
    crate::undo::begin(host, t("darea.design_area"));
    let result = apply_design_area_inner(host, number, handles, area_override_m2);
    crate::undo::end(host);
    let (id, members, boundary) = result?;
    host.push_info(&tf(
        "darea.area_with_sprinkler_s",
        &[
            ("number", &number),
            ("members", &members),
            (
                "value",
                &(if boundary {
                    t("darea.and_a_stamped_boundary")
                } else {
                    ""
                }),
            ),
        ],
    ));
    Ok(id)
}

type AreaResult = (DesignAreaId, usize, bool);

fn apply_design_area_inner(
    host: &mut dyn HostApi,
    number: &str,
    handles: &[Handle],
    area_override_m2: Option<f64>,
) -> Result<AreaResult, DrawError> {
    let number = number.trim();
    if number.is_empty() {
        return Err(DrawError::InvalidValue {
            field: t("darea.design_area_number"),
            value: number.to_string(),
        });
    }
    let mut project = match load_project(host)? {
        Some(project) => project,
        None => {
            let (header, _) = current_state();
            let mut project = Project::new();
            project.header = header;
            project
        }
    };

    // The user-set number/name must be unique in the drawing.
    if project
        .design_areas
        .iter()
        .any(|area| area.number.trim().eq_ignore_ascii_case(number))
    {
        return Err(DrawError::InvalidValue {
            field: t("darea.design_area_number_exists"),
            value: number.to_string(),
        });
    }

    let mut members = Vec::new();
    let mut member_stamps = Vec::new();
    let mut boundary = None;
    let mut ignored = 0usize;
    for &handle in handles {
        match read_stamp(host, handle) {
            Ok(Some(EntityStamp::Emitter(stamp))) => {
                members.push(stamp.id);
                member_stamps.push((handle, stamp));
            }
            _ => {
                if matches!(
                    host.document().get_entity(handle),
                    Some(EntityType::LwPolyline(_))
                ) && boundary.is_none()
                {
                    boundary = Some(handle);
                } else {
                    ignored += 1;
                }
            }
        }
    }
    if ignored > 0 {
        // Pipes, fittings and valves in a window selection are expected.
        host.push_info(&tf(
            "darea.non_sprinkler_object_s_ignored",
            &[("ignored", &ignored)],
        ));
    }

    if members.is_empty() {
        return Err(DrawError::NoSprinklers);
    }

    // The area is the sum of the members' coverage areas (Schutzfläche),
    // else the selected boundary polyline, else the project-header default.
    let computed_m2 = member_coverage_m2(&project, &members)
        .or_else(|| boundary.and_then(|handle| boundary_area_m2(host, handle)))
        .unwrap_or(project.header.design_area_m2);

    // Assign the first free ceiling/rack column so the protection
    // matrix can address this area (`ProtectionColumn::Ceiling` first).
    let column = ProtectionColumn::ALL
        .iter()
        .copied()
        .find(|column| {
            !project
                .design_areas
                .iter()
                .any(|area| area.column == *column)
        })
        .unwrap_or(ProtectionColumn::Ceiling);

    let id = DesignAreaId::new();
    let mut area = DesignArea::new(
        id,
        number,
        project.header.design_density_mm_min,
        area_override_m2
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(computed_m2),
    );
    area.column = column;
    area.sprinkler_count = members.len() as i32;
    area.members = members;
    project.design_areas.push(area);
    save_project(host, &project)?;

    for (handle, mut stamp) in member_stamps {
        stamp.design_area_number = Some(number.to_string());
        write_stamp(host, handle, &EntityStamp::Emitter(stamp))?;
    }

    if let Some(handle) = boundary {
        if let Some(EntityType::LwPolyline(mut polyline)) =
            host.document().get_entity(handle).cloned()
        {
            polyline.common.layer = "SPRI-AREA".to_string();
            if !host.update_entity(EntityType::LwPolyline(polyline)) {
                return Err(DrawError::HostRefused {
                    operation: "update_entity",
                });
            }
        }
        write_stamp(
            host,
            handle,
            &EntityStamp::Area(AreaStamp {
                id,
                number: Some(number.to_string()),
                extra: Default::default(),
            }),
        )?;
    }

    let count = project
        .design_areas
        .last()
        .map_or(0, |area| area.members.len());
    Ok((id, count, boundary.is_some()))
}

/// Sum of the members' coverage areas (`Schutzfläche`) in m².
///
/// `None` when no member carries a positive finite coverage value, so the
/// caller can fall back to the boundary or the project header.
fn member_coverage_m2(project: &Project, members: &[spri_model::EmitterId]) -> Option<f64> {
    let mut total = 0.0;
    let mut found = false;
    for id in members {
        let Some(area) = project
            .network
            .emitters
            .get(id)
            .and_then(|emitter| emitter.coverage_area_m2)
            .filter(|area| area.is_finite() && *area > 0.0)
        else {
            continue;
        };
        total += area;
        found = true;
    }
    found.then_some(total)
}

/// Area enclosed by a closed `LWPOLYLINE`, in m² (shoelace on the XY plane).
///
/// Bulges are treated as straight chords: the boundary is a display outline,
/// not a precision surface.
fn boundary_area_m2(host: &dyn HostApi, handle: Handle) -> Option<f64> {
    let Some(EntityType::LwPolyline(polyline)) = host.document().get_entity(handle) else {
        return None;
    };
    if polyline.vertices.len() < 3 {
        return None;
    }
    let mut twice_area = 0.0;
    for (index, vertex) in polyline.vertices.iter().enumerate() {
        let next = &polyline.vertices[(index + 1) % polyline.vertices.len()];
        twice_area += vertex.location.x * next.location.y - next.location.x * vertex.location.y;
    }
    let mpu = crate::drawing_units::metres_per_unit(host);
    let area = (twice_area * 0.5).abs() * mpu * mpu;
    (area.is_finite() && area > 0.0).then_some(area)
}
