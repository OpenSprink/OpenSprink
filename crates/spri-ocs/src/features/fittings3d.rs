//! 3-D bodies for the automatic fittings.
//!
//! `spri-geom::derive_fittings` decides which fitting sits at which node; this
//! feature draws one simple closed `Face3D` body per derived fitting on
//! [`FITTING_3D_LAYER`]. The bodies are display geometry, stamped as
//! `EntityStamp::Result` with `kind=fitting3d` so a redraw removes exactly
//! these entities (never the model, labels or colour overlay).
//!
//! The body is regenerated after `SPRI_CHECK`/`SPRI_CALC` and by
//! `SPRI_FITTINGS_3D`. `SPRI_VIEW plan` freezes the layer like every other
//! `*-3D` layer.

use crate::i18n::{t, tf};
use crate::setup::bootstrap::{mesh_entities, FITTING_3D_LAYER};
use ocs_plugin_api::host::acadrust::entities::Insert;
use ocs_plugin_api::host::acadrust::types::Vector3;
use ocs_plugin_api::host::{EntityType, HostApi};
use spri_geom::{derive_fittings, DerivedFitting, FittingClass};
use spri_model::{Network, Project};
use std::collections::BTreeMap;

use crate::features::{Feature, Group, Tool};
use crate::persist::{self, EntityStamp, ResultStamp};

/// Marker in the result stamp's `extra` map.
const MARKER_KEY: &str = "display_kind";
const MARKER_VALUE: &str = "fitting3d";

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "fittings3d",
    commands: &["SPRI_FITTINGS_3D"],
    dispatch,
    tools: &[Tool {
        group: Group::Draw,
        command: "SPRI_FITTINGS_3D",
        label: "ribbon.fittings_3d",
        icon: include_bytes!("../../icons/fittings3d.svg"),
        large: false,
    }],
};

/// Errors of the fitting body redraw.
#[derive(Debug, thiserror::Error)]
pub enum Fitting3dError {
    /// Persistence failed.
    #[error("{0}")]
    Persist(#[from] persist::PersistError),
}

/// Dispatch `SPRI_FITTINGS_3D [on|off]`: show (and draw) or hide the 3-D fittings; no argument
/// toggles. Hidden fittings leave the pipe ends free to pick and move.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut words = cmd.split_whitespace();
    if words.next() != Some("SPRI_FITTINGS_3D") {
        return false;
    }
    if let Err(error) = crate::setup::bootstrap(host) {
        host.push_error(&format!("SPRI_FITTINGS_3D: {error}"));
        return true;
    }
    let frozen_now = host
        .document()
        .layers
        .get(FITTING_3D_LAYER)
        .is_some_and(|layer| layer.flags.frozen);
    let show = match words.next().map(str::to_ascii_lowercase).as_deref() {
        Some("on" | "1") => true,
        Some("off" | "0") => false,
        _ => frozen_now,
    };
    if !show {
        crate::features::iso::set_layer_frozen(host, FITTING_3D_LAYER, true);
        host.push_info(t("fittings3d.hidden"));
        return true;
    }
    crate::features::iso::set_layer_frozen(host, FITTING_3D_LAYER, false);
    match crate::calc::gather(host) {
        Ok(gathered) => match regenerate(host, &gathered.project) {
            Ok(count) => host.push_info(&tf("fittings3d.drawn", &[("count", &count.to_string())])),
            Err(error) => host.push_error(&format!("SPRI_FITTINGS_3D: {error}")),
        },
        Err(error) => host.push_error(&format!("SPRI_FITTINGS_3D: {error}")),
    }
    true
}

/// Draw one body per derived fitting, as an `INSERT` of a shared block.
///
/// Each distinct body (same arms and sizes) is one block definition in metres; every fitting
/// is one insert scaled to the drawing units. Only the difference to the bodies already drawn
/// is removed or added. Nothing is drawn while the 3-D fitting layer is frozen (the 2-D
/// view): `SPRI_FITTINGS_3D` draws them when they are shown. Drawing every triangle as its
/// own entity put 72 000 faces into a 108-pipe plan and made every command slow.
///
/// Returns the number of bodies.
pub fn regenerate(host: &mut dyn HostApi, project: &Project) -> Result<usize, Fitting3dError> {
    let shown = host
        .document()
        .layers
        .get(FITTING_3D_LAYER)
        .is_some_and(|layer| !layer.flags.frozen);
    if !shown {
        // Hidden: draw nothing, but clear bodies of the old one-entity-per-triangle form.
        let legacy: Vec<_> = persist::find_stamped_entities(host)?
            .into_iter()
            .filter(|item| is_body(&item.stamp))
            .filter(|item| {
                !matches!(
                    host.document().get_entity(item.handle),
                    Some(EntityType::Insert(_))
                )
            })
            .map(|item| item.handle)
            .collect();
        if !legacy.is_empty() {
            crate::undo::begin(host, t("fittings3d.undo"));
            crate::persist::remove_entities(host, &legacy);
            crate::undo::end(host);
        }
        return Ok(0);
    }
    let derived = derive_fittings(&project.network);
    let direction_map = node_directions(&project.network);
    let upm = crate::drawing_units::units_per_metre(host);
    // Wanted bodies: block name, its mesh (metres, about the node) and the insert point.
    let mut meshes: BTreeMap<String, spri_symbols::body3d::Mesh> = BTreeMap::new();
    let mut wanted: Vec<(String, [f64; 3])> = Vec::new();
    for fitting in &derived.fittings {
        if fitting.pipes.is_empty() {
            continue;
        }
        let Some(position) = project
            .network
            .nodes
            .get(&fitting.node)
            .and_then(|node| node.position)
        else {
            continue;
        };
        let arms = incident_arms(project, fitting, &direction_map);
        if arms.is_empty() {
            continue;
        }
        let name = block_name_for(&arms);
        meshes
            .entry(name.clone())
            .or_insert_with(|| spri_symbols::bodies::fitting_body(&arms));
        wanted.push((name, crate::drawing_units::point_from_metres(position, upm)));
    }
    // Existing bodies: inserts carrying the marker (old drawings: loose faces, all stale).
    let key = |name: &str, at: [f64; 3]| {
        let round = |value: f64| (value * 1e3).round() as i64;
        (
            name.to_ascii_uppercase(),
            [round(at[0]), round(at[1]), round(at[2])],
        )
    };
    let mut existing: BTreeMap<(String, [i64; 3]), Vec<ocs_plugin_api::host::Handle>> =
        BTreeMap::new();
    let mut stale = Vec::new();
    for item in persist::find_stamped_entities(host)? {
        if !is_body(&item.stamp) {
            continue;
        }
        match host.document().get_entity(item.handle) {
            Some(EntityType::Insert(insert)) if (insert.x_scale() - upm).abs() < 1e-9 * upm => {
                existing
                    .entry(key(
                        &insert.block_name,
                        [
                            insert.insert_point.x,
                            insert.insert_point.y,
                            insert.insert_point.z,
                        ],
                    ))
                    .or_default()
                    .push(item.handle);
            }
            _ => stale.push(item.handle),
        }
    }
    let mut missing = Vec::new();
    for (name, at) in &wanted {
        if existing
            .get_mut(&key(name, *at))
            .and_then(Vec::pop)
            .is_none()
        {
            missing.push((name.clone(), *at));
        }
    }
    stale.extend(existing.into_values().flatten());
    if stale.is_empty() && missing.is_empty() {
        return Ok(wanted.len());
    }
    crate::undo::begin(host, t("fittings3d.undo"));
    let mut added = Vec::new();
    let result = (|| -> Result<(), Fitting3dError> {
        crate::persist::remove_entities(host, &stale);
        for (name, at) in missing {
            if !host.document().block_records.contains(&name) {
                let Some(mesh) = meshes.remove(&name) else {
                    continue;
                };
                let faces = mesh_entities(mesh, FITTING_3D_LAYER, [0.0; 3], 1.0);
                if crate::setup::bootstrap::create_block(
                    host,
                    &name,
                    faces,
                    [0.0; 3],
                    "Open Sprink 3-D fitting body",
                )
                .is_err()
                {
                    continue;
                }
            }
            let mut insert = Insert::new(&name, Vector3::new(at[0], at[1], at[2]));
            insert.common.layer = FITTING_3D_LAYER.to_string();
            insert.set_x_scale(upm);
            insert.set_y_scale(upm);
            insert.set_z_scale(upm);
            let handle = host.add_entity(EntityType::Insert(insert));
            if handle.is_null() {
                continue;
            }
            // Marked after the loop (see `persist::mark_reference_only`).
            added.push(handle);
            let mut extra = BTreeMap::new();
            extra.insert(MARKER_KEY.to_string(), MARKER_VALUE.to_string());
            persist::write_stamp(
                host,
                handle,
                &EntityStamp::Result(ResultStamp { id: None, extra }),
            )?;
        }
        Ok(())
    })();
    crate::persist::mark_reference_only(host, &added);
    crate::undo::end(host);
    result?;
    Ok(wanted.len())
}

fn is_body(stamp: &EntityStamp) -> bool {
    matches!(stamp, EntityStamp::Result(stamp)
        if stamp.extra.get(MARKER_KEY).map(String::as_str) == Some(MARKER_VALUE))
}

/// Block name of a body: a hash of its arms (direction and size, rounded).
fn block_name_for(arms: &[spri_symbols::bodies::Arm]) -> String {
    use std::hash::{Hash, Hasher};
    let mut keys: Vec<[i64; 4]> = arms
        .iter()
        .map(|arm| {
            [
                (arm.direction[0] * 1e4).round() as i64,
                (arm.direction[1] * 1e4).round() as i64,
                (arm.direction[2] * 1e4).round() as i64,
                (arm.dn * 10.0).round() as i64,
            ]
        })
        .collect();
    keys.sort_unstable();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    keys.hash(&mut hasher);
    format!("SPRI_FIT3D_{:016X}", hasher.finish())
}

/// Remove only the fitting-body entities (stamp marker), never labels.
pub fn remove(host: &mut dyn HostApi) -> Result<usize, Fitting3dError> {
    let mut removed = 0usize;
    for item in persist::find_stamped_entities(host)? {
        if let EntityStamp::Result(stamp) = &item.stamp {
            if stamp.extra.get(MARKER_KEY).map(String::as_str) == Some(MARKER_VALUE) {
                let _ = host.remove_entity(item.handle);
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// Unit directions from each node to its neighbours.
fn node_directions(
    network: &Network,
) -> BTreeMap<(spri_model::NodeId, spri_model::PipeId), [f64; 3]> {
    let mut map = BTreeMap::new();
    for (id, pipe) in &network.pipes {
        let (Some(from), Some(to)) = (
            network.nodes.get(&pipe.from).and_then(|n| n.position),
            network.nodes.get(&pipe.to).and_then(|n| n.position),
        ) else {
            continue;
        };
        if let Some(direction) = unit(to[0] - from[0], to[1] - from[1], to[2] - from[2]) {
            map.insert((pipe.from, *id), direction);
        }
        if let Some(direction) = unit(from[0] - to[0], from[1] - to[1], from[2] - to[2]) {
            map.insert((pipe.to, *id), direction);
        }
    }
    map
}

/// The fitting's arms: direction away from the node and the DN of the pipe on it.
fn incident_arms(
    project: &Project,
    fitting: &DerivedFitting,
    directions: &BTreeMap<(spri_model::NodeId, spri_model::PipeId), [f64; 3]>,
) -> Vec<spri_symbols::bodies::Arm> {
    let fallback = fitting_dn(&project.network, fitting).unwrap_or(25);
    let mut arms: Vec<spri_symbols::bodies::Arm> = Vec::new();
    // Every pipe at the node is an arm: a derived elbow lists only the pipe it is priced on,
    // so drawing from that list gave half an elbow (one stub with a coupling).
    for (id, pipe) in &project.network.pipes {
        if pipe.from != fitting.node && pipe.to != fitting.node {
            continue;
        }
        let Some(direction) = directions.get(&(fitting.node, *id)) else {
            continue;
        };
        if arms.iter().any(|arm| {
            (arm.direction[0] - direction[0]).abs() < 1e-9
                && (arm.direction[1] - direction[1]).abs() < 1e-9
                && (arm.direction[2] - direction[2]).abs() < 1e-9
        }) {
            continue;
        }
        let dn = if pipe.nominal_dn > 0 {
            pipe.nominal_dn
        } else {
            fallback
        };
        arms.push(spri_symbols::bodies::Arm {
            direction: *direction,
            dn: f64::from(dn),
        });
    }
    arms
}

/// Fitting diameter: the smaller incident DN (VdS G.1.4.3 / NFPA 6).
fn fitting_dn(network: &Network, fitting: &DerivedFitting) -> Option<i32> {
    let mut dn: Option<i32> = None;
    for id in &fitting.pipes {
        if let Some(pipe) = network.pipes.get(id) {
            if pipe.nominal_dn > 0 {
                dn = Some(dn.map_or(pipe.nominal_dn, |current| current.min(pipe.nominal_dn)));
            }
        }
    }
    dn.or(match fitting.class {
        FittingClass::Tee | FittingClass::Cross => network
            .pipes
            .values()
            .filter(|pipe| pipe.from == fitting.node || pipe.to == fitting.node)
            .map(|pipe| pipe.nominal_dn)
            .filter(|dn| *dn > 0)
            .min(),
        _ => None,
    })
}

fn unit(x: f64, y: f64, z: f64) -> Option<[f64; 3]> {
    let length = (x * x + y * y + z * z).sqrt();
    (length > 1e-12).then(|| [x / length, y / length, z / length])
}
