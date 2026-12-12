//! Pipe labels along every pipe segment, above the line, the pipe's label and the
//! segment length between its two nodes (`"%s  %s"`); below the line its size (`"DN %i"`).
//!
//! The labels are drawing annotation, not results: they exist while drafting and follow the
//! geometry. They are regenerated after every plugin command while they are switched on
//! (`SPRI_PIPE_LABELS [on|off]`, a ribbon switch), so a pipe moved or copied in OCS gets its
//! label back on the next command. Each label is a reference-only `TEXT` on
//! [`PIPE_LABEL_LAYER`], stamped `display_kind=pipe_label`.
//!
//! The pipe's label is the number the user gave it (pipe dialog), else the number the last
//! calculation gave it; without either, the label shows the length only.

use std::collections::{BTreeMap, HashMap};

use ocs_plugin_api::host::acadrust::entities::{
    Text, TextHorizontalAlignment, TextVerticalAlignment,
};
use ocs_plugin_api::host::acadrust::types::Vector3;
use ocs_plugin_api::host::{EntityType, Handle, HostApi, LayerConfig, TableOperation};
use spri_model::Project;

use super::Feature;
use crate::i18n::t;
use crate::persist::{self, EntityStamp, ResultStamp};
use crate::units::Quantity;

/// Layer of the pipe labels.
pub const PIPE_LABEL_LAYER: &str = "SPRI-PIPE-LABEL";
/// `Project::legacy` key of the on/off switch (absent = on).
const ENABLED_KEY: &str = "ocs.pipe_labels";
const MARKER_KEY: &str = "display_kind";
const MARKER_VALUE: &str = "pipe_label";

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "pipe_labels",
    commands: &["SPRI_PIPE_LABELS"],
    dispatch,
    // Toggled from the Labels window (Calculate panel).
    tools: &[],
};

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut words = cmd.split_whitespace();
    if words.next() != Some("SPRI_PIPE_LABELS") {
        return false;
    }
    let wanted = match words.next().map(str::to_ascii_lowercase).as_deref() {
        Some("on" | "1") => Some(true),
        Some("off" | "0") => Some(false),
        _ => None,
    };
    switch(host, wanted);
    true
}

/// Switch the pipe labels on or off (`None`: toggle) and store the switch in the drawing.
pub fn switch(host: &mut dyn HostApi, wanted: Option<bool>) {
    let Ok(Some(mut project)) = persist::load_project(host) else {
        // A drawing without a record: start one so the switch can be stored.
        let on = wanted.unwrap_or(false);
        let mut project = Project::new();
        project
            .legacy
            .insert(ENABLED_KEY.to_string(), serde_json::json!(on));
        let _ = persist::save_project(host, &project);
        if on {
            let _ = regenerate(host, &project);
            host.push_info(t("pipelabels.on"));
        } else {
            let _ = remove(host);
            host.push_info(t("pipelabels.off"));
        }
        return;
    };
    let on = wanted.unwrap_or_else(|| !enabled(&project));
    project
        .legacy
        .insert(ENABLED_KEY.to_string(), serde_json::json!(on));
    if let Err(error) = persist::save_project(host, &project) {
        host.push_error(&format!("SPRI_PIPE_LABELS: {error}"));
        return;
    }
    if on {
        let _ = regenerate(host, &project);
        host.push_info(t("pipelabels.on"));
    } else {
        let _ = remove(host);
        host.push_info(t("pipelabels.off"));
    }
}

/// Whether the drawing shows pipe labels (on unless switched off).
pub fn enabled(project: &Project) -> bool {
    project
        .legacy
        .get(ENABLED_KEY)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
}

fn last_signature() -> &'static std::sync::Mutex<Option<u64>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static LAST: &'static std::sync::Mutex<Option<u64>> =
            Box::leak(Box::new(std::sync::Mutex::new(None)));
    }
    LAST.with(|cell| *cell)
}

/// Redraw the labels after a plugin command when they are on. A drawing whose pipes, labels
/// and settings did not change since the last redraw is left alone (a big drawing would
/// otherwise be relabelled after every command).
pub fn refresh(host: &mut dyn HostApi) {
    let project = match persist::load_project(host) {
        Ok(Some(project)) => project,
        // No record yet: labels are on by default.
        Ok(None) => Project::new(),
        Err(_) => return,
    };
    if !enabled(&project) {
        return;
    }
    let Ok(found) = persist::find_stamped_entities(host) else {
        return;
    };
    let signature = signature(host, &project, &found);
    let mut last = last_signature()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if *last == Some(signature) {
        return;
    }
    if regenerate(host, &project).is_ok() {
        // The labels themselves are part of the signature: compute it again after drawing.
        if let Ok(found) = persist::find_stamped_entities(host) {
            *last = Some(signature_of(host, &project, &found));
        }
    }
}

fn signature(host: &dyn HostApi, project: &Project, found: &[persist::StampedEntity]) -> u64 {
    signature_of(host, project, found)
}

/// Hash of every pipe (handle, end points, DN, number), the label count, the calculated pipe
/// numbers and the label height.
fn signature_of(host: &dyn HostApi, project: &Project, found: &[persist::StampedEntity]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut labels = 0usize;
    for item in found {
        match &item.stamp {
            EntityStamp::Pipe(stamp) => {
                item.handle.value().hash(&mut hasher);
                stamp.nominal_dn_mm.hash(&mut hasher);
                stamp
                    .extra
                    .get(crate::draw::pipes::EXTRA_NUMBER)
                    .hash(&mut hasher);
                if let Some(EntityType::Line(line)) = host.document().get_entity(item.handle) {
                    for value in [
                        line.start.x,
                        line.start.y,
                        line.start.z,
                        line.end.x,
                        line.end.y,
                        line.end.z,
                    ] {
                        value.to_bits().hash(&mut hasher);
                    }
                }
            }
            EntityStamp::Result(stamp)
                if stamp.extra.get(MARKER_KEY).map(String::as_str) == Some(MARKER_VALUE) =>
            {
                labels += 1;
            }
            _ => {}
        }
    }
    labels.hash(&mut hasher);
    for pipe in project.network.pipes.values() {
        pipe.number.hash(&mut hasher);
    }
    let settings = crate::setup::command::settings_of(project);
    settings.label_height_m().to_bits().hash(&mut hasher);
    hasher.finish()
}

/// Remove every pipe label.
pub fn remove(host: &mut dyn HostApi) -> Result<usize, persist::PersistError> {
    let mut removed = 0usize;
    for item in persist::find_stamped_entities(host)? {
        if let EntityStamp::Result(stamp) = &item.stamp {
            if stamp.extra.get(MARKER_KEY).map(String::as_str) == Some(MARKER_VALUE) {
                host.remove_entity(item.handle);
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// One pipe segment to label.
struct Segment {
    a: [f64; 3],
    b: [f64; 3],
    dn: Option<i32>,
    label: String,
}

/// Remove the old labels and draw one pair (label + length above, DN below) per pipe segment.
pub fn regenerate(
    host: &mut dyn HostApi,
    project: &Project,
) -> Result<usize, persist::PersistError> {
    let found = persist::find_stamped_entities(host)?;
    // This function works in drawing units; the network and the settings are in metres.
    let mpu = crate::drawing_units::metres_per_unit(host);
    // Labels the last calculation gave the pipes, by pipe id.
    let calculated: BTreeMap<uuid::Uuid, String> = project
        .network
        .pipes
        .values()
        .filter(|pipe| !pipe.number.trim().is_empty())
        .map(|pipe| (pipe.id.as_uuid(), pipe.number.trim().to_string()))
        .collect();
    // Points that split a drawn line into hydraulic segments: sprinklers, valves, pumps and
    // supplies sitting on it, and the ends of other pipes meeting it.
    let mut split_points: Vec<[f64; 3]> = Vec::new();
    let mut lines: Vec<(persist::PipeStamp, [f64; 3], [f64; 3])> = Vec::new();
    let mut old = Vec::new();
    for item in &found {
        match &item.stamp {
            EntityStamp::Result(stamp)
                if stamp.extra.get(MARKER_KEY).map(String::as_str) == Some(MARKER_VALUE) =>
            {
                old.push(item.handle);
            }
            EntityStamp::Pipe(stamp) => {
                if let Some(EntityType::Line(line)) = host.document().get_entity(item.handle) {
                    let a = [line.start.x, line.start.y, line.start.z];
                    let b = [line.end.x, line.end.y, line.end.z];
                    split_points.push(a);
                    split_points.push(b);
                    lines.push((stamp.clone(), a, b));
                }
            }
            EntityStamp::Emitter(_)
            | EntityStamp::Valve(_)
            | EntityStamp::Pump(_)
            | EntityStamp::Supply(_) => {
                if let Some(EntityType::Insert(insert)) = host.document().get_entity(item.handle) {
                    split_points.push([
                        insert.insert_point.x,
                        insert.insert_point.y,
                        insert.insert_point.z,
                    ]);
                }
            }
            _ => {}
        }
    }
    // The calculated numbers by segment end points (the record's network).
    let numbered: Vec<([f64; 3], [f64; 3], String)> = project
        .network
        .pipes
        .values()
        .filter(|pipe| !pipe.number.trim().is_empty())
        .filter_map(|pipe| {
            let a = project.network.nodes.get(&pipe.from)?.position?;
            let b = project.network.nodes.get(&pipe.to)?.position?;
            let unit = |p: [f64; 3]| [p[0] / mpu, p[1] / mpu, p[2] / mpu];
            Some((unit(a), unit(b), pipe.number.trim().to_string()))
        })
        .collect();
    let tolerance = 1e-3 / mpu;
    let close = |p: [f64; 3], q: [f64; 3]| {
        (p[0] - q[0]).abs() < tolerance
            && (p[1] - q[1]).abs() < tolerance
            && (p[2] - q[2]).abs() < tolerance
    };
    let mut segments = Vec::new();
    for (stamp, a, b) in lines {
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let len2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        if len2 < 1e-12 {
            continue;
        }
        // Parameters of the split points lying on this line, ends included.
        let mut ts: Vec<f64> = split_points
            .iter()
            .filter_map(|p| {
                let v = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
                let t = (v[0] * d[0] + v[1] * d[1] + v[2] * d[2]) / len2;
                if !(1e-6..=1.0 - 1e-6).contains(&t) {
                    return None;
                }
                let q = [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t];
                close(*p, q).then_some(t)
            })
            .collect();
        ts.push(0.0);
        ts.push(1.0);
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
        let user_number = stamp
            .extra
            .get(crate::draw::pipes::EXTRA_NUMBER)
            .map(|number| number.trim().to_string())
            .filter(|number| !number.is_empty());
        for pair in ts.windows(2) {
            let p = [
                a[0] + d[0] * pair[0],
                a[1] + d[1] * pair[0],
                a[2] + d[2] * pair[0],
            ];
            let q = [
                a[0] + d[0] * pair[1],
                a[1] + d[1] * pair[1],
                a[2] + d[2] * pair[1],
            ];
            let label = user_number
                .clone()
                .or_else(|| {
                    numbered
                        .iter()
                        .find(|(na, nb, _)| {
                            (close(*na, p) && close(*nb, q)) || (close(*na, q) && close(*nb, p))
                        })
                        .map(|(_, _, number)| number.clone())
                })
                .or_else(|| calculated.get(&stamp.id.as_uuid()).cloned())
                .unwrap_or_default();
            segments.push(Segment {
                a: p,
                b: q,
                dn: stamp.nominal_dn_mm,
                label,
            });
        }
    }
    let mut wanted: Vec<([f64; 3], String, f64)> = Vec::new();
    let settings = crate::setup::command::settings_of(project);
    let height = settings.label_height_m() / mpu;
    let units = settings.units;
    for segment in segments {
        let d = [
            segment.b[0] - segment.a[0],
            segment.b[1] - segment.a[1],
            segment.b[2] - segment.a[2],
        ];
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if length <= 1e-9 {
            continue;
        }
        let plan = d[0].hypot(d[1]);
        let mid = [
            (segment.a[0] + segment.b[0]) / 2.0,
            (segment.a[1] + segment.b[1]) / 2.0,
            (segment.a[2] + segment.b[2]) / 2.0,
        ];
        let length_text = format!(
            "{} {}",
            units.format_value(Quantity::Length, length * mpu, 2),
            units.unit(Quantity::Length)
        );
        let top = if segment.label.is_empty() {
            length_text
        } else {
            format!("{}  {}", segment.label, length_text)
        };
        let bottom = segment.dn.map(|dn| format!("DN {dn}"));
        // Along the pipe, readable (never upside down); a riser seen in plan is labelled
        // horizontally beside its point.
        let (rotation, normal) = if plan > 1e-6 && plan >= 0.2 * length {
            let mut angle = d[1].atan2(d[0]);
            if angle > std::f64::consts::FRAC_PI_2 {
                angle -= std::f64::consts::PI;
            } else if angle <= -std::f64::consts::FRAC_PI_2 {
                angle += std::f64::consts::PI;
            }
            (angle, [-angle.sin(), angle.cos()])
        } else {
            (0.0, [0.0, 1.0])
        };
        let gap = height * 0.8;
        let above = [mid[0] + normal[0] * gap, mid[1] + normal[1] * gap, mid[2]];
        let below = [mid[0] - normal[0] * gap, mid[1] - normal[1] * gap, mid[2]];
        wanted.push((above, top, rotation));
        if let Some(bottom) = bottom {
            wanted.push((below, bottom, rotation));
        }
    }
    // Keep the labels that are already right; remove and add only the difference. A large
    // drawing has thousands of labels and every host call is a round trip, so redrawing all
    // of them after each command (and on the first command of a session) took minutes.
    let mut existing: HashMap<LabelKey, Vec<Handle>> = HashMap::new();
    for handle in old {
        match host.document().get_entity(handle) {
            Some(EntityType::Text(text)) => existing
                .entry(LabelKey::new(
                    [
                        text.insertion_point.x,
                        text.insertion_point.y,
                        text.insertion_point.z,
                    ],
                    &text.value,
                    text.rotation,
                    text.height,
                ))
                .or_default()
                .push(handle),
            _ => {
                host.remove_entity(handle);
            }
        }
    }
    let mut missing = Vec::new();
    for (at, text, rotation) in &wanted {
        let key = LabelKey::new(*at, text, *rotation, height);
        match existing.get_mut(&key).and_then(Vec::pop) {
            Some(_) => {}
            None => missing.push((*at, text.as_str(), *rotation)),
        }
    }
    let stale: Vec<Handle> = existing.into_values().flatten().collect();
    if stale.is_empty() && missing.is_empty() {
        return Ok(wanted.len());
    }
    // One undo step: outside a group every label edit is its own history step, which the
    // host records per call (set_reference_only alone took ~60 ms a label on a large plan).
    crate::undo::begin(host, t("pipelabels.undo"));
    crate::profile::timed("label_remove", || {
        crate::persist::remove_entities(host, &stale)
    });
    if !missing.is_empty() {
        ensure_layer(host);
    }
    let mut added = Vec::new();
    let mut result = Ok(());
    for (at, text, rotation) in missing {
        match crate::profile::timed("label_add", || add_label(host, at, text, rotation, height)) {
            Ok(handle) => added.push(handle),
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }
    // After all adds (see `persist::mark_reference_only`).
    crate::profile::timed("label_ref_only", || {
        persist::mark_reference_only(host, &added)
    });
    crate::undo::end(host);
    result?;
    Ok(wanted.len())
}

/// A label's identity for the redraw diff: text, position, rotation and height, rounded.
#[derive(Debug, PartialEq, Eq, Hash)]
struct LabelKey {
    text: String,
    at: [i64; 3],
    rotation: i64,
    height: i64,
}

impl LabelKey {
    fn new(at: [f64; 3], text: &str, rotation: f64, height: f64) -> Self {
        // Absolute drawing units (a relative unit would make a metre label equal to the same
        // label scaled to millimetres).
        let round = |value: f64| (value * 1e4).round() as i64;
        Self {
            text: text.to_string(),
            at: [round(at[0]), round(at[1]), round(at[2])],
            rotation: (rotation.rem_euclid(std::f64::consts::TAU) * 1e4).round() as i64,
            height: (height * 1e6).round() as i64,
        }
    }
}

fn ensure_layer(host: &mut dyn HostApi) {
    if host.document().layers.contains(PIPE_LABEL_LAYER) {
        return;
    }
    let _ = host.table_operation(TableOperation::LayerCreate {
        config: LayerConfig {
            name: PIPE_LABEL_LAYER.to_string(),
            color: Some(ocs_plugin_api::host::acadrust::types::Color::Index(7)),
            linetype: Some("Continuous".to_string()),
            description: Some(t("setup.layer.pipe_label").to_string()),
            ..Default::default()
        },
    });
}

fn add_label(
    host: &mut dyn HostApi,
    at: [f64; 3],
    text: &str,
    rotation: f64,
    height: f64,
) -> Result<Handle, persist::PersistError> {
    let mut label = Text::with_value(text, Vector3::new(at[0], at[1], at[2]));
    label.common.layer = PIPE_LABEL_LAYER.to_string();
    label.height = height;
    label.rotation = rotation;
    label.style = crate::setup::TEXT_STYLE.to_string();
    label.horizontal_alignment = TextHorizontalAlignment::Center;
    label.vertical_alignment = TextVerticalAlignment::Middle;
    let handle = crate::profile::timed("label_add_entity", || {
        host.add_entity(EntityType::Text(label))
    });
    if handle.is_null() {
        return Err(persist::PersistError::HostRefused {
            operation: "add pipe label",
        });
    }
    let mut extra = BTreeMap::new();
    extra.insert(MARKER_KEY.to_string(), MARKER_VALUE.to_string());
    persist::write_stamp(
        host,
        handle,
        &EntityStamp::Result(ResultStamp { id: None, extra }),
    )?;
    Ok(handle)
}
