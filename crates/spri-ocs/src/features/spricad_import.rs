//! `SPRI_IMPORT_SPRICAD` — import a SpriCAD drawing's plugin DWG objects.
//!
//! The drawing is re-read from `host.document_path()` with the same acadrust
//! pin the host uses; every unknown class-based entity/object keeps its raw
//! merged record there. [`spri_io::dwg`] decodes those records and
//! [`spri_io::import::dwg`] maps them onto `spri_model::Project`.
//!
//! The plugin entities are created through the existing `SPRI_*_APPLY` paths
//! (pipes, sprinklers, hydrants, valves, pump, supply), so the resulting
//! drawing behaves exactly like a hand-drawn one. SpriCAD's own objects stay
//! untouched. A second run is refused: it would duplicate every element.

use std::collections::{BTreeMap, BTreeSet};

use ocs_plugin_api::host::acadrust::io::dwg::dwg_stream_readers::merged_reader::DwgMergedReader;
use ocs_plugin_api::host::acadrust::io::dwg::dwg_stream_readers::object_reader::DwgObjectReader;
use ocs_plugin_api::host::acadrust::objects::ObjectType;
use ocs_plugin_api::host::acadrust::{DwgReader, EntityType};
use ocs_plugin_api::host::{Document, Handle, HostApi};

use spri_io::dwg::{
    decode_legacy, decode_record, legacy::LEGACY_XDATA_APP, normalise_class, reassemble,
    DecodedRecord, DwgBits, DwgError, LegacyGeometry, LegacyValue, SpricadRecord,
};
use spri_io::import::dwg as map;
use spri_io::import::report::{ImportReport, Severity};
use spri_model::{EmitterKind, Pipe, Project, SupplyKind};

use crate::features::{dispatch as dispatch_feature, Feature};
use crate::i18n::{t, tf};
use crate::persist::{self, EntityStamp};

/// Feature registration (ribbon **Project** group).
pub static FEATURE: Feature = Feature {
    name: "spricad_import",
    commands: &["SPRI_IMPORT_SPRICAD"],
    dispatch,
    // Reached through the Project group's Import/Export (output pages: the export
    // dialog); no ribbon tool of its own.
    tools: &[],
};

/// Command entry point.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    if cmd.split_whitespace().next() != Some("SPRI_IMPORT_SPRICAD") {
        return false;
    }
    match import(host) {
        Ok(()) => {}
        Err(error) => host.push_error(&error.to_string()),
    }
    true
}

/// Reason why the import could not run.
#[derive(Debug, thiserror::Error)]
enum ImportFailure {
    /// The drawing has not been saved to a file yet.
    #[error("{}", tf("spricad.no_drawing_path", &[]))]
    NoDrawingPath,
    /// The drawing already contains a SpriCAD import.
    #[error("{}", tf("spricad.already_imported", &[]))]
    AlreadyImported,
    /// The file could not be read.
    #[error("{}", tf("spricad.read_failed", &[("error", &_0)]))]
    Read(String),
    /// The drawing contains no SpriCAD objects.
    #[error("{}", tf("spricad.no_objects", &[]))]
    NoObjects,
    /// An `_APPLY` command refused an entity.
    #[error("{}", tf("spricad.apply_failed", &[("command", &_0)]))]
    Apply(String),
    /// The project record could not be written.
    #[error("{}", tf("spricad.project_failed", &[("error", &_0)]))]
    Project(String),
}

fn import(host: &mut dyn HostApi) -> Result<(), ImportFailure> {
    if already_imported(host) {
        return Err(ImportFailure::AlreadyImported);
    }
    let path = host
        .document_path(host.tab_id())
        .ok_or(ImportFailure::NoDrawingPath)?;
    let document = read_drawing(&path).map_err(ImportFailure::Read)?;
    let decoded = decode_drawing(&document);
    if decoded.records.is_empty() {
        return Err(ImportFailure::NoObjects);
    }
    let mapped = map::import(&decoded.records);
    crate::undo::begin(host, t("spricad.undo_group"));
    let result = crate::draw::with_quiet_placement(|| apply_all(host, &mapped.project));
    if let Err(error) = result {
        crate::undo::end(host);
        return Err(error);
    }
    // The project record is written last, so a failed entity write never leaves
    // a project record claiming an import that is not in the drawing.
    let mut project = mapped.project.clone();
    project.legacy.insert(
        "dwg.import.source".to_string(),
        serde_json::json!("SpriCAD DWG ItDb* objects"),
    );
    persist::save_project(host, &project)
        .map_err(|error| ImportFailure::Project(error.to_string()))?;
    crate::undo::end(host);
    report_summary(host, &project, &decoded, &mapped.report);
    Ok(())
}

fn already_imported(host: &mut dyn HostApi) -> bool {
    if persist::load_project(host)
        .ok()
        .flatten()
        .is_some_and(|project| project.legacy.contains_key("dwg.import.source"))
    {
        return true;
    }
    // Older imports (or a partially deleted record) still leave stamped
    // elements; never stack a second set on top of them.
    persist::find_stamped_entities(host)
        .map(|found| !found.is_empty())
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Re-read the DWG and decode the SpriCAD objects
// ---------------------------------------------------------------------------

/// Read a drawing file with the host codec (used by the command and tests).
pub fn read_drawing(path: &std::path::Path) -> Result<Document, String> {
    let mut reader = DwgReader::from_file(path).map_err(|error| error.to_string())?;
    reader.read().map_err(|error| error.to_string())
}

/// Decoded SpriCAD records plus the records that failed (for the report).
pub struct DecodedDrawing {
    /// Successfully decoded records, sorted by handle.
    pub records: Vec<SpricadRecord>,
    /// Human-readable decode errors (class, handle, bit offset).
    pub errors: Vec<String>,
    /// SpriCAD classes seen but without a field map in this build.
    pub skipped_classes: BTreeSet<String>,
}

/// Decode every supported SpriCAD record in an already opened drawing.
pub fn decode_drawing(document: &Document) -> DecodedDrawing {
    let mut records = Vec::new();
    let mut errors = Vec::new();
    let mut skipped_classes = BTreeSet::new();
    let class_names: BTreeMap<String, (String, String)> = document
        .classes
        .iter()
        .map(|class| {
            (
                class.dxf_name.clone(),
                (class.cpp_class_name.clone(), class.application_name.clone()),
            )
        })
        .collect();

    for entity in document.entities() {
        let EntityType::Unknown(unknown) = entity else {
            continue;
        };
        let Some((cpp, application)) = class_names.get(&unknown.dxf_name) else {
            continue;
        };
        if !is_spricad(application, &unknown.dxf_name) {
            continue;
        }
        let class = normalise_class(&unknown.dxf_name, cpp);
        let Some(raw) = unknown.raw_dwg_data.as_deref() else {
            errors.push(format!(
                "{class} {:#x}: the DWG reader kept no raw record",
                unknown.common.handle.value()
            ));
            continue;
        };
        let object_reader =
            match DwgObjectReader::new(Vec::new(), document.version, Default::default()) {
                Ok(reader) => reader,
                Err(error) => {
                    errors.push(format!("{class}: cannot open the object reader: {error}"));
                    continue;
                }
            };
        let (type_code, mut reader) =
            match object_reader.read_raw_record(raw, unknown.dwg_handle_bits) {
                Ok(pair) => pair,
                Err(error) => {
                    errors.push(format!(
                        "{class} {:#x}: cannot open the record: {error}",
                        unknown.common.handle.value()
                    ));
                    continue;
                }
            };
        let _common = object_reader.read_common_entity_data(&mut reader, type_code);
        collect_record(
            &mut records,
            &mut errors,
            &mut skipped_classes,
            &class,
            unknown.common.handle.value(),
            unknown.common.owner_handle.value(),
            unknown.common.layer.clone(),
            true,
            &mut reader,
        );
    }

    for object in document.objects.values() {
        let ObjectType::Unknown {
            type_name,
            handle,
            owner,
            raw_dwg_data,
            raw_dwg_handle_bits,
            ..
        } = object
        else {
            continue;
        };
        let Some((cpp, application)) = class_names.get(type_name) else {
            continue;
        };
        if !is_spricad(application, type_name) {
            continue;
        }
        let class = normalise_class(type_name, cpp);
        let Some(raw) = raw_dwg_data.as_deref() else {
            errors.push(format!(
                "{class} {:#x}: the DWG reader kept no raw record",
                handle.value()
            ));
            continue;
        };
        let object_reader =
            match DwgObjectReader::new(Vec::new(), document.version, Default::default()) {
                Ok(reader) => reader,
                Err(error) => {
                    errors.push(format!("{class}: cannot open the object reader: {error}"));
                    continue;
                }
            };
        let (type_code, mut reader) = match object_reader.read_raw_record(raw, *raw_dwg_handle_bits)
        {
            Ok(pair) => pair,
            Err(error) => {
                errors.push(format!(
                    "{class} {:#x}: cannot open the record: {error}",
                    handle.value()
                ));
                continue;
            }
        };
        let _common = object_reader.read_common_non_entity_data(&mut reader, type_code);
        collect_record(
            &mut records,
            &mut errors,
            &mut skipped_classes,
            &class,
            handle.value(),
            owner.value(),
            String::new(),
            false,
            &mut reader,
        );
    }

    // Legacy AC1015 drawings carry the model as XDATA
    // on plain entities.
    // Only fall back to it when the drawing has no class records: a
    // 2025 drawing may still carry a stale legacy project record, and reading
    // both would duplicate the project data.
    let use_legacy = records.is_empty();
    for entity in document.entities() {
        if !use_legacy {
            break;
        }
        let common = entity.common();
        let Some(record) = common.extended_data.get_record(LEGACY_XDATA_APP) else {
            continue;
        };
        let values: Vec<LegacyValue> = record
            .values
            .iter()
            .map(|value| match value {
                ocs_plugin_api::host::XDataValue::Integer16(value) => LegacyValue::Int16(*value),
                ocs_plugin_api::host::XDataValue::BinaryData(bytes) => {
                    LegacyValue::Binary(bytes.clone())
                }
                _ => LegacyValue::Other,
            })
            .collect();
        let legacy = match reassemble(&values) {
            Ok(record) => record,
            Err(message) => {
                errors.push(format!(
                    "{message} (entity handle {:#x})",
                    common.handle.value()
                ));
                continue;
            }
        };
        if legacy.payload.is_empty() {
            // Header-only element (annotation twin / placeholder).
            skipped_classes.insert(format!("IDAT0792:{} (empty)", legacy.type_code));
            continue;
        }
        let geometry = legacy_geometry(entity);
        match decode_legacy(&legacy, geometry, common.handle.value()) {
            Ok(Some(object)) => records.push(SpricadRecord {
                handle: common.handle.value(),
                owner: 0,
                layer: common.layer.clone(),
                class: format!("IDAT0792:{}", legacy.type_code),
                cpp_class: format!("IDAT0792:{}", legacy.type_code),
                is_entity: true,
                object,
                legacy_type_code: Some(legacy.type_code),
                legacy_object_id: legacy.object_id,
                legacy_flag: legacy.flag,
                legacy_payload: legacy.payload.clone(),
            }),
            Ok(None) => {
                skipped_classes.insert(format!("IDAT0792:{}", legacy.type_code));
            }
            Err(error) => errors.push(format!(
                "IDAT0792:{} {:#x}: {error}",
                legacy.type_code,
                common.handle.value()
            )),
        }
    }

    records.sort_by_key(|record| record.handle);
    DecodedDrawing {
        records,
        errors,
        skipped_classes,
    }
}

/// Geometry the legacy record describes: LINE for pipes, point for symbols.
fn legacy_geometry(entity: &EntityType) -> LegacyGeometry {
    use ocs_plugin_api::host::acadrust::types::Vector3;
    let point = |value: Vector3| [value.x, value.y, value.z];
    match entity {
        EntityType::Line(line) => {
            let start = point(line.start);
            let end = point(line.end);
            LegacyGeometry {
                start,
                end,
                point: [
                    (start[0] + end[0]) * 0.5,
                    (start[1] + end[1]) * 0.5,
                    (start[2] + end[2]) * 0.5,
                ],
            }
        }
        EntityType::Circle(circle) => {
            let center = point(circle.center);
            LegacyGeometry {
                start: center,
                end: center,
                point: center,
            }
        }
        EntityType::Insert(insert) => {
            let point = point(insert.insert_point);
            LegacyGeometry {
                start: point,
                end: point,
                point,
            }
        }
        EntityType::Point(value) => {
            let point = point(value.location);
            LegacyGeometry {
                start: point,
                end: point,
                point,
            }
        }
        EntityType::MText(text) => {
            let point = point(text.insertion_point);
            LegacyGeometry {
                start: point,
                end: point,
                point,
            }
        }
        EntityType::Text(text) => {
            let point = point(text.insertion_point);
            LegacyGeometry {
                start: point,
                end: point,
                point,
            }
        }
        _ => LegacyGeometry {
            start: [0.0; 3],
            end: [0.0; 3],
            point: [0.0; 3],
        },
    }
}

fn is_spricad(application: &str, dxf_name: &str) -> bool {
    let application = application.to_lowercase();
    application.contains("spricad")
        || application.contains("idat")
        || dxf_name.starts_with("It")
        || dxf_name.to_lowercase().starts_with("itdb")
}

#[allow(clippy::too_many_arguments)]
fn collect_record(
    records: &mut Vec<SpricadRecord>,
    errors: &mut Vec<String>,
    skipped_classes: &mut BTreeSet<String>,
    class: &str,
    handle: u64,
    owner: u64,
    layer: String,
    is_entity: bool,
    reader: &mut DwgMergedReader,
) {
    if !spri_io::dwg::is_supported(class) {
        skipped_classes.insert(class.to_string());
        return;
    }
    let mut adapter = Adapter { reader };
    match decode_record(class, handle, &mut adapter) {
        Ok(DecodedRecord { object, .. }) => records.push(SpricadRecord {
            handle,
            owner,
            layer,
            class: class.to_string(),
            cpp_class: class.to_string(),
            is_entity,
            object,
            legacy_type_code: None,
            legacy_object_id: 0,
            legacy_flag: 0,
            legacy_payload: Vec::new(),
        }),
        Err(error) => errors.push(match error {
            DwgError::UnknownClass { class, handle } => {
                format!("{class} {handle:#x}: no field map")
            }
            DwgError::Decode {
                class,
                handle,
                bit_offset,
                message,
            }
            | DwgError::Reader {
                class,
                handle,
                bit_offset,
                message,
            } => format!("{class} {handle:#x} at bit {bit_offset}: {message}"),
        }),
    }
}

/// Adapter from the codec's merged stream to [`DwgBits`].
struct Adapter<'a> {
    reader: &'a mut DwgMergedReader,
}

impl DwgBits for Adapter<'_> {
    fn read_bit(&mut self) -> bool {
        self.reader.read_bit()
    }
    fn read_byte(&mut self) -> u8 {
        self.reader.read_byte()
    }
    fn read_bytes(&mut self, length: usize) -> Vec<u8> {
        self.reader.read_bytes(length)
    }
    fn read_bit_short(&mut self) -> i16 {
        self.reader.read_bit_short()
    }
    fn read_bit_long(&mut self) -> i32 {
        self.reader.read_bit_long()
    }
    fn read_bit_long_long(&mut self) -> i64 {
        self.reader.read_bit_long_long()
    }
    fn read_bit_double(&mut self) -> f64 {
        self.reader.read_bit_double()
    }
    fn read_3bit_double(&mut self) -> [f64; 3] {
        let point = self.reader.read_3bit_double();
        [point.x, point.y, point.z]
    }
    fn read_variable_text(&mut self) -> String {
        self.reader.read_variable_text()
    }
    fn read_typed_handle(&mut self) -> (u64, u8) {
        let (handle, kind) = self.reader.read_typed_handle();
        (handle, kind.code())
    }
    fn position_in_bits(&self) -> i64 {
        self.reader.position_in_bits()
    }
    fn main_remaining_bits(&self) -> i64 {
        self.reader.main_remaining_bits()
    }
    fn peek_2_bits(&self) -> u8 {
        let mut main = self.reader.main().clone();
        main.read_2bits()
    }
    fn check_error(&self) -> Result<(), String> {
        self.reader.check_error().map_err(|error| error.to_string())
    }
}

// ---------------------------------------------------------------------------
// Create the plugin entities through the existing `_APPLY` paths
// ---------------------------------------------------------------------------

fn apply_all(host: &mut dyn HostApi, project: &Project) -> Result<(), ImportFailure> {
    // Draw at the stored elevation, not the drawn z: a SpriCAD LINE is not always to scale in
    // height (a rack drawing can show a 13.5 m riser 19.0 m tall), and the calculation takes the
    // elevation from the drawing. The plan position stays as drawn.
    let positions: BTreeMap<_, _> = project
        .network
        .nodes
        .iter()
        .filter_map(|(id, node)| {
            node.position.map(|[x, y, z]| {
                let elevation = node.elevation.m();
                (
                    *id,
                    [x, y, if elevation.is_finite() { elevation } else { z }],
                )
            })
        })
        .collect();

    // Pipes first: symbols snap onto them.
    for pipe in project.network.pipes.values() {
        let (Some(from), Some(to)) = (positions.get(&pipe.from), positions.get(&pipe.to)) else {
            continue;
        };
        let params = crate::draw::pipes::PipeParams {
            role: pipe.role,
            dn_mm: pipe.nominal_dn,
            series: pipe.material.clone().unwrap_or_else(|| "DIN".to_string()),
            roughness_mm: pipe.roughness.map(|value| value.mm()),
            c_factor: pipe.c_factor,
            number: pipe.number.clone(),
            sub_number: pipe.sub_number.clone(),
            remark: pipe.remark.clone(),
        };
        let fittings = crate::draw::pipes::PipeFittings {
            extra_equivalent_m: pipe.extra_equivalent_length.m(),
            automatic: pipe.automatic_fittings,
            custom: pipe.custom_fittings.clone(),
            reducer_equivalent_m: pipe.reducer_equivalent_length.m(),
            ..crate::draw::pipes::PipeFittings::default()
        };
        let command =
            crate::draw::pipes::encode_apply_with_fittings(&params, &fittings, &[*from, *to]);
        let handle = apply_and_get_handle(host, &command, "SPRI_PIPE_APPLY")?;
        // Element values the apply payload does not carry: the stored
        // C-factor and the stored length. Without them the
        // solver falls back to the project default / the drawn length and the
        // same drawing solves differently from the crate path.
        update_pipe_stamp(host, handle, pipe, distance(*from, *to));
    }

    // Sprinklers, hydrants, valves and pumps.
    let inactive: std::collections::BTreeSet<spri_model::EmitterId> = project
        .legacy
        .get(map::INACTIVE_EMITTERS_KEY)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    for emitter in project.network.emitters.values() {
        let Some(point) = positions.get(&emitter.node) else {
            continue;
        };
        match emitter.kind {
            EmitterKind::Sprinkler | EmitterKind::Nozzle => {
                let params = crate::draw::symbols::SprinklerParams {
                    k_factor_lpm_bar_n: emitter.k_factor.l_min_bar(),
                    exponent: emitter.k_factor.exponent(),
                    // `None` = the standard's default; the apply path needs a
                    // number, the stamp's `pmin` is cleared again below
                    // (without this, 0.5 bar was frozen in for FM/NFPA projects).
                    //
                    min_pressure_bar: emitter.min_pressure.map(|value| value.bar()).unwrap_or(0.5),
                    type_name: emitter
                        .type_name
                        .clone()
                        .unwrap_or_else(|| "pendant".to_string()),
                    // The drawing's `aktiviert` flag.
                    active: !inactive.contains(&emitter.id),
                    arm_over_length_m: emitter
                        .connection
                        .as_ref()
                        .map(|connection| connection.equivalent_length_m)
                        .unwrap_or(0.0),
                    arm_over_dn_mm: emitter
                        .connection
                        .as_ref()
                        .map(|connection| connection.nominal_dn as i32)
                        .unwrap_or(25),
                    coverage_area_m2: emitter.coverage_area_m2,
                    density_mm_min: emitter.density_mm_min,
                    ..Default::default()
                };
                let command = crate::draw::symbols::encode_sprinkler_apply(&params, &[*point]);
                let new_handle = apply_and_get_handle(host, &command, "SPRI_SPRINKLER_APPLY")?;
                update_emitter_stamp(host, new_handle, emitter, project);
            }
            EmitterKind::Hydrant => {
                let params = crate::features::hydrant::HydrantParams {
                    flow_lpm: emitter.min_flow.l_min(),
                    active: true,
                    design_area: emitter
                        .design_area
                        .and_then(|id| project.design_areas.iter().find(|area| area.id == id))
                        .map(|area| area.number.clone()),
                    number: emitter.number.clone(),
                    label: if emitter.label.is_empty() {
                        "Hydrant".to_string()
                    } else {
                        emitter.label.clone()
                    },
                };
                let command = crate::features::hydrant::encode_hydrant_apply(&params, *point);
                let new_handle = apply_and_get_handle(host, &command, "SPRI_HYDRANT_APPLY")?;
                update_emitter_stamp(host, new_handle, emitter, project);
            }
            EmitterKind::External => {}
        }
    }

    for valve in project.network.valves.values() {
        let Some(node) = valve.from else {
            continue;
        };
        let Some(point) = positions.get(&node) else {
            continue;
        };
        let params = crate::draw::symbols::ValveParams {
            kind: valve.kind,
            equivalent_length_m: valve
                .equivalent_length_m
                .map(|value| value.m())
                .unwrap_or(0.0),
            use_table: valve.use_table,
            label: valve.label.clone(),
            product: valve.catalog_ref.clone().unwrap_or_default(),
        };
        let command = format!(
            "SPRI_VALVE_APPLY {}|{}",
            crate::draw::symbols::encode_valve_params(&params),
            crate::draw::pipes::encode_point(*point)
        );
        let handle = apply_and_get_handle(host, &command, "SPRI_VALVE_APPLY")?;
        if let Ok(Some(EntityStamp::Valve(mut stamp))) = persist::read_stamp(host, handle) {
            // Same id as the saved project.
            stamp.id = valve.id;
            let _ = persist::write_stamp(host, handle, &EntityStamp::Valve(stamp));
        }
    }

    for pump in project.network.pumps.values() {
        if pump.label.trim() == "PERT" {
            // Older drawings only carry the placeholder "PERT"; the pump is
            // chosen at calculation time.
            // Do not place a fake pump symbol: the feed-in supply is enough.
            host.push_info(&tf(
                "spricad.legacy_pump_placeholder",
                &[("label", &pump.label)],
            ));
            continue;
        }
        let Some(node) = pump.node else {
            continue;
        };
        let Some(point) = positions.get(&node) else {
            continue;
        };
        let params = crate::features::pump::PumpParams {
            pump_id: pump.catalog_ref.clone().unwrap_or_default(),
            pump_name: pump.label.clone(),
            speed: pump.speed,
            curve_lpm_bar: if pump.curve.is_empty() {
                crate::draw::supply::default_manual_curve()
            } else {
                pump.curve
                    .iter()
                    .map(|point| (point.flow.l_min(), point.head_m.m()))
                    .collect()
            },
        };
        let command = format!(
            "SPRI_PUMP_APPLY {}|{}",
            crate::features::pump::encode_pump_params(&params),
            crate::draw::pipes::encode_point(*point)
        );
        let handle = apply_and_get_handle(host, &command, "SPRI_PUMP_APPLY")?;
        if let Ok(Some(EntityStamp::Pump(mut stamp))) = persist::read_stamp(host, handle) {
            stamp.id = pump.id;
            let _ = persist::write_stamp(host, handle, &EntityStamp::Pump(stamp));
        }
    }

    for supply in project.network.supplies.values() {
        let Some(point) = positions.get(&supply.node) else {
            continue;
        };
        let params = match &supply.kind {
            SupplyKind::FixedPressure(pressure) => crate::draw::supply::SupplyParams::Fixed {
                pressure_bar: pressure.bar(),
            },
            SupplyKind::Tank { level_m } => crate::draw::supply::SupplyParams::Tank {
                level_m: level_m.m(),
            },
            SupplyKind::Curve(points) => crate::draw::supply::SupplyParams::Pump {
                pump_id: String::new(),
                pump_name: supply.label.clone(),
                suction_bar: 0.0,
                tank_level_m: None,
                curve_lpm_bar: points
                    .iter()
                    .map(|point| (point.flow.l_min(), point.pressure.bar()))
                    .collect(),
            },
        };
        let command = format!(
            "SPRI_SUPPLY_APPLY {}|{}",
            crate::draw::supply::encode_supply_params(&params),
            crate::draw::pipes::encode_point(*point)
        );
        let handle = apply_and_get_handle(host, &command, "SPRI_SUPPLY_APPLY")?;
        if let Ok(Some(EntityStamp::Supply(mut stamp))) = persist::read_stamp(host, handle) {
            stamp.id = supply.id;
            let _ = persist::write_stamp(host, handle, &EntityStamp::Supply(stamp));
        }
        if !supply.defined {
            // An older drawing stores no supply value.
            // Keep the feed-in symbol (the node is real) but mark it not set,
            // so `SPRI_CALC` asks the user instead of solving at 0 bar.
            if let Ok(Some(EntityStamp::Supply(mut stamp))) = persist::read_stamp(host, handle) {
                stamp.extra.insert(
                    crate::draw::supply::SUPPLY_UNSET_KEY.to_string(),
                    "1".to_string(),
                );
                let _ = persist::write_stamp(host, handle, &EntityStamp::Supply(stamp));
            }
        }
    }
    Ok(())
}

/// Create the plugin entities for an already mapped project through the same
/// `SPRI_*_APPLY` commands as [`import`]. Public so the import regression
/// tests can drive the plugin path with a stored model.
pub fn apply_project(host: &mut dyn HostApi, project: &Project) -> Result<(), String> {
    apply_all(host, project).map_err(|error| error.to_string())
}

/// Merge the element values that `SPRI_PIPE_APPLY` does not carry into the
/// freshly written pipe stamp. Today that is the stored Hazen–Williams
/// C-factor (`c`); the import must keep it so the plugin
/// path matches `import/dwg.rs` → `solve_project`.
/// Whether `project` came from a SpriCAD drawing: its project table prices every pipe, so a stamp's
/// display series (`DIN`) must not select a catalog variant. Either import marker counts; a drawing
/// without a conversion-table id has none.
pub(crate) fn is_spricad_import(project: &Project) -> bool {
    project.legacy.contains_key("dwg.project.conversionTableID")
        || project.legacy.contains_key("dwg.import.source")
}

fn update_pipe_stamp(host: &mut dyn HostApi, handle: Handle, pipe: &Pipe, drawn_m: f64) {
    let Ok(Some(EntityStamp::Pipe(mut stamp))) = persist::read_stamp(host, handle) else {
        return;
    };
    // The entity carries the saved project's id, so the stored model and the drawing name the
    // same pipe (the apply command draws a fresh random id otherwise).
    stamp.id = pipe.id;
    // The import stores the hydraulic length, which can differ from the drawn line. The
    // calculation uses it while the line keeps the length it was imported with
    // (`crate::calc::STORED_LENGTH_KEY`).
    let stored_m = pipe.length.m();
    if stored_m.is_finite() && stored_m > 0.0 && (stored_m - drawn_m).abs() > 1e-3 {
        stamp.extra.insert(
            crate::calc::STORED_LENGTH_KEY.to_string(),
            format!("{stored_m:.6}"),
        );
        stamp.extra.insert(
            crate::calc::STORED_LENGTH_DRAWN_KEY.to_string(),
            format!("{drawn_m:.6}"),
        );
    }
    match pipe
        .c_factor
        .filter(|value| value.is_finite() && *value > 0.0)
    {
        Some(c_factor) => {
            stamp
                .extra
                .insert("c".to_string(), format!("{c_factor:.6}"));
        }
        None => {
            stamp.extra.remove("c");
        }
    }
    let _ = persist::write_stamp(host, handle, &EntityStamp::Pipe(stamp));
}

fn apply(host: &mut dyn HostApi, command: &str, name: &str) -> Result<(), ImportFailure> {
    let handled = crate::draw::dispatch(host, command) || dispatch_feature(host, command);
    if handled {
        Ok(())
    } else {
        Err(ImportFailure::Apply(name.to_string()))
    }
}

fn apply_and_get_handle(
    host: &mut dyn HostApi,
    command: &str,
    name: &str,
) -> Result<Handle, ImportFailure> {
    let before = entity_handles(host);
    apply(host, command, name)?;
    let after = entity_handles(host);
    let mut added: Vec<Handle> = after.difference(&before).copied().collect();
    added
        .pop()
        .ok_or_else(|| ImportFailure::Apply(format!("{name} (no entity created)")))
}

fn entity_handles(host: &dyn HostApi) -> BTreeSet<Handle> {
    host.document()
        .entities()
        .map(|entity| entity.common().handle)
        .collect()
}

/// Add the imported identity/design-area values to the freshly written stamp.
fn update_emitter_stamp(
    host: &mut dyn HostApi,
    handle: Handle,
    emitter: &spri_model::Emitter,
    project: &Project,
) {
    let Ok(Some(EntityStamp::Emitter(mut stamp))) = persist::read_stamp(host, handle) else {
        return;
    };
    // Same id as the saved project.
    stamp.id = emitter.id;
    // No minimum pressure in the drawing: the applied standard's default decides.
    if emitter.min_pressure.is_none() {
        stamp.min_pressure_bar = None;
    }
    if !emitter.number.is_empty() {
        stamp
            .extra
            .insert("number".to_string(), emitter.number.clone());
    }
    if !emitter.label.is_empty() {
        stamp
            .extra
            .insert("label".to_string(), emitter.label.clone());
    }
    if let Some(area) = emitter
        .design_area
        .and_then(|id| project.design_areas.iter().find(|area| area.id == id))
    {
        stamp.design_area_number = Some(area.number.clone());
    }
    // The undrawn sprinkler connection (Anschlussrohr) travels in the same
    // arm-over stamps the dialog/Properties use; the calculation gathers it
    // from there. The payload stores DN and C but no length, so the length may
    // be 0 (a real zero-length pipe, no loss).
    match &emitter.connection {
        Some(connection) => {
            stamp.extra.insert(
                "arm".to_string(),
                format!("{}", connection.equivalent_length_m),
            );
            stamp
                .extra
                .insert("armdn".to_string(), connection.nominal_dn.to_string());
            match connection.c_factor {
                Some(c_factor) => {
                    stamp
                        .extra
                        .insert("armc".to_string(), format!("{c_factor}"));
                }
                None => {
                    stamp.extra.remove("armc");
                }
            }
        }
        None => {
            stamp.extra.remove("arm");
            stamp.extra.remove("armdn");
            stamp.extra.remove("armc");
        }
    }
    let _ = persist::write_stamp(host, handle, &EntityStamp::Emitter(stamp));
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

fn report_summary(
    host: &mut dyn HostApi,
    project: &Project,
    decoded: &DecodedDrawing,
    report: &ImportReport,
) {
    let pipes = project.network.pipes.len();
    let sprinklers = project
        .network
        .emitters
        .values()
        .filter(|emitter| matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle))
        .count();
    let hydrants = project
        .network
        .emitters
        .values()
        .filter(|emitter| emitter.kind == EmitterKind::Hydrant)
        .count();
    let nodes = project.network.nodes.len();
    let length: f64 = project
        .network
        .pipes
        .values()
        .map(|pipe| pipe.length.m())
        .sum();
    host.push_info(&tf(
        "spricad.imported",
        &[
            ("pipes", &pipes.to_string()),
            ("sprinklers", &sprinklers.to_string()),
            ("nodes", &nodes.to_string()),
            ("length", &format!("{length:.2} m")),
        ],
    ));
    if hydrants > 0 {
        host.push_info(&tf("spricad.hydrants", &[("count", &hydrants.to_string())]));
    }
    host.push_info(&tf(
        "spricad.other_counts",
        &[
            ("valves", &project.network.valves.len().to_string()),
            ("pumps", &project.network.pumps.len().to_string()),
            ("supplies", &project.network.supplies.len().to_string()),
        ],
    ));
    let mut dn: BTreeMap<i32, usize> = BTreeMap::new();
    for pipe in project.network.pipes.values() {
        *dn.entry(pipe.nominal_dn).or_default() += 1;
    }
    let histogram = dn
        .iter()
        .map(|(dn, count)| format!("DN{dn}:{count}"))
        .collect::<Vec<_>>()
        .join(", ");
    host.push_info(&tf("spricad.dn_histogram", &[("histogram", &histogram)]));
    let unmapped = report.count(Severity::Unmapped);
    let guessed = report.count(Severity::Guessed);
    host.push_info(&tf(
        "spricad.mapping",
        &[
            ("unmapped", &unmapped.to_string()),
            ("guessed", &guessed.to_string()),
        ],
    ));
    for note in report
        .notes
        .iter()
        .filter(|note| note.severity == Severity::Unmapped)
        .take(20)
    {
        host.push_info(&tf(
            "spricad.unmapped_note",
            &[
                ("field", &note.element.clone().unwrap_or_default()),
                ("message", &note.message),
            ],
        ));
    }
    if !decoded.errors.is_empty() {
        host.push_error(&tf(
            "spricad.decode_errors",
            &[("count", &decoded.errors.len().to_string())],
        ));
        for error in decoded.errors.iter().take(10) {
            host.push_error(error);
        }
    }
    if !decoded.skipped_classes.is_empty() {
        let classes = decoded
            .skipped_classes
            .iter()
            .map(|class| describe_skipped_class(class))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        host.push_info(&tf("spricad.skipped_classes", &[("classes", &classes)]));
    }
    host.push_info(t("spricad.keep_originals"));
    report_next_steps(host, project);
}

/// What the user still has to enter before `SPRI_CALC` can run. An older
/// drawing may store the network but no supply value: the program asked for it at
/// calculation time, and `SPRI_CALC` does the same.
fn report_next_steps(host: &mut dyn HostApi, project: &Project) {
    let unset = project
        .network
        .supplies
        .values()
        .filter(|supply| !supply.defined)
        .count();
    let sprinklers = project
        .network
        .emitters
        .values()
        .filter(|emitter| emitter.kind == EmitterKind::Sprinkler)
        .count();
    if unset == 0 && !project.design_areas.is_empty() {
        host.push_info(t("spricad.next_ready"));
        return;
    }
    host.push_info(t("spricad.next_title"));
    if unset > 0 {
        host.push_info(t("spricad.next_supply"));
    }
    if project.design_areas.is_empty() {
        host.push_info(&tf(
            "spricad.next_design_area",
            &[("count", &sprinklers.to_string())],
        ));
    }
}

/// A readable name for a skipped class. Legacy records are named by
/// their layer; codes above 100 are the
/// annotation twins on the `*_ZUS` layers.
fn describe_skipped_class(class: &str) -> String {
    let Some(rest) = class.strip_prefix("IDAT0792:") else {
        return class.to_string();
    };
    let (code, suffix) = match rest.split_once(' ') {
        Some((code, suffix)) => (code, format!(" {suffix}")),
        None => (rest, String::new()),
    };
    let Ok(code) = code.parse::<u32>() else {
        return class.to_string();
    };
    let layer = match code % 100 {
        51 => "SPRINKLER",
        52 => "STRANGROHRE",
        53 => "ROHRE",
        55 => "PROJDATEN",
        57 => "WASSER",
        58 => "VENTILE",
        61 => "PUMPE",
        _ => return class.to_string(),
    };
    let zus = if code > 100 { "_ZUS" } else { "" };
    format!("{layer}{zus}{suffix}")
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}
